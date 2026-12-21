//! One persistent process and one blocking I/O thread per worker.
//! The simulation thread owns every child and enforces a single round deadline.

use super::wire;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

use vitagene_scheduler::virtual_cluster::{VmReplyV1, VmRequestV1};

fn ssh_command(host: &str) -> Result<Command, String> {
    // All remote arguments are literals. Ports and identities belong to ssh_config.
    if host.is_empty()
        || host.len() > 255
        || host.starts_with('-')
        || !host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-@".contains(&c))
    {
        return Err("Для --worker нужен local или адрес SSH вида user@host".into());
    }
    let mut command = Command::new("ssh");
    command.args([
        "-T",
        "-oBatchMode=yes",
        "-oStrictHostKeyChecking=yes",
        "-oClearAllForwardings=yes",
        "-oForwardAgent=no",
        "-oForwardX11=no",
        "-oPermitLocalCommand=no",
        "-oConnectTimeout=15",
        "--",
        host,
        "vitagene-headless",
        "cluster",
        "worker",
    ]);
    Ok(command)
}

pub(super) fn serve(args: &[String]) -> Result<(), String> {
    let (mut input, mut output) = (io::stdin().lock(), io::stdout().lock());
    match args {
        [] => wire::serve(input, output),
        [flag] if flag == "--loopback" => local_worker(&mut input, &mut output),
        _ => return Err("Исполнитель ожидает входной поток от cluster run".into()),
    }
    .map_err(|e| format!("Исполнитель GeneVM — {e}"))
}

fn local_worker(input: &mut impl Read, output: &mut impl Write) -> io::Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    output.write_all(&listener.local_addr()?.port().to_le_bytes())?;
    output.flush()?;
    let mut peer = [0; 2];
    input.read_exact(&mut peer)?;
    // The parent connects before sending its source port through stdin.
    listener.set_nonblocking(true)?;
    let (stream, addr) = listener.accept()?;
    drop(listener);
    // On Windows an accepted socket inherits FIONBIO from the listener.
    stream.set_nonblocking(false)?;
    if addr.ip() != Ipv4Addr::LOCALHOST || addr.port() != u16::from_le_bytes(peer) {
        return Err(io::Error::other(
            "Соединение пришло от постороннего процесса",
        ));
    }
    stream.set_nodelay(true)?;
    wire::serve(&stream, &stream)
}

type Response = Result<Option<VmReplyV1>, String>;

fn connect_local(
    mut input: ChildStdout,
    mut output: ChildStdin,
    timeout: Duration,
) -> io::Result<TcpStream> {
    let mut port = [0; 2];
    input.read_exact(&mut port)?;
    let address = (Ipv4Addr::LOCALHOST, u16::from_le_bytes(port)).into();
    let stream = TcpStream::connect_timeout(&address, timeout)?;
    stream.set_nodelay(true)?;
    output.write_all(&stream.local_addr()?.port().to_le_bytes())?;
    output.flush()?;
    Ok(stream)
}

fn session(
    mut input: impl Read,
    mut output: impl Write,
    jobs: Receiver<VmRequestV1>,
    replies: &SyncSender<Response>,
) -> io::Result<()> {
    wire::handshake(&mut input, &mut output)?;
    if replies.send(Ok(None)).is_err() {
        return Ok(());
    }
    for job in jobs {
        let reply = wire::exchange(&mut input, &mut output, job)?;
        if replies.send(Ok(Some(reply))).is_err() {
            break;
        }
    }
    Ok(())
}

struct Worker {
    child: Child,
    jobs: Option<SyncSender<VmRequestV1>>,
    replies: Receiver<Response>,
}

impl Worker {
    fn start(host: &str, timeout: Duration) -> Result<Self, String> {
        let local = host == "local";
        let mut command = if local {
            let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
            command.args(["cluster", "worker", "--loopback"]);
            command
        } else {
            ssh_command(host)?
        };
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Не удалось запустить узел {host} — {e}"))?;
        let input = child.stdout.take().unwrap();
        let output = child.stdin.take().unwrap();
        let (jobs, queue) = mpsc::sync_channel(1);
        let (replies, responses) = mpsc::sync_channel(1);
        let worker = Self {
            child,
            jobs: Some(jobs),
            replies: responses,
        };
        thread::Builder::new()
            .name("genevm-io".into())
            .spawn(move || {
                let result = if local {
                    connect_local(input, output, timeout)
                        .and_then(|stream| session(&stream, &stream, queue, &replies))
                } else {
                    session(input, output, queue, &replies)
                };
                if let Err(error) = result {
                    let _ = replies.send(Err(error.to_string()));
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(worker)
    }

    fn receive(&self, id: usize, deadline: Instant) -> Response {
        let wait = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(|| format!("Истекло время ожидания узла {id}"))?;
        self.replies
            .recv_timeout(wait)
            .map_err(|e| format!("Узел {id} — {e}"))?
            .map_err(|e| format!("Узел {id} — {e}"))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Closing the child also unblocks a writer stuck on a full pipe.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(super) struct Pool {
    workers: Vec<Worker>,
    timeout: Duration,
    pub(super) lanes: Vec<u64>,
    pub(super) rounds: u64,
    pub(super) request_bytes: u64,
    pub(super) reply_bytes: u64,
}

impl Pool {
    pub(super) fn start(hosts: &[String], timeout: Duration) -> Result<Self, String> {
        let deadline = Instant::now() + timeout;
        let workers = hosts
            .iter()
            .map(|host| Worker::start(host, timeout))
            .collect::<Result<Vec<_>, _>>()?;
        for (i, worker) in workers.iter().enumerate() {
            if worker.receive(i, deadline)?.is_some() {
                return Err(format!("Узел {i} пропустил проверку версии"));
            }
        }
        Ok(Self {
            workers,
            timeout,
            lanes: vec![0; hosts.len()],
            rounds: 0,
            request_bytes: 0,
            reply_bytes: 0,
        })
    }

    pub(super) fn submit(&mut self, tasks: Vec<VmRequestV1>) -> Result<Vec<VmReplyV1>, String> {
        let deadline = Instant::now() + self.timeout;
        if tasks.len() != self.workers.len() {
            return Err("Неполный набор заданий GeneVM".into());
        }
        for (id, (worker, task)) in self.workers.iter().zip(tasks).enumerate() {
            if usize::from(task.worker) != id {
                return Err("Неверное назначение исполнителя".into());
            }
            self.lanes[id] += u64::from(task.lanes);
            self.request_bytes += task.payload.len() as u64;
            worker
                .jobs
                .as_ref()
                .unwrap()
                .try_send(task)
                .map_err(|e| format!("Узел {id} — {e}"))?;
        }
        let mut replies = Vec::with_capacity(self.workers.len());
        for (id, worker) in self.workers.iter().enumerate() {
            let result = worker
                .receive(id, deadline)?
                .ok_or_else(|| format!("Узел {id} не вернул результат"))?;
            self.reply_bytes += result.payload.len() as u64;
            replies.push(result);
        }
        self.rounds += 1;
        Ok(replies)
    }

    pub(super) fn disconnect(&mut self, id: usize) -> Result<(), String> {
        let child = &mut self.workers[id].child;
        child
            .kill()
            .and_then(|_| child.wait())
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub(super) fn close(mut self) {
        for worker in &mut self.workers {
            worker.jobs.take();
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        for worker in &mut self.workers {
            while Instant::now() < deadline && matches!(worker.child.try_wait(), Ok(None)) {
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pass_host_names_to_ssh() {
        for host in [
            "",
            "-oProxyCommand=x",
            "x:22",
            "a;echo",
            "a b",
            "a\nb",
            "$(cmd)",
        ] {
            assert!(ssh_command(host).is_err());
        }
        assert!(ssh_command("alice@worker-01.lan").is_ok());
    }
}
