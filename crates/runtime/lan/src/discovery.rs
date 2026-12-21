//! IPv4 broadcast discovery. Offers never contain the pairing code.
use super::*;
use std::net::{SocketAddr, UdpSocket as StdSocket};
use tokio::net::UdpSocket;

const VERSION: &[u8] = b"Vitagene LAN 3";
const PROBE_SIZE: usize = 768;
// Read the entire IPv4 datagram before enforcing the much smaller protocol
// limit. On Windows a truncated datagram could otherwise end discovery.
const DATAGRAM_CAPACITY: usize = u16::MAX as usize;
const PREFIX: usize = 32;
const MAX_HOSTS: usize = 32;
const REFRESH: Duration = Duration::from_secs(2);
const TTL: Duration = Duration::from_secs(7);

// Hosts that use incompatible job schemas must not enter the work queue.
pub(super) fn version() -> [u8; PREFIX] {
    *blake3::Hasher::new()
        .update(VERSION)
        .update(env!("CARGO_PKG_VERSION").as_bytes())
        .update(env!("VITAGENE_LAN_REVISION").as_bytes())
        .finalize()
        .as_bytes()
}

pub(super) fn fingerprint(cert: &[u8]) -> String {
    blake3::hash(cert).to_hex()[..12].to_ascii_uppercase()
}

#[derive(Clone)]
pub(super) struct Offer {
    pub server: LanServer,
    pub endpoint: SocketAddrV4,
    pub certificate: Vec<u8>,
    seen: Instant,
}

pub(super) fn advertised(address: SocketAddrV4) -> String {
    if !address.ip().is_unspecified() {
        return address.to_string();
    }
    // Ask the OS which local address it would use. No datagram is sent.
    let route = || -> std::io::Result<Ipv4Addr> {
        let socket = StdSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        socket.set_broadcast(true)?;
        socket.connect((Ipv4Addr::BROADCAST, address.port()))?;
        match socket.local_addr()? {
            SocketAddr::V4(addr) => Ok(*addr.ip()),
            _ => Err(std::io::Error::other("IPv4")),
        }
    };
    SocketAddrV4::new(route().unwrap_or(Ipv4Addr::LOCALHOST), address.port()).to_string()
}

fn query() -> [u8; PROBE_SIZE] {
    let mut bytes = [0; PROBE_SIZE];
    bytes[..PREFIX].copy_from_slice(&version());
    bytes
}

pub(super) async fn respond(socket: UdpSocket, port: u16, certificate: Vec<u8>) -> Result<()> {
    let query = query();
    let mut offer = version().to_vec();
    offer.extend(port.to_le_bytes());
    offer.extend(certificate);
    if offer.len() > PROBE_SIZE {
        return Err("Слишком большой сертификат для поиска по UDP".into());
    }
    let mut input = vec![0; DATAGRAM_CAPACITY];
    let mut window = Instant::now();
    let mut sent = 0;
    loop {
        let (size, from) = match socket.recv_from(&mut input).await {
            // The searching PC can close its socket before our offer arrives.
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => continue,
            other => other.map_err(|e| e.to_string())?,
        };
        if input[..size] != query {
            continue;
        }
        if window.elapsed() >= Duration::from_secs(1) {
            window = Instant::now();
            sent = 0;
        }
        if sent < MAX_HOSTS * 2 {
            sent += 1;
            let _ = socket.send_to(&offer, from).await;
        }
    }
}

fn remember(shared: &Shared, from: SocketAddrV4, bytes: &[u8]) {
    if bytes.len() <= PREFIX + 2 || bytes.len() > PROBE_SIZE || !bytes.starts_with(&version()) {
        return;
    }
    let port = u16::from_le_bytes([bytes[PREFIX], bytes[PREFIX + 1]]);
    if port == 0 {
        return;
    }
    let certificate = &bytes[PREFIX + 2..];
    let address = from.to_string();
    let mut state = shared.lock().unwrap();
    // Pin the first offer until it expires. A subsequent datagram cannot
    // replace the certificate between the operator's selection and Join.
    if let Some(known) = state.offers.get_mut(&address) {
        if certificate == known.certificate && port == known.endpoint.port() {
            known.seen = Instant::now();
        }
        return;
    }
    if state.offers.len() >= MAX_HOSTS {
        return;
    }
    let server = LanServer {
        name: format!("Vitagene · {}", fingerprint(certificate)),
        address: address.clone(),
    };
    state.offers.insert(
        address,
        Offer {
            server,
            endpoint: SocketAddrV4::new(*from.ip(), port),
            certificate: certificate.to_owned(),
            seen: Instant::now(),
        },
    );
}

pub(super) async fn search(
    address: SocketAddrV4,
    mut probes: mpsc::Receiver<SocketAddrV4>,
    shared: Shared,
) -> Result<()> {
    let socket = UdpSocket::bind((*address.ip(), 0))
        .await
        .map_err(|e| e.to_string())?;
    socket.set_broadcast(true).map_err(|e| e.to_string())?;
    let probe = query();
    let mut refresh = tokio::time::interval(REFRESH);
    let mut input = vec![0; DATAGRAM_CAPACITY];
    let mut direct = None;
    loop {
        tokio::select! {
            _ = refresh.tick() => {
                shared.lock().unwrap().offers.retain(|_, o| o.seen.elapsed() < TTL);
                if address.port() != 0 {
                    let _ = socket.send_to(&probe, (Ipv4Addr::BROADCAST, address.port())).await;
                    let _ = socket.send_to(&probe, (Ipv4Addr::LOCALHOST, address.port())).await;
                }
                if let Some(peer) = direct {
                    let _ = socket.send_to(&probe, peer).await;
                }
            },
            Some(target) = probes.recv() => {
                direct = Some(target);
                if let Err(e) = socket.send_to(&probe, target).await {
                    shared.lock().unwrap().view.error = Some(format!("Запрос UDP не отправлен — {e}"));
                }
            },
            result = socket.recv_from(&mut input) => {
                match result {
                    Ok((size, SocketAddr::V4(from))) => remember(&shared, from, &input[..size]),
                    // An unanswered direct probe can produce WSAECONNRESET.
                    Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {},
                    Err(e) => return Err(format!("Ошибка поиска UDP — {e}")),
                    _ => {}
                }
            }
        }
    }
}
