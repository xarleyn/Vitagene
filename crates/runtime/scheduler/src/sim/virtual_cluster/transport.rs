//! A queue is scoped to one (tick, direction) pair. Each worker has one
//! immutable message in that queue. Multiple scheduled arrivals refer to the
//! same slot, which the receiver consumes at most once.

use super::*;

type Locations<'a> = (&'a World, &'a [Option<&'a Cell>]);

impl Cluster {
    fn deliver<T>(&mut self, mut slots: Vec<Option<T>>) -> Vec<(usize, T)> {
        let mut pending = Vec::new();
        for (index, packet) in slots.iter().enumerate() {
            if packet.is_none() {
                continue;
            }
            for _ in 0..=u8::from(self.plan.duplicate) {
                let delay = match self.plan.max_delay {
                    u32::MAX => self.rng.next_u32(),
                    limit => self.rng.next_bounded_u32(limit + 1),
                };
                pending.push((delay, index));
            }
        }
        if self.plan.reorder {
            pending.reverse();
        }
        pending.sort_by_key(|&(delay, _)| delay);
        let mut ready = Vec::new();
        let mut elapsed = 0;
        for (delay, index) in pending {
            elapsed = delay;
            self.report.delayed += u64::from(delay > 0);
            if let Some(packet) = slots[index].take() {
                self.report.delivered += 1;
                ready.push((index, packet));
            } else {
                self.report.duplicates += 1;
            }
        }
        self.report.virtual_time = self.report.virtual_time.saturating_add(u64::from(elapsed));
        self.report.reordered += u64::from(!ready.is_sorted_by_key(|(index, _)| *index));
        ready
    }

    pub(super) fn heartbeat(&mut self, tick: Tick) -> Result<(), SimError> {
        self.round(tick, vec![(); usize::from(self.plan.partitions)], None, Ok)?;
        Ok(())
    }

    pub(super) fn round<T, R>(
        &mut self,
        tick: Tick,
        requests: Vec<T>,
        locations: Option<Locations<'_>>,
        execute: impl Fn(T) -> Result<R, SimError>,
    ) -> Result<Vec<R>, SimError> {
        let count = requests.len();
        let mut replies: Vec<_> = (0..count).map(|_| None).collect();
        for (index, request) in self.deliver(requests.into_iter().map(Some).collect()) {
            let worker = index as u8;
            let tick = tick.get();
            if self.plan.fault == Some(FaultV1::Fail { tick, worker }) {
                continue;
            }
            let reply = execute(request)?;
            if self.plan.fault != Some(FaultV1::Drop { tick, worker }) {
                replies[index] = Some(reply);
            }
        }
        let delivered = self.deliver(replies);
        if delivered.len() != count {
            let missing = (0..count)
                .find(|i| !delivered.iter().any(|(slot, _)| slot == i))
                .expect("one unique reply per present worker");
            let location =
                locations.and_then(|(world, cells)| cells[missing].map(|cell| (world, cell)));
            return Err(self.missing(tick, missing as u8, location));
        }
        Ok(delivered.into_iter().map(|(_, packet)| packet).collect())
    }
}
