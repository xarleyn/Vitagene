//! One job per bidirectional QUIC stream, always initiated by the host.
//! The client has no stream for control, persistence or world mutations.
use super::*;
use executor::Sample;
use quinn::{Connection, RecvStream, SendStream};
use vitagene_scheduler::regions::{self, MAX_PAYLOAD_BYTES, RegionPhase, RegionTask};

const JOB_HEADER: usize = 8 + 1 + 1 + 8;
const SIZE_HEADER: usize = 4;
const COMPRESS_FROM: usize = 4096;

fn phase_id(phase: RegionPhase) -> u8 {
    match phase {
        RegionPhase::Fields => 1,
        RegionPhase::GeneVm => 2,
        RegionPhase::Physics => 3,
    }
}

fn phase_from(id: u8) -> Result<RegionPhase> {
    match id {
        1 => Ok(RegionPhase::Fields),
        2 => Ok(RegionPhase::GeneVm),
        3 => Ok(RegionPhase::Physics),
        _ => Err("Неизвестная фаза симуляции".into()),
    }
}

fn encoded(data: &[u8]) -> Result<(u32, std::borrow::Cow<'_, [u8]>)> {
    if data.len() > MAX_PAYLOAD_BYTES {
        return Err("Слишком большой пакет".into());
    }
    if data.len() >= COMPRESS_FROM {
        let compact = zstd::bulk::compress(data, 1).map_err(|e| e.to_string())?;
        if compact.len() < data.len() {
            return Ok((data.len() as u32, compact.into()));
        }
    }
    Ok((0, data.into()))
}

fn decoded(raw: u32, data: Vec<u8>) -> Result<Vec<u8>> {
    if raw == 0 {
        return Ok(data);
    }
    let n = raw as usize;
    if n > MAX_PAYLOAD_BYTES || n <= data.len() {
        return Err("Недопустимый размер распакованного сообщения".into());
    }
    let bytes = zstd::bulk::decompress(&data, n).map_err(|e| e.to_string())?;
    if bytes.len() != n {
        return Err("Неполное сообщение".into());
    }
    Ok(bytes)
}

async fn send(mut stream: SendStream, header: &[u8], data: &[u8]) -> Result<u64> {
    let (raw, bytes) = encoded(data)?;
    stream.write_all(header).await.map_err(|e| e.to_string())?;
    stream
        .write_all(&raw.to_le_bytes())
        .await
        .map_err(|e| e.to_string())?;
    stream.write_all(&bytes).await.map_err(|e| e.to_string())?;
    stream.finish().map_err(|e| e.to_string())?;
    Ok((header.len() + SIZE_HEADER + bytes.len()) as u64)
}

async fn receive<const N: usize>(mut stream: RecvStream) -> Result<([u8; N], Vec<u8>, u64)> {
    let mut header = [0; N];
    let mut raw = [0; SIZE_HEADER];
    stream
        .read_exact(&mut header)
        .await
        .map_err(|e| e.to_string())?;
    stream
        .read_exact(&mut raw)
        .await
        .map_err(|e| e.to_string())?;
    let payload = stream
        .read_to_end(MAX_PAYLOAD_BYTES)
        .await
        .map_err(|e| e.to_string())?;
    let size = (N + SIZE_HEADER + payload.len()) as u64;
    Ok((header, decoded(u32::from_le_bytes(raw), payload)?, size))
}

pub(super) async fn request(
    connection: &Connection,
    tick: u64,
    worker: u8,
    phase: RegionPhase,
    task: &RegionTask,
) -> Result<(Vec<u8>, Sample)> {
    let started = Instant::now();
    let (tx, rx) = connection.open_bi().await.map_err(|e| e.to_string())?;
    let mut header = [0; JOB_HEADER];
    header[..8].copy_from_slice(&tick.to_le_bytes());
    header[8] = worker;
    header[9] = phase_id(phase);
    header[10..].copy_from_slice(&task.units.to_le_bytes());
    let sent = send(tx, &header, &task.payload).await?;
    let (duration, response, received) = receive::<8>(rx).await?;
    let elapsed = started.elapsed().as_micros() as u64;
    let busy = u64::from_le_bytes(duration).min(elapsed);
    Ok((
        response,
        Sample::new(phase, task.units, busy, elapsed, sent + received),
    ))
}

pub(super) async fn perform(
    tx: SendStream,
    rx: RecvStream,
    shared: &Shared,
    connection: &Connection,
) -> Result<()> {
    let (header, payload, received) = receive::<JOB_HEADER>(rx).await?;
    let tick = u64::from_le_bytes(header[..8].try_into().unwrap());
    let worker = header[8];
    let phase = phase_from(header[9])?;
    let units = u64::from_le_bytes(header[10..].try_into().unwrap());
    let (response, busy) = tokio::task::spawn_blocking(move || {
        let start = Instant::now();
        let response = regions::execute(phase, tick, worker, RegionTask { units, payload })?;
        Ok::<_, String>((response, start.elapsed().as_micros() as u64))
    })
    .await
    .map_err(|e| e.to_string())??;
    let sent = send(tx, &busy.to_le_bytes(), &response).await?;
    let mut state = shared.lock().unwrap();
    state.view.tick = tick;
    state.local.record(Sample::new(
        phase,
        units,
        busy,
        connection.rtt().as_micros() as u64,
        sent + received,
    ));
    Ok(())
}
