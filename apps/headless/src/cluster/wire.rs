//! Ordered request/reply framing on a trusted duplex byte stream.
//! Payload validation and genome execution belong to the scheduler.

use std::io::{self, Error, Read, Write};
use vitagene_scheduler::virtual_cluster::{
    MAX_VM_PAYLOAD_BYTES, VmReplyV1, VmRequestV1, execute_vm_request_v1,
};

const PROTOCOL: &[u8] = b"vitagene.genevm/v1";
const HEADER_BYTES: usize = 8 + 1 + 4 + 4;

fn invalid(message: impl Into<String>) -> Error {
    Error::new(io::ErrorKind::InvalidData, message.into())
}

fn hello() -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(PROTOCOL);
    hash.update(crate::version::VERSION.as_bytes());
    hash.update(crate::version::GIT_COMMIT.as_bytes());
    *hash.finalize().as_bytes()
}

pub(super) fn handshake(input: &mut impl Read, output: &mut impl Write) -> io::Result<()> {
    let expected = hello();
    output.write_all(&expected)?;
    output.flush()?;
    let mut received = [0; 32];
    input.read_exact(&mut received)?;
    if received != expected {
        return Err(invalid(
            "Версия протокола или сборка исполнителя отличается",
        ));
    }
    Ok(())
}

fn checksum(header: &[u8], data: &[u8]) -> [u8; 32] {
    *blake3::Hasher::new()
        .update(header)
        .update(data)
        .finalize()
        .as_bytes()
}

fn write_frame(
    out: &mut impl Write,
    tick: u64,
    worker: u8,
    lanes: u32,
    payload: &[u8],
) -> io::Result<()> {
    if payload.len() > MAX_VM_PAYLOAD_BYTES {
        return Err(invalid("Превышен размер пакета GeneVM"));
    }
    let mut header = [0; HEADER_BYTES];
    header[..8].copy_from_slice(&tick.to_le_bytes());
    header[8] = worker;
    header[9..13].copy_from_slice(&lanes.to_le_bytes());
    header[13..].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    out.write_all(&header)?;
    out.write_all(&checksum(&header, payload))?;
    out.write_all(payload)?;
    out.flush()
}

// A clean EOF is valid only between requests.
fn read_frame(input: &mut impl Read) -> io::Result<Option<VmRequestV1>> {
    let mut header = [0; HEADER_BYTES];
    if input.read(&mut header[..1])? == 0 {
        return Ok(None);
    }
    input.read_exact(&mut header[1..])?;
    let len = u32::from_le_bytes(header[13..].try_into().unwrap()) as usize;
    if len > MAX_VM_PAYLOAD_BYTES {
        return Err(invalid("Превышен размер пакета GeneVM"));
    }
    let mut digest = [0; 32];
    input.read_exact(&mut digest)?;
    let mut payload = vec![0; len];
    input.read_exact(&mut payload)?;
    if digest != checksum(&header, &payload) {
        return Err(invalid("Повреждён пакет GeneVM"));
    }
    Ok(Some(VmRequestV1 {
        tick: u64::from_le_bytes(header[..8].try_into().unwrap()),
        worker: header[8],
        lanes: u32::from_le_bytes(header[9..13].try_into().unwrap()),
        payload,
    }))
}

pub(super) fn exchange(
    input: &mut impl Read,
    output: &mut impl Write,
    task: VmRequestV1,
) -> io::Result<VmReplyV1> {
    let VmRequestV1 {
        tick,
        worker,
        lanes,
        payload,
    } = task;
    write_frame(output, tick, worker, lanes, &payload)?;
    drop(payload);
    let response = read_frame(input)?.ok_or_else(|| invalid("Узел закрыл соединение до ответа"))?;
    if (response.tick, response.worker, response.lanes) != (tick, worker, lanes) {
        return Err(invalid("Получен ответ на другое задание GeneVM"));
    }
    Ok(VmReplyV1 {
        tick,
        worker,
        payload: response.payload,
    })
}

pub(super) fn serve(mut input: impl Read, mut output: impl Write) -> io::Result<()> {
    handshake(&mut input, &mut output)?;
    while let Some(task) = read_frame(&mut input)? {
        let lanes = task.lanes;
        let reply = execute_vm_request_v1(task).map_err(|e| invalid(e.to_string()))?;
        write_frame(&mut output, reply.tick, reply.worker, lanes, &reply.payload)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_damaged_truncated_and_oversized_frames() {
        let mut bytes = vec![];
        write_frame(&mut bytes, 2, 1, 4, &[4, 5]).unwrap();
        assert_eq!(
            read_frame(&mut bytes.as_slice()).unwrap().unwrap().payload,
            [4, 5]
        );
        for i in 1..bytes.len() {
            assert!(read_frame(&mut &bytes[..i]).is_err());
        }
        bytes[1] ^= 1;
        assert!(read_frame(&mut bytes.as_slice()).is_err());
        bytes[13..17].fill(255);
        assert!(read_frame(&mut bytes.as_slice()).is_err());
    }

    #[test]
    fn rejects_stale_identity_and_wrong_build() {
        let mut bytes = vec![];
        write_frame(&mut bytes, 2, 1, 4, &[4, 5]).unwrap();
        for (tick, worker, lanes) in [(3, 1, 4), (2, 0, 4), (2, 1, 1)] {
            let task = VmRequestV1 {
                tick,
                worker,
                lanes,
                payload: vec![],
            };
            assert!(exchange(&mut bytes.as_slice(), &mut io::sink(), task).is_err());
        }
        assert!(handshake(&mut &[0; 32][..], &mut io::sink()).is_err());
    }
}
