use super::*;
use quinn::{
    Connection, Endpoint,
    rustls::{
        RootCertStore,
        pki_types::{CertificateDer, PrivatePkcs8KeyDer},
    },
};
use tokio::{net::UdpSocket, task::JoinSet, time::timeout};

const DNS_NAME: &str = "vitagene.local";
const HANDSHAKE: Duration = Duration::from_secs(8);
// Reclaim a slot even while the world is paused if the helper exits without
// delivering its final QUIC close packet. Active jobs have a separate deadline.
const PEER_IDLE: Duration = Duration::from_secs(8);
const HEARTBEAT: Duration = Duration::from_secs(2);
const MAX_ATTEMPTS: u32 = 12;
const CODE_LEN: usize = 8;

fn endpoint(address: SocketAddrV4) -> Result<(Endpoint, Vec<u8>)> {
    let identity =
        rcgen::generate_simple_self_signed(vec![DNS_NAME.into()]).map_err(|e| e.to_string())?;
    let certificate = CertificateDer::from(identity.cert);
    let key = PrivatePkcs8KeyDer::from(identity.signing_key.serialize_der());
    let mut config = quinn::ServerConfig::with_single_cert(vec![certificate.clone()], key.into())
        .map_err(|e| e.to_string())?;
    let mut transport = quinn::TransportConfig::default();
    transport
        .max_concurrent_uni_streams(0u32.into())
        .max_concurrent_bidi_streams(1u32.into())
        .max_idle_timeout(Some(PEER_IDLE.try_into().expect("bounded QUIC timeout")))
        .keep_alive_interval(Some(HEARTBEAT));
    config.transport_config(Arc::new(transport));
    let endpoint = Endpoint::server(config, address.into()).map_err(|e| e.to_string())?;
    Ok((endpoint, certificate.to_vec()))
}

fn pairing_code() -> Result<String> {
    let mut bytes = [0; 8];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(format!("{:08}", u64::from_le_bytes(bytes) % 100_000_000))
}

async fn admit(incoming: quinn::Incoming, code: String) -> Result<Connection> {
    let connection = incoming.await.map_err(|e| e.to_string())?;
    let (mut send, mut receive) = connection.accept_bi().await.map_err(|e| e.to_string())?;
    let identity = receive
        .read_to_end(32 + CODE_LEN)
        .await
        .map_err(|e| e.to_string())?;
    if identity.strip_prefix(discovery::version().as_slice()) != Some(code.as_bytes()) {
        connection.close(1u32.into(), b"pairing rejected");
        return Err("Неверный код или версия игры".into());
    }
    send.write_all(b"OK").await.map_err(|e| e.to_string())?;
    send.finish().map_err(|e| e.to_string())?;
    Ok(connection)
}

async fn host(address: SocketAddrV4, shared: Shared) -> Result<()> {
    let udp = UdpSocket::bind(address)
        .await
        .map_err(|e| format!("Порт поиска {} недоступен — {e}", address.port()))?;
    let port = udp.local_addr().map_err(|e| e.to_string())?.port();
    let (server, certificate) = endpoint(SocketAddrV4::new(*address.ip(), 0))?;
    let code = pairing_code()?;
    {
        let mut state = shared.lock().unwrap();
        state.view.address = discovery::advertised(SocketAddrV4::new(*address.ip(), port));
        state.view.mode = LanMode::Hosting;
        state.view.code = code.clone();
        state.view.status = format!("Отпечаток {} · QUIC", discovery::fingerprint(&certificate));
    }
    let discovery = discovery::respond(
        udp,
        server.local_addr().map_err(|e| e.to_string())?.port(),
        certificate,
    );
    tokio::pin!(discovery);
    let mut pending = JoinSet::new();
    let mut window = Instant::now();
    let mut attempts = 0;
    loop {
        tokio::select! {
            result = &mut discovery => return result,
            Some(incoming) = server.accept() => {
                if window.elapsed() >= Duration::from_secs(60) {
                    window = Instant::now();
                    attempts = 0;
                }
                let full = {
                    let mut state = shared.lock().unwrap();
                    state.reap() + pending.len() >= state.capacity()
                };
                if full || attempts >= MAX_ATTEMPTS {
                    incoming.refuse();
                    continue;
                }
                if !incoming.remote_address_validated() && incoming.may_retry() {
                    let _ = incoming.retry();
                    continue;
                }
                attempts += 1;
                pending.spawn(timeout(HANDSHAKE, admit(incoming, code.clone())));
            }
            Some(result) = pending.join_next() => {
                if let Ok(Ok(Ok(connection))) = result {
                    attempts = attempts.saturating_sub(1);
                    shared.lock().unwrap().admit(executor::Peer::new(connection));
                }
            }
        }
    }
}

async fn connect(
    offer: discovery::Offer,
    code: String,
    local: Ipv4Addr,
) -> Result<(Endpoint, Connection)> {
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(offer.certificate))
        .map_err(|_| "Неверный сертификат ведущего")?;
    let mut config =
        quinn::ClientConfig::with_root_certificates(Arc::new(roots)).map_err(|e| e.to_string())?;
    let mut transport = quinn::TransportConfig::default();
    transport
        .max_concurrent_uni_streams(0u32.into())
        .max_concurrent_bidi_streams(2u32.into());
    config.transport_config(Arc::new(transport));
    let mut endpoint =
        Endpoint::client(SocketAddrV4::new(local, 0).into()).map_err(|e| e.to_string())?;
    endpoint.set_default_client_config(config);
    let connection = endpoint
        .connect(offer.endpoint.into(), DNS_NAME)
        .map_err(|e| e.to_string())?
        .await
        .map_err(|e| format!("Не удалось установить соединение QUIC — {e}"))?;
    let (mut tx, mut rx) = connection.open_bi().await.map_err(|e| e.to_string())?;
    let mut identity = discovery::version().to_vec();
    identity.extend(code.as_bytes());
    tx.write_all(&identity).await.map_err(|e| e.to_string())?;
    tx.finish().map_err(|e| e.to_string())?;
    if rx.read_to_end(2).await.ok().as_deref() != Some(&b"OK"[..]) {
        return Err("Ведущий отклонил подключение. Проверьте код и версию игры".into());
    }
    Ok((endpoint, connection))
}

async fn work(
    offer: discovery::Offer,
    code: String,
    local: Ipv4Addr,
    shared: Shared,
) -> Result<()> {
    let name = offer.server.name.clone();
    let (_endpoint, connection) = timeout(HANDSHAKE, connect(offer, code, local))
        .await
        .map_err(|_| "Ведущий не ответил вовремя")??;
    {
        let mut state = shared.lock().unwrap();
        state.view.mode = LanMode::Working;
        state.view.status = format!("Подключено к {name}");
    }
    let mut store = resident::Store::default();
    loop {
        let (tx, rx) = connection
            .accept_bi()
            .await
            .map_err(|_| "Ведущий отключился")?;
        timeout(
            WORK_TIMEOUT,
            wire::perform(tx, rx, &shared, &connection, &mut store),
        )
        .await
        .map_err(|_| "Превышено время выполнения работы")??;
    }
}

fn probe_address(address: &str) -> Option<SocketAddrV4> {
    let address = address.trim();
    let target = address.parse::<SocketAddrV4>().ok().or_else(|| {
        address
            .parse::<Ipv4Addr>()
            .ok()
            .map(|ip| SocketAddrV4::new(ip, DISCOVERY_PORT))
    })?;
    let ip = target.ip();
    (target.port() != 0 && !ip.is_unspecified() && !ip.is_multicast() && !ip.is_broadcast())
        .then_some(target)
}

pub(super) async fn control(
    address: SocketAddrV4,
    mut commands: mpsc::Receiver<LanAction>,
    shared: Shared,
) {
    let mut current = JoinSet::new();
    let mut probe: Option<mpsc::Sender<SocketAddrV4>> = None;
    loop {
        let action = tokio::select! {
            Some(result) = current.join_next() => {
                let mut state = shared.lock().unwrap();
                state.stop();
                state.view.error = Some(match result {
                    Ok(Err(message)) => message,
                    _ => "Сетевой сеанс завершён".into()
                });
                continue;
            },
            action = commands.recv() => action,
        };
        let mut offer = None;
        match &action {
            Some(LanAction::Probe(target)) => {
                let sent = probe_address(target)
                    .zip(probe.as_ref())
                    .is_some_and(|(address, tx)| tx.try_send(address).is_ok());
                shared.lock().unwrap().view.error =
                    (!sent).then(|| "Начните поиск и укажите адрес IPv4 с портом".into());
                continue;
            }
            Some(LanAction::Join { server, code }) => {
                let mut state = shared.lock().unwrap();
                if code.len() != CODE_LEN || !code.bytes().all(|c| c.is_ascii_digit()) {
                    state.view.error = Some("Введите восемь цифр с основного ПК".into());
                    continue;
                }
                // Bind the command to the selected fingerprint, even when a
                // refreshed offer arrives between a UI read and this command.
                offer = state
                    .offers
                    .get(&server.address)
                    .filter(|o| &o.server == server)
                    .cloned();
                if offer.is_none() {
                    state.view.error =
                        Some("Обновите список и выберите доступный компьютер".into());
                    continue;
                }
            }
            _ => {}
        }
        current.shutdown().await;
        probe = None;
        let mut state = shared.lock().unwrap();
        state.stop();
        match action {
            Some(LanAction::Host) => {
                current.spawn(host(address, shared.clone()));
            }
            Some(LanAction::Search) => {
                state.view.mode = LanMode::Searching;
                state.view.status = "Ищем ведущие компьютеры по UDP".into();
                let (send, receive) = mpsc::channel(COMMAND_LIMIT);
                probe = Some(send);
                current.spawn(discovery::search(address, receive, shared.clone()));
            }
            Some(LanAction::Join { server, code }) => {
                state.view.mode = LanMode::Connecting;
                state.view.address = server.address;
                state.view.status = "Проверяем соединение QUIC".into();
                current.spawn(work(offer.unwrap(), code, *address.ip(), shared.clone()));
            }
            Some(LanAction::Stop | LanAction::Probe(_)) => {}
            None => break,
        }
    }
}
