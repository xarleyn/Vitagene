//! Bounded deterministic execution trace ring buffer.

use std::collections::VecDeque;

use vitagene_genome::Opcode;

use crate::inputs::ActionIntent;
use crate::state::FaultKind;

/// One trace record for an executed instruction (including faulting NOPs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceEvent {
    /// VM tick number (starts at 1).
    pub tick: u64,
    /// Gene index being executed.
    pub gene: u16,
    /// Instruction pointer within the gene before execution.
    pub ip: u32,
    /// Raw 32-bit instruction word.
    pub word: u32,
    /// Decoded opcode, or `None` for an unknown/invalid opcode word.
    pub opcode: Option<Opcode>,
    /// Register written by this instruction (`register index`, new value).
    pub reg_write: Option<(u8, i32)>,
    /// Fuel deducted for the instruction (negative or zero).
    pub fuel_delta: i32,
    /// Intent accepted into the tick's action buffer, if any.
    pub action: Option<ActionIntent>,
    /// True when the instruction caused a fault (unknown opcode/bad operand).
    pub fault: bool,
    /// Typed fault reason when `fault` is true, otherwise `None`.
    pub fault_kind: Option<FaultKind>,
}

/// Fixed-capacity ring buffer of [`TraceEvent`]s.
///
/// Events are stored in chronological order from oldest to newest. When full,
/// pushing a new event evicts the oldest one and increments [`Self::dropped`].
/// Capacity 0 disables storage while still counting dropped events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceBuffer {
    events: VecDeque<TraceEvent>,
    capacity: usize,
    dropped: u64,
}

impl TraceBuffer {
    /// Create a buffer holding at most `capacity` most recent events.
    pub fn new(capacity: usize) -> Self {
        Self {
            events: VecDeque::with_capacity(capacity.min(4096)),
            capacity,
            dropped: 0,
        }
    }

    /// Maximum number of stored events.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Change capacity, dropping oldest events if necessary.
    pub fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity;
        while self.events.len() > capacity {
            self.events.pop_front();
            self.dropped = self.dropped.saturating_add(1);
        }
        if capacity == 0 {
            self.events.clear();
        }
    }

    /// Append an event, evicting the oldest when at capacity.
    pub fn push(&mut self, event: TraceEvent) {
        if self.capacity == 0 {
            self.dropped = self.dropped.saturating_add(1);
            return;
        }
        if self.events.len() >= self.capacity {
            self.events.pop_front();
            self.dropped = self.dropped.saturating_add(1);
        }
        self.events.push_back(event);
    }

    /// Account for one skipped trace event without constructing it (capacity 0).
    pub(crate) fn record_dropped(&mut self) {
        self.dropped = self.dropped.saturating_add(1);
    }

    /// Number of stored events.
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// True when no events are stored.
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// Total number of events evicted or skipped because of capacity.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Remove all stored events (but keep the dropped counter).
    pub fn clear(&mut self) {
        self.events.clear();
    }

    /// Iterate oldest to newest.
    pub fn iter(&self) -> std::collections::vec_deque::Iter<'_, TraceEvent> {
        self.events.iter()
    }

    /// Get the `index`-th event from the oldest stored (`0` = oldest).
    pub fn get(&self, index: usize) -> Option<&TraceEvent> {
        self.events.get(index)
    }

    /// Most recently stored event.
    pub fn latest(&self) -> Option<&TraceEvent> {
        self.events.back()
    }

    /// Copy all stored events oldest to newest.
    pub fn to_vec(&self) -> Vec<TraceEvent> {
        self.events.iter().cloned().collect()
    }
}

impl Default for TraceBuffer {
    fn default() -> Self {
        Self::new(crate::config::DEFAULT_TRACE_CAPACITY)
    }
}

impl<'a> IntoIterator for &'a TraceBuffer {
    type Item = &'a TraceEvent;
    type IntoIter = std::collections::vec_deque::Iter<'a, TraceEvent>;

    fn into_iter(self) -> Self::IntoIter {
        self.events.iter()
    }
}
