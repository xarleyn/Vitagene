//! Connection-scoped regional state. Both ends keep the computed next input
//! and the last result, so either direction can send sparse corrections.
use super::Result;
use std::collections::BTreeMap;
use vitagene_scheduler::regions::{self, MAX_PAYLOAD_BYTES, RegionPhase};

pub(super) type Stamp = [u8; 16];
pub(super) type Part = (u8, u32);
const CAPACITY: usize = 2 * MAX_PAYLOAD_BYTES;
const MAX_PARTS: usize = 128;

#[derive(Default)]
pub(super) struct Store {
    binding: Option<(u64, u8)>,
    parts: BTreeMap<Part, Image>,
    bytes: usize,
}

pub(super) struct Image {
    pub tick: u64,
    pub stamp: Stamp,
    pub input: Vec<u8>,
    pub output: Vec<u8>,
}

impl Image {
    fn size(&self) -> usize {
        self.input.len() + self.output.len()
    }
}

impl Store {
    pub fn bind(&mut self, generation: u64, worker: u8) -> Result<()> {
        if generation == 0 || worker == 0 || worker >= regions::MAX_REGIONS {
            return Err("Неизвестное назначение региона".into());
        }
        let binding = (generation, worker);
        if self.binding.is_some_and(|(previous, slot)| {
            generation < previous || (previous == generation && worker != slot)
        }) {
            return Err("Устаревшее назначение региона".into());
        }
        if self.binding != Some(binding) {
            self.parts.clear();
            self.bytes = 0;
            self.binding = Some(binding);
        }
        Ok(())
    }

    pub fn bytes(&self) -> u64 {
        self.bytes as u64
    }

    pub fn take(&mut self, part: Part, tick: u64) -> Option<Image> {
        let image = self.parts.remove(&part)?;
        self.bytes -= image.size();
        (image.tick < tick).then_some(image)
    }

    // Only called after take. A bounded store may leave a band uncached;
    // that band will be fully synchronized at its next scheduled step.
    pub fn install(
        &mut self,
        part: Part,
        phase: RegionPhase,
        tick: u64,
        request: &[u8],
        reply: &[u8],
    ) {
        if request.is_empty()
            || self.parts.len() >= MAX_PARTS
            || request.len() + reply.len() > CAPACITY - self.bytes
        {
            return;
        }
        let input =
            regions::resident_base(phase, request, reply).unwrap_or_else(|| request.to_vec());
        if input.len() + reply.len() > CAPACITY - self.bytes {
            return;
        }
        let mut hasher = blake3::Hasher::new();
        hasher.update(&tick.to_le_bytes());
        hasher.update(&(input.len() as u64).to_le_bytes());
        hasher.update(&input);
        hasher.update(reply);
        let stamp = hasher.finalize().as_bytes()[..16].try_into().unwrap();
        let image = Image {
            tick,
            stamp,
            input,
            output: reply.to_vec(),
        };
        self.bytes += image.size();
        self.parts.insert(part, image);
    }
}

// Bounded base-128 unsigned integers. An edit advances relative to the end
// of its predecessor, so an input cannot alias a previous edit or loop.
fn push_count(bytes: &mut Vec<u8>, mut n: usize) {
    while n >= 128 {
        bytes.push(n as u8 | 128);
        n >>= 7;
    }
    bytes.push(n as u8);
}

fn count(bytes: &mut &[u8]) -> Option<usize> {
    let mut value = 0;
    for shift in [0, 7, 14, 21] {
        let (byte, tail) = bytes.split_first()?;
        *bytes = tail;
        value |= usize::from(byte & 127) << shift;
        if byte & 128 == 0 {
            return (value <= MAX_PAYLOAD_BYTES).then_some(value);
        }
    }
    None
}

fn equal_prefix(a: &[u8], b: &[u8]) -> usize {
    let mut n = 0;
    // Sparse fields often have long unchanged spans.
    while n + 128 <= a.len() && a[n..n + 128] == b[n..n + 128] {
        n += 128;
    }
    n + a[n..]
        .iter()
        .zip(&b[n..])
        .take_while(|(x, y)| x == y)
        .count()
}

/// Encode the new length, then pairs of skip and literal run. None requests
/// a raw transfer if the delta would not fit or would cost more than a copy.
pub fn patch(base: &[u8], next: &[u8]) -> Option<Vec<u8>> {
    if next.len() > MAX_PAYLOAD_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    push_count(&mut bytes, next.len());
    let mut cursor = 0;
    let shared = next.len().min(base.len());
    while cursor < next.len() {
        let skip = equal_prefix(&base[cursor..shared], &next[cursor..shared]);
        cursor += skip;
        if cursor == next.len() {
            break;
        }
        let start = cursor;
        // Inline gaps smaller than another skip/length pair.
        while cursor + 3 <= shared && base[cursor..cursor + 3] != next[cursor..cursor + 3] {
            cursor += 1;
        }
        if cursor + 3 > shared {
            cursor = next.len();
        }
        push_count(&mut bytes, skip);
        push_count(&mut bytes, cursor - start);
        if bytes.len() + (cursor - start) >= next.len() {
            return None;
        }
        bytes.extend_from_slice(&next[start..cursor]);
    }
    (bytes.len() < next.len()).then_some(bytes)
}

pub fn apply(base: &[u8], mut bytes: &[u8]) -> Option<Vec<u8>> {
    let size = count(&mut bytes)?;
    let mut out = Vec::with_capacity(size);
    while !bytes.is_empty() {
        let skip = count(&mut bytes)?;
        let run = count(&mut bytes)?;
        let at = out.len().checked_add(skip)?;
        if run == 0 || at.checked_add(run)? > size {
            return None;
        }
        if skip != 0 {
            out.extend_from_slice(base.get(out.len()..at)?);
        }
        let (data, tail) = bytes.split_at_checked(run)?;
        out.extend_from_slice(data);
        bytes = tail;
    }
    if out.len() < size {
        out.extend_from_slice(base.get(out.len()..size)?);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrections_handle_sparse_dense_growing_and_shrinking_regions() {
        for len in [0, 1, 2, 15, 127, 128, 237, 8192, 65536] {
            let base = vec![3; len];
            for extra in [0, 1, 9] {
                for step in [1, 2, 4, 17, 256, 4096] {
                    let mut next = vec![3; len + extra];
                    for n in next.iter_mut().step_by(step) {
                        *n = 0;
                    }
                    for (a, b) in [(&base, &next), (&next, &base)] {
                        if let Some(changes) = patch(a, b) {
                            assert!(changes.len() < b.len());
                            assert_eq!(&apply(a, &changes).unwrap(), b);
                        }
                    }
                }
            }
        }
        let zero = vec![0; 1 << 20];
        let mut diff = zero.clone();
        diff[1000] = 9;
        let delta = patch(&zero, &diff).unwrap();
        assert!(delta.len() < 12);
        assert_eq!(apply(&zero, &delta).unwrap(), diff);
    }

    #[test]
    fn rejects_bad_runs_and_old_assignments() {
        for bytes in [
            &[255u8; 5][..],
            &[5, 0, 0],
            &[2, 1, 4, 2],
            &[3, 0, 3, 1],
            &[5],
        ] {
            assert!(apply(&[1, 2], bytes).is_none());
        }
        let mut store = Store::default();
        store.bind(3, 1).unwrap();
        store.install((1, 0), RegionPhase::Fields, 7, b"example", b"result");
        assert!(store.bytes() > 0);
        assert!(store.bind(2, 1).is_err());
        assert!(store.bind(3, 2).is_err());
        store.bind(4, 2).unwrap();
        assert_eq!(store.bytes(), 0);
    }
}
