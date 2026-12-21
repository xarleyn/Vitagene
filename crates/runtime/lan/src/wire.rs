//! One job per bidirectional QUIC stream, always initiated by the host.
//! The client has no stream for control, persistence or world mutations.
use super::*;
use executor::Sample;
use quinn::{Connection, RecvStream, SendStream};
use vitagene_scheduler::regions::{self, MAX_PAYLOAD_BYTES, RegionPhase, RegionTask};

const JOB_HEADER: usize = 8 + 1 + 1 + 8 + 8 + 4 + 1 + 16;
const RESULT_HEADER: usize = 8 + 1;
const FULL: u8 = 0;
const PATCH: u8 = 1;
const RESYNC: u8 = 2;
const SIZE_HEADER: usize = 4;
const COMPRESS_FROM: usize = 4096;

pub(super) fn phase_id(phase: RegionPhase) -> u8 {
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
    generation: u64,
    store: &tokio::sync::Mutex<resident::Store>,
) -> Result<(Vec<u8>, Sample)> {
    let started = Instant::now();
    let mut store = store.lock().await;
    store.bind(generation, worker)?;
    let part = (
        phase_id(phase),
        regions::resident_part(phase, &task.payload),
    );
    let mut prior = store.take(part, tick);
    let mut header = [0; JOB_HEADER];
    header[..8].copy_from_slice(&tick.to_le_bytes());
    header[8] = worker;
    header[9] = part.0;
    header[10..18].copy_from_slice(&task.units.to_le_bytes());
    header[18..26].copy_from_slice(&generation.to_le_bytes());
    header[26..30].copy_from_slice(&part.1.to_le_bytes());
    let mut bytes = 0;
    loop {
        let changes = prior
            .as_ref()
            .and_then(|image| resident::patch(&image.input, &task.payload));
        let patch = changes.is_some();
        if let Some(image) = prior.as_ref().filter(|_| patch) {
            header[30] = PATCH;
            header[31..].copy_from_slice(&image.stamp);
        } else {
            prior = None;
            header[30..].fill(0);
        }
        let (tx, rx) = connection.open_bi().await.map_err(|e| e.to_string())?;
        bytes += send(tx, &header, changes.as_deref().unwrap_or(&task.payload)).await?;
        let (result, payload, received) = receive::<RESULT_HEADER>(rx).await?;
        bytes += received;
        let response = match result[8] {
            FULL => payload,
            PATCH => prior
                .as_ref()
                .and_then(|image| resident::apply(&image.output, &payload))
                .ok_or("Не удалось восстановить результат участка")?,
            RESYNC if patch && payload.is_empty() => {
                // A missing base never executes a task. Retry once from the
                // original authoritative input under the same deadline.
                prior = None;
                continue;
            }
            _ => return Err("Неизвестный ответ исполнителя".into()),
        };
        drop(prior);
        store.install(part, phase, tick, &task.payload, &response);
        let elapsed = started.elapsed().as_micros() as u64;
        let busy = u64::from_le_bytes(result[..8].try_into().unwrap()).min(elapsed);
        return Ok((
            response,
            Sample::new(phase, task.units, busy, elapsed, bytes).transfer(
                worker,
                store.bytes(),
                patch,
            ),
        ));
    }
}

pub(super) async fn perform(
    tx: SendStream,
    rx: RecvStream,
    shared: &Shared,
    connection: &Connection,
    store: &mut resident::Store,
) -> Result<()> {
    let (header, data, received) = receive::<JOB_HEADER>(rx).await?;
    let tick = u64::from_le_bytes(header[..8].try_into().unwrap());
    let worker = header[8];
    let phase = phase_from(header[9])?;
    let units = u64::from_le_bytes(header[10..18].try_into().unwrap());
    let generation = u64::from_le_bytes(header[18..26].try_into().unwrap());
    let part = (
        header[9],
        u32::from_le_bytes(header[26..30].try_into().unwrap()),
    );
    store.bind(generation, worker)?;
    let previous = store.take(part, tick);
    let mut result = [0; RESULT_HEADER];
    let (payload, base) = match header[30] {
        FULL => (data, None),
        PATCH => {
            let Some(image) = previous.filter(|p| p.stamp == header[31..]) else {
                result[8] = RESYNC;
                send(tx, &result, &[]).await?;
                return Ok(());
            };
            let input =
                resident::apply(&image.input, &data).ok_or("Ошибка при обновлении участка")?;
            (input, Some(image.output))
        }
        _ => return Err("Неизвестный режим передачи".into()),
    };
    if regions::resident_part(phase, &payload) != part.1 {
        return Err("Задание относится к другому участку".into());
    }
    let (request, response, busy) = tokio::task::spawn_blocking(move || {
        let start = Instant::now();
        let task = RegionTask { units, payload };
        let response = regions::execute_retained(phase, tick, worker, &task)?;
        Ok::<_, String>((task.payload, response, start.elapsed().as_micros() as u64))
    })
    .await
    .map_err(|e| e.to_string())??;
    let changes = base
        .as_deref()
        .and_then(|output| resident::patch(output, &response));
    result[..8].copy_from_slice(&busy.to_le_bytes());
    result[8] = if changes.is_some() { PATCH } else { FULL };
    store.install(part, phase, tick, &request, &response);
    let sent = send(tx, &result, changes.as_deref().unwrap_or(&response)).await?;
    let mut state = shared.lock().unwrap();
    state.view.tick = tick;
    state.local.record(
        Sample::new(
            phase,
            units,
            busy,
            connection.rtt().as_micros() as u64,
            sent + received,
        )
        .transfer(worker, store.bytes(), header[30] == PATCH),
    );
    Ok(())
}
