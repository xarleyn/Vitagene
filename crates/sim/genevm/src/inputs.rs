//! Immutable sensory inputs supplied by perception and typed action intents.

use vitagene_genome::{Channel, ScanChannel};

/// All inputs visible to a cell's VM during one tick.
///
/// Values are raw Q16.16 fixed-point integers. `channels` and `gradients`
/// are indexed by [`Channel::as_u8`], `scan` by scan kind
/// (`ScanChannel::as_u8`, named slots `0..15` including `KIN_MAX..KIN_STRANGER_MIN`),
/// and `received_signals` by the 4-bit slot used in `RECEIVE`.
///
/// Surface/local contact sensor slots (filled for the Ecology ruleset; the
/// Legacy ruleset keeps them zero):
/// * `Channel::Kin` and `SCAN KIN`: Q16.16 relatedness between the cell and
///   its nearest local live neighbor — `KIN1` locus-match similarity
///   (`matched * 65536 / 8`) when both genomes carry a valid cassette, else
///   active-marker Jaccard fallback;
/// * `SCAN NEAREST_DIST`: min-image Euclidean distance (Q16.16) to that
///   nearest local neighbor, or `0` when none is within the sensor radius;
/// * `SCAN NEAREST_DIR`: absolute heading (Q16.16 turns) toward that neighbor,
///   in the same 16-direction convention used by `MOVE`.
/// * `SCAN KIN`, `SCAN NEAREST_DIST`, `SCAN NEAREST_DIR` read `0` when no
///   local neighbor exists; this is a valid reading, not a VM fault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SenseInputs {
    /// External/internal channel values (Q16.16).
    pub channels: [i32; 16],
    /// Field gradients/directions per channel (Q16.16).
    pub gradients: [i32; 16],
    /// Scan results indexed by the `SCAN` 4-bit field.
    pub scan: [i32; 16],
    /// Received chemical/electrical signals indexed by `RECEIVE` slot.
    pub received_signals: [i32; 16],
}

impl Default for SenseInputs {
    fn default() -> Self {
        Self::new()
    }
}

impl SenseInputs {
    /// Create zeroed inputs.
    pub const fn new() -> Self {
        Self {
            channels: [0; 16],
            gradients: [0; 16],
            scan: [0; 16],
            received_signals: [0; 16],
        }
    }

    /// Set a channel value.
    pub fn set_channel(&mut self, channel: Channel, value: i32) {
        self.channels[channel.as_u8() as usize] = value;
    }

    /// Builder form of [`SenseInputs::set_channel`].
    pub fn with_channel(mut self, channel: Channel, value: i32) -> Self {
        self.set_channel(channel, value);
        self
    }

    /// Read a channel value.
    pub fn channel_value(&self, channel: Channel) -> i32 {
        self.channels[channel.as_u8() as usize]
    }

    /// Set a channel gradient value.
    pub fn set_gradient(&mut self, channel: Channel, value: i32) {
        self.gradients[channel.as_u8() as usize] = value;
    }

    /// Builder form of [`SenseInputs::set_gradient`].
    pub fn with_gradient(mut self, channel: Channel, value: i32) -> Self {
        self.set_gradient(channel, value);
        self
    }

    /// Read a channel gradient value.
    pub fn gradient_value(&self, channel: Channel) -> i32 {
        self.gradients[channel.as_u8() as usize]
    }

    /// Set a named scan result.
    pub fn set_scan(&mut self, kind: ScanChannel, value: i32) {
        self.scan[kind.as_u8() as usize] = value;
    }

    /// Builder form of [`SenseInputs::set_scan`].
    pub fn with_scan(mut self, kind: ScanChannel, value: i32) -> Self {
        self.set_scan(kind, value);
        self
    }

    /// Read a named scan result.
    pub fn scan_value(&self, kind: ScanChannel) -> i32 {
        self.scan[kind.as_u8() as usize]
    }
    /// Read `SCAN KIN`: nearest-neighbor relatedness (Q16.16; `KIN1`-aware with
    /// surface-marker Jaccard fallback).
    pub fn kin_similarity(&self) -> i32 {
        self.scan_value(ScanChannel::Kin)
    }
    /// Read `SCAN NEAREST_DIST`: min-image distance to the nearest live cell
    /// (Q16.16 world units; `0` when no local neighbor exists).
    pub fn nearest_distance(&self) -> i32 {
        self.scan_value(ScanChannel::NearestDist)
    }
    /// Read `SCAN NEAREST_DIR`: absolute heading toward the nearest live cell
    /// in the same Q16.16 turn convention consumed by `MOVE`.
    pub fn nearest_direction(&self) -> i32 {
        self.scan_value(ScanChannel::NearestDir)
    }

    /// Set a received-signal slot (`slot >= 16` is ignored).
    pub fn set_received_signal(&mut self, slot: usize, value: i32) {
        if let Some(entry) = self.received_signals.get_mut(slot) {
            *entry = value;
        }
    }

    /// Builder form of [`SenseInputs::set_received_signal`].
    pub fn with_received_signal(mut self, slot: usize, value: i32) -> Self {
        self.set_received_signal(slot, value);
        self
    }

    /// Read a received-signal slot.
    pub fn received_signal(&self, slot: usize) -> i32 {
        self.received_signals.get(slot).copied().unwrap_or(0)
    }
}

/// Typed action intent emitted by GeneVM.
///
/// The VM never mutates the world directly: it only appends these intents to
/// [`CellActions`], which the scheduler validates and resolves deterministically.
/// All numeric payloads are raw Q16.16 values unless documented as indexes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActionIntent {
    /// Move in `heading` direction (Q16.16) by `distance` (Q16.16).
    Move {
        /// Direction/heading (Q16.16).
        heading: i32,
        /// Distance/velocity (Q16.16).
        distance: i32,
    },
    /// Rotate by `delta` (Q16.16).
    Rotate {
        /// Rotation delta (Q16.16).
        delta: i32,
    },
    /// Apply thrust `force` (Q16.16).
    Thrust {
        /// Thrust force (Q16.16).
        force: i32,
    },
    /// Absorb `amount` from substance `channel`.
    Absorb {
        /// Substance/channel id `0..16`.
        channel: u8,
        /// Requested amount (Q16.16).
        amount: i32,
    },
    /// Synthesize `amount` of product `product`.
    Synthesize {
        /// Product channel id `0..16`.
        product: u8,
        /// Requested amount (Q16.16).
        amount: i32,
    },
    /// Convert `amount` from substance `from` into substance `to`.
    Convert {
        /// Source substance id.
        from: u8,
        /// Destination substance id.
        to: u8,
        /// Requested amount (Q16.16).
        amount: i32,
    },
    /// Emit `strength` of signal on `channel`.
    Emit {
        /// Signal channel id `0..16`.
        channel: u8,
        /// Signal strength (Q16.16).
        strength: i32,
    },
    /// Receive from signal `slot` (the register already holds the input value).
    Receive {
        /// Signal slot `0..16`.
        slot: u8,
    },
    /// Attach to neighbor/contact `target` (Q16.16).
    Attach {
        /// Target/contact selector (Q16.16).
        target: i32,
    },
    /// Detach from neighbor/contact `target` (Q16.16).
    Detach {
        /// Target/contact selector (Q16.16).
        target: i32,
    },
    /// Transfer `amount` of `substance` to neighbor `target`.
    Transfer {
        /// Substance id `0..16`.
        substance: u8,
        /// Requested amount (Q16.16).
        amount: i32,
        /// Target/contact selector (Q16.16).
        target: i32,
    },
    /// Prepare genome replication and required resources.
    Replicate,
    /// Trigger cell division (resolved by Evolution after physics/commit).
    Divide,
    /// Enable/express gene at index `gene`.
    Express {
        /// Target gene index.
        gene: u16,
    },
    /// Silence gene at index `gene`.
    Silence {
        /// Target gene index.
        gene: u16,
    },
    /// Repair damage by `amount` (Q16.16).
    Repair {
        /// Repair amount (Q16.16).
        amount: i32,
    },
    /// Reinforce membrane/connections by `amount` (Q16.16).
    Reinforce {
        /// Reinforcement amount (Q16.16).
        amount: i32,
    },
    /// Digest `target` organic matter by up to `amount`.
    Digest {
        /// Target/contact selector (Q16.16).
        target: i32,
        /// Requested amount (Q16.16).
        amount: i32,
    },
    /// Puncture neighbor/membrane `target`.
    Puncture {
        /// Target/contact selector (Q16.16).
        target: i32,
    },
    /// Request horizontal gene exchange with `partner`.
    Exchange {
        /// Partner selector (Q16.16).
        partner: i32,
    },
    /// Integrate a horizontally acquired gene/fragment at `locus`.
    Integrate {
        /// Integration locus/gene slot.
        locus: u16,
    },
}

impl ActionIntent {
    /// True for all 21 action kinds, in docs order (useful for tests/tools).
    pub const ALL_NAMES: [&'static str; 21] = [
        "Move",
        "Rotate",
        "Thrust",
        "Absorb",
        "Synthesize",
        "Convert",
        "Emit",
        "Receive",
        "Attach",
        "Detach",
        "Transfer",
        "Replicate",
        "Divide",
        "Express",
        "Silence",
        "Repair",
        "Reinforce",
        "Digest",
        "Puncture",
        "Exchange",
        "Integrate",
    ];

    /// Stable human-readable action variant name.
    pub const fn name(&self) -> &'static str {
        match self {
            ActionIntent::Move { .. } => "Move",
            ActionIntent::Rotate { .. } => "Rotate",
            ActionIntent::Thrust { .. } => "Thrust",
            ActionIntent::Absorb { .. } => "Absorb",
            ActionIntent::Synthesize { .. } => "Synthesize",
            ActionIntent::Convert { .. } => "Convert",
            ActionIntent::Emit { .. } => "Emit",
            ActionIntent::Receive { .. } => "Receive",
            ActionIntent::Attach { .. } => "Attach",
            ActionIntent::Detach { .. } => "Detach",
            ActionIntent::Transfer { .. } => "Transfer",
            ActionIntent::Replicate => "Replicate",
            ActionIntent::Divide => "Divide",
            ActionIntent::Express { .. } => "Express",
            ActionIntent::Silence { .. } => "Silence",
            ActionIntent::Repair { .. } => "Repair",
            ActionIntent::Reinforce { .. } => "Reinforce",
            ActionIntent::Digest { .. } => "Digest",
            ActionIntent::Puncture { .. } => "Puncture",
            ActionIntent::Exchange { .. } => "Exchange",
            ActionIntent::Integrate { .. } => "Integrate",
        }
    }
}

/// Bounded buffer of action intents emitted during the current VM tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellActions {
    intents: Vec<ActionIntent>,
    limit: usize,
}

impl Default for CellActions {
    fn default() -> Self {
        Self::new()
    }
}

impl CellActions {
    /// Create an empty buffer with the default action limit.
    pub fn new() -> Self {
        Self::with_limit(crate::config::DEFAULT_MAX_ACTIONS_PER_TICK)
    }

    /// Create an empty buffer with an explicit maximum length.
    pub fn with_limit(limit: usize) -> Self {
        Self {
            intents: Vec::with_capacity(limit.min(256)),
            limit,
        }
    }

    /// Clear the buffer and set a new maximum length for the coming tick.
    pub fn reset(&mut self, limit: usize) {
        self.intents.clear();
        self.limit = limit;
    }

    /// Current maximum number of intents.
    pub fn limit(&self) -> usize {
        self.limit
    }

    /// Append an intent if the buffer is below its bound.
    ///
    /// Returns `true` if the intent was stored, `false` if it was dropped.
    pub fn push(&mut self, intent: ActionIntent) -> bool {
        if self.intents.len() >= self.limit {
            return false;
        }
        self.intents.push(intent);
        true
    }

    /// Remove all intents (keeping the current limit and allocation).
    pub fn clear(&mut self) {
        self.intents.clear();
    }

    /// Number of buffered intents.
    pub fn len(&self) -> usize {
        self.intents.len()
    }

    /// True when no intents are buffered.
    pub fn is_empty(&self) -> bool {
        self.intents.is_empty()
    }

    /// Borrow all buffered intents in emission order.
    pub fn as_slice(&self) -> &[ActionIntent] {
        &self.intents
    }

    /// Iterate over buffered intents in emission order.
    pub fn iter(&self) -> std::slice::Iter<'_, ActionIntent> {
        self.intents.iter()
    }

    /// Get one intent by emission index.
    pub fn get(&self, index: usize) -> Option<&ActionIntent> {
        self.intents.get(index)
    }

    /// Consume the buffer and return the underlying intent vector.
    pub fn into_vec(self) -> Vec<ActionIntent> {
        self.intents
    }
}

impl std::ops::Deref for CellActions {
    type Target = [ActionIntent];

    fn deref(&self) -> &Self::Target {
        &self.intents
    }
}
