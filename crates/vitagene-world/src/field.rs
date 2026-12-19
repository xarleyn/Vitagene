//! Dense field storage and flow field buffers.
//!
//! Each scalar environment channel is stored as a dense row-major grid with
//! explicit current and next buffers for double-buffered (Jacobi) updates.
//! Authoritative values are fixed-point [`Fx`] integers; no floats are stored.

use std::array;
use std::fmt;

use vitagene_core::{Fx, Vec2};
use vitagene_signaling::MAX_SIGNAL_CHANNELS;

/// Number of matter channels audited for conservation in v1.
pub const MATTER_CHANNEL_COUNT: usize = 4;

/// Number of non-matter channels excluded from the v1 matter audit.
pub const NON_MATTER_CHANNEL_COUNT: usize = 3;

/// Enumerated scalar environment channels.
///
/// Additional channels can be added in later versions; storage arrays are
/// indexed by [`FieldChannel::index`] and have length [`FieldChannel::COUNT`].
///
/// For the v1 matter audit (ADR-0009) the channels are partitioned into:
///
/// * **Matter**: [`FieldChannel::Nutrients`] (N), [`FieldChannel::Toxins`] (X),
///   [`FieldChannel::Oxygen`] (O2), and [`FieldChannel::CarbonDioxide`] (CO2).
///   These are the scalar field pools that enter the conserved matter balance.
///   Food and biomass are cell pools, not field channels.
/// * **Non-matter**: [`FieldChannel::Light`] is external energy, not mass;
///   [`FieldChannel::Temperature`] is a physical state of the medium;
///   [`FieldChannel::Signal`] is an information carrier excluded from the
///   conserved matter audit by v1 policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FieldChannel {
    Light,
    Nutrients,
    Temperature,
    Toxins,
    Oxygen,
    CarbonDioxide,
    Signal,
}

impl FieldChannel {
    /// All scalar channels in stable index order.
    pub const ALL: [FieldChannel; 7] = [
        FieldChannel::Light,
        FieldChannel::Nutrients,
        FieldChannel::Temperature,
        FieldChannel::Toxins,
        FieldChannel::Oxygen,
        FieldChannel::CarbonDioxide,
        FieldChannel::Signal,
    ];

    /// Number of scalar channels.
    pub const COUNT: usize = 7;

    /// Matter channels audited for conservation in v1, in stable index order.
    pub const MATTER_CHANNELS: [FieldChannel; MATTER_CHANNEL_COUNT] = [
        FieldChannel::Nutrients,
        FieldChannel::Toxins,
        FieldChannel::Oxygen,
        FieldChannel::CarbonDioxide,
    ];

    /// Non-matter channels excluded from the v1 matter audit, in stable index
    /// order.
    pub const NON_MATTER_CHANNELS: [FieldChannel; NON_MATTER_CHANNEL_COUNT] = [
        FieldChannel::Light,
        FieldChannel::Temperature,
        FieldChannel::Signal,
    ];

    /// Returns `true` when the channel is a conserved matter pool in v1.
    ///
    /// Matter channels are `Nutrients`, `Toxins`, `Oxygen`, and
    /// `CarbonDioxide`. `Light` (external energy), `Temperature` (physical
    /// state), and `Signal` (information carrier, excluded by v1 policy) are
    /// not matter channels.
    pub const fn is_matter(self) -> bool {
        matches!(
            self,
            FieldChannel::Nutrients
                | FieldChannel::Toxins
                | FieldChannel::Oxygen
                | FieldChannel::CarbonDioxide
        )
    }

    /// Returns `true` when the channel is excluded from the v1 matter audit.
    ///
    /// Always the logical negation of [`FieldChannel::is_matter`].
    pub const fn is_non_matter(self) -> bool {
        !self.is_matter()
    }

    /// Stable index of the channel in `[0, COUNT)`.
    pub const fn index(self) -> usize {
        match self {
            FieldChannel::Light => 0,
            FieldChannel::Nutrients => 1,
            FieldChannel::Temperature => 2,
            FieldChannel::Toxins => 3,
            FieldChannel::Oxygen => 4,
            FieldChannel::CarbonDioxide => 5,
            FieldChannel::Signal => 6,
        }
    }

    /// Reconstructs a channel from its stable index.
    pub const fn from_index(index: usize) -> Option<FieldChannel> {
        match index {
            0 => Some(FieldChannel::Light),
            1 => Some(FieldChannel::Nutrients),
            2 => Some(FieldChannel::Temperature),
            3 => Some(FieldChannel::Toxins),
            4 => Some(FieldChannel::Oxygen),
            5 => Some(FieldChannel::CarbonDioxide),
            6 => Some(FieldChannel::Signal),
            _ => None,
        }
    }

    /// Stable lowercase identifier (for logs, configuration, and snapshots).
    pub const fn name(self) -> &'static str {
        match self {
            FieldChannel::Light => "light",
            FieldChannel::Nutrients => "nutrients",
            FieldChannel::Temperature => "temperature",
            FieldChannel::Toxins => "toxins",
            FieldChannel::Oxygen => "oxygen",
            FieldChannel::CarbonDioxide => "carbon_dioxide",
            FieldChannel::Signal => "signal",
        }
    }
}

impl fmt::Display for FieldChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Matter channels audited for conservation in v1, in stable index order.
///
/// Module-level alias of [`FieldChannel::MATTER_CHANNELS`].
pub const MATTER_CHANNELS: [FieldChannel; MATTER_CHANNEL_COUNT] = FieldChannel::MATTER_CHANNELS;

/// Non-matter channels excluded from the v1 matter audit, in stable index
/// order.
///
/// Module-level alias of [`FieldChannel::NON_MATTER_CHANNELS`].
pub const NON_MATTER_CHANNELS: [FieldChannel; NON_MATTER_CHANNEL_COUNT] =
    FieldChannel::NON_MATTER_CHANNELS;

/// Errors from field storage and flow field operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FieldError {
    #[error("field dimensions must be non-zero")]
    ZeroDimensions,
    #[error("field grid is too large to allocate")]
    GridTooLarge,
    #[error("cell ({x}, {y}) is outside the field grid")]
    OutOfBounds { x: u32, y: u32 },
    #[error("signal channel count {0} must be in 1..={max}", max = MAX_SIGNAL_CHANNELS)]
    InvalidSignalChannelCount(u8),
    #[error("signal channel {channel} is out of range")]
    SignalChannelOutOfRange { channel: u8 },
}

fn validate_dims(width: u32, height: u32) -> Result<usize, FieldError> {
    if width == 0 || height == 0 {
        return Err(FieldError::ZeroDimensions);
    }
    let count = (width as usize)
        .checked_mul(height as usize)
        .ok_or(FieldError::GridTooLarge)?;
    // Every cell occupies at least 4 bytes in one buffer; Vec requires the
    // byte length to stay within isize::MAX.
    if count > (isize::MAX as usize) / 4 {
        return Err(FieldError::GridTooLarge);
    }
    Ok(count)
}

/// Double-buffered dense storage for all scalar field channels.
///
/// Indexing is row-major (`index = y * width + x`). Reading uses the current
/// buffer; chemistry writes into the next buffer and swaps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldStorage {
    width: u32,
    height: u32,
    current: [Vec<Fx>; FieldChannel::COUNT],
    next: [Vec<Fx>; FieldChannel::COUNT],
    /// Extra chemical signal layers for species `1..signal_channel_count`.
    /// Species `0` is the legacy [`FieldChannel::Signal`] buffer above, so the
    /// legacy single-channel configuration allocates no extra grids.
    extra_signal_current: Vec<Vec<Fx>>,
    extra_signal_next: Vec<Vec<Fx>>,
}

impl FieldStorage {
    /// Allocates zero-filled current and next buffers for a `width x height` grid.
    pub fn new(width: u32, height: u32) -> Result<Self, FieldError> {
        Self::new_with_signal_channels(width, height, 1)
    }

    /// Allocates scalar field buffers with `signal_channel_count` chemical
    /// signal species (`1..=MAX_SIGNAL_CHANNELS`). Species `0` reuses the
    /// legacy `Signal` channel; only extra species allocate additional grids.
    pub fn new_with_signal_channels(
        width: u32,
        height: u32,
        signal_channel_count: usize,
    ) -> Result<Self, FieldError> {
        if signal_channel_count == 0 || signal_channel_count > MAX_SIGNAL_CHANNELS {
            return Err(FieldError::InvalidSignalChannelCount(
                signal_channel_count.min(u8::MAX as usize) as u8,
            ));
        }
        let count = validate_dims(width, height)?;
        let current = array::from_fn(|_| vec![Fx::ZERO; count]);
        let next = array::from_fn(|_| vec![Fx::ZERO; count]);
        let extra = signal_channel_count - 1;
        let extra_signal_current = (0..extra).map(|_| vec![Fx::ZERO; count]).collect();
        let extra_signal_next = (0..extra).map(|_| vec![Fx::ZERO; count]).collect();
        Ok(Self {
            width,
            height,
            current,
            next,
            extra_signal_current,
            extra_signal_next,
        })
    }

    /// Number of chemical signal species stored (at least one: legacy
    /// `Signal` is species `0`).
    pub fn signal_channel_count(&self) -> usize {
        1 + self.extra_signal_current.len()
    }

    /// Grid width in cells.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Grid height in cells.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Total number of cells.
    pub fn cell_count(&self) -> usize {
        self.width as usize * self.height as usize
    }

    fn linear(&self, x: u32, y: u32) -> usize {
        assert!(
            x < self.width && y < self.height,
            "field cell ({x}, {y}) is out of bounds ({} x {})",
            self.width,
            self.height
        );
        y as usize * self.width as usize + x as usize
    }

    fn linear_checked(&self, x: u32, y: u32) -> Result<usize, FieldError> {
        if x < self.width && y < self.height {
            Ok(y as usize * self.width as usize + x as usize)
        } else {
            Err(FieldError::OutOfBounds { x, y })
        }
    }

    /// Returns the current value of a cell, or `None` if out of bounds.
    pub fn try_get(&self, channel: FieldChannel, x: u32, y: u32) -> Option<Fx> {
        let index = self.linear_checked(x, y).ok()?;
        Some(self.current[channel.index()][index])
    }

    /// Returns the current value of a cell.
    ///
    /// # Panics
    ///
    /// Panics if `(x, y)` is outside the grid.
    pub fn get(&self, channel: FieldChannel, x: u32, y: u32) -> Fx {
        let index = self.linear(x, y);
        self.current[channel.index()][index]
    }

    /// Returns the next-buffer value of a cell, or `None` if out of bounds.
    pub fn try_get_next(&self, channel: FieldChannel, x: u32, y: u32) -> Option<Fx> {
        let index = self.linear_checked(x, y).ok()?;
        Some(self.next[channel.index()][index])
    }

    /// Returns the next-buffer value of a cell.
    ///
    /// # Panics
    ///
    /// Panics if `(x, y)` is outside the grid.
    pub fn get_next(&self, channel: FieldChannel, x: u32, y: u32) -> Fx {
        let index = self.linear(x, y);
        self.next[channel.index()][index]
    }

    /// Sets the current-buffer value of a cell if in bounds.
    pub fn try_set(
        &mut self,
        channel: FieldChannel,
        x: u32,
        y: u32,
        value: Fx,
    ) -> Result<(), FieldError> {
        let index = self.linear_checked(x, y)?;
        self.current[channel.index()][index] = value;
        Ok(())
    }

    /// Sets the current-buffer value of a cell.
    ///
    /// # Panics
    ///
    /// Panics if `(x, y)` is outside the grid.
    pub fn set(&mut self, channel: FieldChannel, x: u32, y: u32, value: Fx) {
        let index = self.linear(x, y);
        self.current[channel.index()][index] = value;
    }

    /// Sets the next-buffer value of a cell if in bounds.
    pub fn try_set_next(
        &mut self,
        channel: FieldChannel,
        x: u32,
        y: u32,
        value: Fx,
    ) -> Result<(), FieldError> {
        let index = self.linear_checked(x, y)?;
        self.next[channel.index()][index] = value;
        Ok(())
    }

    /// Sets the next-buffer value of a cell.
    ///
    /// # Panics
    ///
    /// Panics if `(x, y)` is outside the grid.
    pub fn set_next(&mut self, channel: FieldChannel, x: u32, y: u32, value: Fx) {
        let index = self.linear(x, y);
        self.next[channel.index()][index] = value;
    }

    // ----- Configurable chemical signal layers -----

    fn signal_layer_index(&self, channel: u8) -> Result<Option<usize>, FieldError> {
        if channel == 0 {
            return Ok(None);
        }
        let extra = channel as usize - 1;
        if extra < self.extra_signal_current.len() {
            Ok(Some(extra))
        } else {
            Err(FieldError::SignalChannelOutOfRange { channel })
        }
    }

    /// Current-buffer slice for a chemical signal species (`0` is the legacy
    /// `Signal` channel; higher species are extra configured layers).
    ///
    /// # Panics
    ///
    /// Panics if `channel >= signal_channel_count()`.
    pub fn current_signal(&self, channel: u8) -> &[Fx] {
        match self.signal_layer_index(channel) {
            Ok(None) => self.current[FieldChannel::Signal.index()].as_slice(),
            Ok(Some(extra)) => self.extra_signal_current[extra].as_slice(),
            Err(_) => panic!(
                "signal channel {channel} is out of bounds (count {})",
                self.signal_channel_count()
            ),
        }
    }

    /// Mutable current-buffer slice for a chemical signal species.
    pub fn current_signal_mut(&mut self, channel: u8) -> &mut [Fx] {
        let count = self.signal_channel_count();
        match self.signal_layer_index(channel) {
            Ok(None) => self.current[FieldChannel::Signal.index()].as_mut_slice(),
            Ok(Some(extra)) => self.extra_signal_current[extra].as_mut_slice(),
            Err(_) => panic!("signal channel {channel} is out of bounds (count {count})"),
        }
    }

    /// Next-buffer slice for a chemical signal species.
    pub fn next_signal(&self, channel: u8) -> &[Fx] {
        match self.signal_layer_index(channel) {
            Ok(None) => self.next[FieldChannel::Signal.index()].as_slice(),
            Ok(Some(extra)) => self.extra_signal_next[extra].as_slice(),
            Err(_) => panic!(
                "signal channel {channel} is out of bounds (count {})",
                self.signal_channel_count()
            ),
        }
    }

    /// Mutable next-buffer slice for a chemical signal species.
    pub fn next_signal_mut(&mut self, channel: u8) -> &mut [Fx] {
        let count = self.signal_channel_count();
        match self.signal_layer_index(channel) {
            Ok(None) => self.next[FieldChannel::Signal.index()].as_mut_slice(),
            Ok(Some(extra)) => self.extra_signal_next[extra].as_mut_slice(),
            Err(_) => panic!("signal channel {channel} is out of bounds (count {count})"),
        }
    }

    /// Current and next buffers for one signal species simultaneously.
    pub fn current_and_next_signal_mut(&mut self, channel: u8) -> (&[Fx], &mut [Fx]) {
        let count = self.signal_channel_count();
        match self.signal_layer_index(channel) {
            Ok(None) => {
                let index = FieldChannel::Signal.index();
                let Self { current, next, .. } = self;
                (&current[index], &mut next[index])
            }
            Ok(Some(extra)) => (
                self.extra_signal_current[extra].as_slice(),
                self.extra_signal_next[extra].as_mut_slice(),
            ),
            Err(_) => panic!("signal channel {channel} is out of bounds (count {count})"),
        }
    }

    /// Reads a signal field cell, returning `None` for out-of-range channels
    /// or cells.
    pub fn try_get_signal(&self, channel: u8, x: u32, y: u32) -> Option<Fx> {
        let index = self.linear_checked(x, y).ok()?;
        match self.signal_layer_index(channel).ok()? {
            None => Some(self.current[FieldChannel::Signal.index()][index]),
            Some(extra) => Some(self.extra_signal_current[extra][index]),
        }
    }

    /// Reads a signal field cell.
    ///
    /// # Panics
    ///
    /// Panics if the channel or cell is out of range.
    pub fn get_signal(&self, channel: u8, x: u32, y: u32) -> Fx {
        let index = self.linear(x, y);
        match self.signal_layer_index(channel) {
            Ok(None) => self.current[FieldChannel::Signal.index()][index],
            Ok(Some(extra)) => self.extra_signal_current[extra][index],
            Err(_) => panic!(
                "signal channel {channel} is out of bounds (count {})",
                self.signal_channel_count()
            ),
        }
    }

    /// Reads a next-buffer signal field cell.
    pub fn get_signal_next(&self, channel: u8, x: u32, y: u32) -> Fx {
        let index = self.linear(x, y);
        match self.signal_layer_index(channel) {
            Ok(None) => self.next[FieldChannel::Signal.index()][index],
            Ok(Some(extra)) => self.extra_signal_next[extra][index],
            Err(_) => panic!(
                "signal channel {channel} is out of bounds (count {})",
                self.signal_channel_count()
            ),
        }
    }

    /// Writes a signal field current-buffer cell if in bounds.
    pub fn try_set_signal(
        &mut self,
        channel: u8,
        x: u32,
        y: u32,
        value: Fx,
    ) -> Result<(), FieldError> {
        let index = self.linear_checked(x, y)?;
        match self.signal_layer_index(channel)? {
            None => {
                self.current[FieldChannel::Signal.index()][index] = value;
            }
            Some(extra) => {
                self.extra_signal_current[extra][index] = value;
            }
        }
        Ok(())
    }

    /// Writes a signal field current-buffer cell.
    ///
    /// # Panics
    ///
    /// Panics if the channel or cell is out of range.
    pub fn set_signal(&mut self, channel: u8, x: u32, y: u32, value: Fx) {
        let index = self.linear(x, y);
        match self.signal_layer_index(channel) {
            Ok(None) => self.current[FieldChannel::Signal.index()][index] = value,
            Ok(Some(extra)) => self.extra_signal_current[extra][index] = value,
            Err(_) => panic!(
                "signal channel {channel} is out of bounds (count {})",
                self.signal_channel_count()
            ),
        }
    }

    /// Writes a signal field next-buffer cell if in bounds.
    pub fn try_set_signal_next(
        &mut self,
        channel: u8,
        x: u32,
        y: u32,
        value: Fx,
    ) -> Result<(), FieldError> {
        let index = self.linear_checked(x, y)?;
        match self.signal_layer_index(channel)? {
            None => {
                self.next[FieldChannel::Signal.index()][index] = value;
            }
            Some(extra) => {
                self.extra_signal_next[extra][index] = value;
            }
        }
        Ok(())
    }

    /// Writes a signal field next-buffer cell.
    pub fn set_signal_next(&mut self, channel: u8, x: u32, y: u32, value: Fx) {
        let index = self.linear(x, y);
        match self.signal_layer_index(channel) {
            Ok(None) => self.next[FieldChannel::Signal.index()][index] = value,
            Ok(Some(extra)) => self.extra_signal_next[extra][index] = value,
            Err(_) => panic!(
                "signal channel {channel} is out of bounds (count {})",
                self.signal_channel_count()
            ),
        }
    }

    /// Exact sum of one signal species' current buffer in raw Q16.16 units.
    pub fn total_signal_raw(&self, channel: u8) -> i64 {
        self.current_signal(channel)
            .iter()
            .map(|value| value.raw() as i64)
            .sum()
    }

    /// Exact sums of extra signal species `1..signal_channel_count()` in raw
    /// units, indexed by `species - 1`; unused slots are zero.
    pub fn extra_signal_totals_raw(&self) -> [i64; MAX_SIGNAL_CHANNELS - 1] {
        array::from_fn(|index| {
            self.extra_signal_current
                .get(index)
                .map(|values| values.iter().map(|value| value.raw() as i64).sum())
                .unwrap_or(0)
        })
    }

    /// Fills both buffers of one signal species with `value`.
    pub fn fill_signal(&mut self, channel: u8, value: Fx) {
        let count = self.signal_channel_count();
        match self.signal_layer_index(channel) {
            Ok(None) => self.fill(FieldChannel::Signal, value),
            Ok(Some(extra)) => {
                self.extra_signal_current[extra].fill(value);
                self.extra_signal_next[extra].fill(value);
            }
            Err(_) => panic!("signal channel {channel} is out of bounds (count {count})"),
        }
    }

    /// Swaps current and next buffers for one signal species.
    pub fn swap_signal_channel(&mut self, channel: u8) {
        let count = self.signal_channel_count();
        match self.signal_layer_index(channel) {
            Ok(None) => self.swap_channel(FieldChannel::Signal),
            Ok(Some(extra)) => {
                std::mem::swap(
                    &mut self.extra_signal_current[extra],
                    &mut self.extra_signal_next[extra],
                );
            }
            Err(_) => panic!("signal channel {channel} is out of bounds (count {count})"),
        }
    }

    /// Copies current to next buffers for one signal species.
    pub fn copy_current_to_next_signal(&mut self, channel: u8) {
        let count = self.signal_channel_count();
        match self.signal_layer_index(channel) {
            Ok(None) => self.copy_current_to_next_channel(FieldChannel::Signal),
            Ok(Some(extra)) => {
                self.extra_signal_next[extra].copy_from_slice(&self.extra_signal_current[extra]);
            }
            Err(_) => panic!("signal channel {channel} is out of bounds (count {count})"),
        }
    }

    /// Current-buffer slice for a channel in row-major order.
    pub fn current(&self, channel: FieldChannel) -> &[Fx] {
        &self.current[channel.index()]
    }

    /// Mutable current-buffer slice for a channel.
    pub fn current_mut(&mut self, channel: FieldChannel) -> &mut [Fx] {
        &mut self.current[channel.index()]
    }

    /// Next-buffer slice for a channel in row-major order.
    pub fn next(&self, channel: FieldChannel) -> &[Fx] {
        &self.next[channel.index()]
    }

    /// Mutable next-buffer slice for a channel.
    pub fn next_mut(&mut self, channel: FieldChannel) -> &mut [Fx] {
        &mut self.next[channel.index()]
    }

    /// Returns the current and next slices for a channel simultaneously.
    pub fn current_and_next_mut(&mut self, channel: FieldChannel) -> (&[Fx], &mut [Fx]) {
        let index = channel.index();
        let Self { current, next, .. } = self;
        (&current[index], &mut next[index])
    }

    /// Fills both current and next buffers of a channel with `value`.
    pub fn fill(&mut self, channel: FieldChannel, value: Fx) {
        let index = channel.index();
        self.current[index].fill(value);
        self.next[index].fill(value);
    }

    /// Fills both buffers of every channel (including extra signal species)
    /// with `value`.
    pub fn fill_all(&mut self, value: Fx) {
        for channel in FieldChannel::ALL {
            self.fill(channel, value);
        }
        for extra in 0..self.extra_signal_current.len() {
            self.extra_signal_current[extra].fill(value);
            self.extra_signal_next[extra].fill(value);
        }
    }

    /// Clears both buffers of every channel to zero.
    pub fn clear(&mut self) {
        self.fill_all(Fx::ZERO);
    }

    /// Copies the current buffer into the next buffer for one channel.
    pub fn copy_current_to_next_channel(&mut self, channel: FieldChannel) {
        let index = channel.index();
        self.next[index].copy_from_slice(&self.current[index]);
    }

    /// Copies the current buffer into the next buffer for all channels
    /// (including extra signal species).
    pub fn copy_current_to_next(&mut self) {
        for channel in FieldChannel::ALL {
            self.copy_current_to_next_channel(channel);
        }
        for extra in 0..self.extra_signal_current.len() {
            self.extra_signal_next[extra].copy_from_slice(&self.extra_signal_current[extra]);
        }
    }

    /// Swaps current and next buffers for one channel.
    pub fn swap_channel(&mut self, channel: FieldChannel) {
        let index = channel.index();
        std::mem::swap(&mut self.current[index], &mut self.next[index]);
    }

    /// Swaps current and next buffers for all channels (including extra
    /// signal species).
    pub fn swap_buffers(&mut self) {
        for channel in FieldChannel::ALL {
            self.swap_channel(channel);
        }
        for extra in 0..self.extra_signal_current.len() {
            std::mem::swap(
                &mut self.extra_signal_current[extra],
                &mut self.extra_signal_next[extra],
            );
        }
    }

    /// Exact sum of the current buffer for one channel in raw Q16.16 units.
    pub fn total_raw(&self, channel: FieldChannel) -> i64 {
        self.current[channel.index()]
            .iter()
            .map(|value| value.raw() as i64)
            .sum()
    }

    /// Exact sums of all channels' current buffers in raw Q16.16 units.
    pub fn totals_raw(&self) -> [i64; FieldChannel::COUNT] {
        array::from_fn(|index| {
            self.current[index]
                .iter()
                .map(|value| value.raw() as i64)
                .sum()
        })
    }

    /// Exact sums of the requested `channels` in raw Q16.16 units, indexed by
    /// [`FieldChannel::index`].
    ///
    /// Channels not present in `channels` have a total of zero. Duplicate
    /// entries are counted once, and summing runs in stable channel-index
    /// order so the result is independent of the order of `channels`.
    pub fn totals_raw_for(&self, channels: &[FieldChannel]) -> [i64; FieldChannel::COUNT] {
        let mut include = [false; FieldChannel::COUNT];
        for &channel in channels {
            include[channel.index()] = true;
        }
        let mut totals = [0i64; FieldChannel::COUNT];
        for channel in FieldChannel::ALL {
            let index = channel.index();
            if include[index] {
                totals[index] = self.total_raw(channel);
            }
        }
        totals
    }

    /// Exact sum of the current buffers of all matter channels
    /// ([`FieldChannel::MATTER_CHANNELS`]) in raw Q16.16 units.
    ///
    /// Non-matter channels (`Light`, `Temperature`, `Signal`) are excluded per
    /// ADR-0009.
    pub fn total_raw_matter(&self) -> i64 {
        FieldChannel::MATTER_CHANNELS
            .iter()
            .map(|&channel| self.total_raw(channel))
            .sum()
    }

    /// Resizes the grid, preserving overlapping current values by cell
    /// coordinates. New cells are zero and the next buffer is reset to a copy
    /// of the new current buffer.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), FieldError> {
        let count = validate_dims(width, height)?;
        let old_width = self.width as usize;
        let old_height = self.height as usize;
        let new_width = width as usize;
        let new_height = height as usize;
        let copy_width = old_width.min(new_width);
        let copy_height = old_height.min(new_height);
        for index in 0..FieldChannel::COUNT {
            let mut new_current = vec![Fx::ZERO; count];
            if copy_width > 0 && copy_height > 0 {
                for y in 0..copy_height {
                    let old_start = y * old_width;
                    let new_start = y * new_width;
                    new_current[new_start..new_start + copy_width]
                        .copy_from_slice(&self.current[index][old_start..old_start + copy_width]);
                }
            }
            let new_next = new_current.clone();
            self.current[index] = new_current;
            self.next[index] = new_next;
        }
        for extra in 0..self.extra_signal_current.len() {
            let mut new_current = vec![Fx::ZERO; count];
            if copy_width > 0 && copy_height > 0 {
                for y in 0..copy_height {
                    let old_start = y * old_width;
                    let new_start = y * new_width;
                    new_current[new_start..new_start + copy_width].copy_from_slice(
                        &self.extra_signal_current[extra][old_start..old_start + copy_width],
                    );
                }
            }
            let new_next = new_current.clone();
            self.extra_signal_current[extra] = new_current;
            self.extra_signal_next[extra] = new_next;
        }
        self.width = width;
        self.height = height;
        Ok(())
    }
}

/// Dense vector field used as the world flow/current map for advection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowField {
    width: u32,
    height: u32,
    data: Vec<Vec2>,
}

impl FlowField {
    /// Allocates a zero flow field for a `width x height` grid.
    pub fn new(width: u32, height: u32) -> Result<Self, FieldError> {
        let count = validate_dims(width, height)?;
        Ok(Self {
            width,
            height,
            data: vec![Vec2::ZERO; count],
        })
    }

    /// Grid width in cells.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Grid height in cells.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Total number of cells.
    pub fn cell_count(&self) -> usize {
        self.width as usize * self.height as usize
    }

    fn linear(&self, x: u32, y: u32) -> usize {
        assert!(
            x < self.width && y < self.height,
            "flow cell ({x}, {y}) is out of bounds ({} x {})",
            self.width,
            self.height
        );
        y as usize * self.width as usize + x as usize
    }

    /// Returns the flow vector at a cell, or `None` if out of bounds.
    pub fn try_get(&self, x: u32, y: u32) -> Option<Vec2> {
        if x < self.width && y < self.height {
            Some(self.data[y as usize * self.width as usize + x as usize])
        } else {
            None
        }
    }

    /// Returns the flow vector at a cell.
    ///
    /// # Panics
    ///
    /// Panics if `(x, y)` is outside the grid.
    pub fn get(&self, x: u32, y: u32) -> Vec2 {
        let index = self.linear(x, y);
        self.data[index]
    }

    /// Sets the flow vector at a cell if in bounds.
    pub fn try_set(&mut self, x: u32, y: u32, value: Vec2) -> Result<(), FieldError> {
        if x < self.width && y < self.height {
            let index = y as usize * self.width as usize + x as usize;
            self.data[index] = value;
            Ok(())
        } else {
            Err(FieldError::OutOfBounds { x, y })
        }
    }

    /// Sets the flow vector at a cell.
    ///
    /// # Panics
    ///
    /// Panics if `(x, y)` is outside the grid.
    pub fn set(&mut self, x: u32, y: u32, value: Vec2) {
        let index = self.linear(x, y);
        self.data[index] = value;
    }

    /// Fills every cell with the same flow vector.
    pub fn fill(&mut self, value: Vec2) {
        self.data.fill(value);
    }

    /// Row-major slice of all flow vectors.
    pub fn data(&self) -> &[Vec2] {
        &self.data
    }

    /// Mutable row-major slice of all flow vectors.
    pub fn data_mut(&mut self) -> &mut [Vec2] {
        &mut self.data
    }

    /// Maximum absolute flow component across all cells
    /// (`max(|flow.x|, |flow.y|)`) in fixed-point flow units.
    ///
    /// Uses saturating absolute values (`Fx::MIN` maps to `Fx::MAX`). A
    /// validated flow field has at least one cell, so the zero fallback is
    /// only defensive.
    pub fn max_abs_component(&self) -> Fx {
        self.data
            .iter()
            .map(|flow| flow.x.abs().max(flow.y.abs()))
            .max()
            .unwrap_or(Fx::ZERO)
    }

    /// Resizes the flow field, preserving overlapping values and zero-filling
    /// new cells.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), FieldError> {
        let count = validate_dims(width, height)?;
        let old_width = self.width as usize;
        let old_height = self.height as usize;
        let new_width = width as usize;
        let new_height = height as usize;
        let copy_width = old_width.min(new_width);
        let copy_height = old_height.min(new_height);
        let mut new_data = vec![Vec2::ZERO; count];
        if copy_width > 0 && copy_height > 0 {
            for y in 0..copy_height {
                let old_start = y * old_width;
                let new_start = y * new_width;
                new_data[new_start..new_start + copy_width]
                    .copy_from_slice(&self.data[old_start..old_start + copy_width]);
            }
        }
        self.width = width;
        self.height = height;
        self.data = new_data;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [FieldChannel; FieldChannel::COUNT] = FieldChannel::ALL;

    #[test]
    fn channel_indices_names_and_roundtrip() {
        assert_eq!(ALL.len(), FieldChannel::COUNT);
        for (i, channel) in ALL.into_iter().enumerate() {
            assert_eq!(channel.index(), i);
            assert_eq!(FieldChannel::from_index(i), Some(channel));
            assert_eq!(FieldChannel::from_index(u8::MAX as usize), None);
            assert!(!channel.name().is_empty());
        }
        assert_eq!(FieldChannel::Light.name(), "light");
        assert_eq!(FieldChannel::CarbonDioxide.to_string(), "carbon_dioxide");
        let mut sorted = ALL;
        sorted.sort();
        assert_eq!(sorted, ALL);
    }

    #[test]
    fn channel_matter_classification_is_exhaustive_partition() {
        // Explicit expectations per channel variant.
        let expected = [
            (FieldChannel::Light, false),
            (FieldChannel::Nutrients, true),
            (FieldChannel::Temperature, false),
            (FieldChannel::Toxins, true),
            (FieldChannel::Oxygen, true),
            (FieldChannel::CarbonDioxide, true),
            (FieldChannel::Signal, false),
        ];
        assert_eq!(expected.len(), FieldChannel::COUNT);
        for (channel, is_matter) in expected {
            assert_eq!(channel.is_matter(), is_matter, "channel {channel}");
            assert_eq!(channel.is_non_matter(), !is_matter, "channel {channel}");
            assert_eq!(
                FieldChannel::MATTER_CHANNELS.contains(&channel),
                is_matter,
                "MATTER_CHANNELS membership for {channel}"
            );
            assert_eq!(
                FieldChannel::NON_MATTER_CHANNELS.contains(&channel),
                !is_matter,
                "NON_MATTER_CHANNELS membership for {channel}"
            );
        }

        let mut matter = Vec::new();
        let mut non_matter = Vec::new();
        for channel in FieldChannel::ALL {
            if channel.is_matter() {
                matter.push(channel);
            } else {
                non_matter.push(channel);
            }
        }
        assert_eq!(matter, FieldChannel::MATTER_CHANNELS);
        assert_eq!(non_matter, FieldChannel::NON_MATTER_CHANNELS);
        assert_eq!(MATTER_CHANNELS, FieldChannel::MATTER_CHANNELS);
        assert_eq!(NON_MATTER_CHANNELS, FieldChannel::NON_MATTER_CHANNELS);
        assert_eq!(MATTER_CHANNELS.len(), MATTER_CHANNEL_COUNT);
        assert_eq!(NON_MATTER_CHANNELS.len(), NON_MATTER_CHANNEL_COUNT);
        assert_eq!(
            MATTER_CHANNEL_COUNT + NON_MATTER_CHANNEL_COUNT,
            FieldChannel::COUNT
        );
        assert!(FieldChannel::Nutrients.is_matter());
        assert!(FieldChannel::Toxins.is_matter());
        assert!(FieldChannel::Oxygen.is_matter());
        assert!(FieldChannel::CarbonDioxide.is_matter());
        assert!(!FieldChannel::Light.is_matter());
        assert!(!FieldChannel::Temperature.is_matter());
        assert!(!FieldChannel::Signal.is_matter());

        // Both partitions are sorted by stable channel index.
        for channels in [MATTER_CHANNELS.as_slice(), NON_MATTER_CHANNELS.as_slice()] {
            assert!(
                channels
                    .windows(2)
                    .all(|pair| pair[0].index() < pair[1].index())
            );
        }
    }

    #[test]
    fn invalid_dimensions_are_rejected() {
        assert_eq!(FieldStorage::new(0, 4), Err(FieldError::ZeroDimensions));
        assert_eq!(FieldStorage::new(4, 0), Err(FieldError::ZeroDimensions));
        assert_eq!(FlowField::new(0, 4), Err(FieldError::ZeroDimensions));
    }

    #[test]
    fn get_set_and_bounds_checks() {
        let mut storage = FieldStorage::new(3, 2).unwrap();
        assert_eq!(storage.cell_count(), 6);
        assert_eq!(storage.get(FieldChannel::Light, 2, 1), Fx::ZERO);
        storage.set(FieldChannel::Light, 2, 1, Fx::from_int(7));
        assert_eq!(storage.get(FieldChannel::Light, 2, 1), Fx::from_int(7));
        assert_eq!(
            storage.try_get(FieldChannel::Light, 2, 1),
            Some(Fx::from_int(7))
        );
        assert_eq!(storage.try_get(FieldChannel::Light, 3, 1), None);
        assert_eq!(storage.try_get(FieldChannel::Light, 2, 2), None);
        assert_eq!(
            storage.try_set(FieldChannel::Light, 3, 0, Fx::ONE),
            Err(FieldError::OutOfBounds { x: 3, y: 0 })
        );
        // Channels are independent.
        assert_eq!(storage.get(FieldChannel::Nutrients, 2, 1), Fx::ZERO);
    }

    #[test]
    fn double_buffer_operations() {
        let mut storage = FieldStorage::new(2, 2).unwrap();
        storage.set(FieldChannel::Oxygen, 0, 0, Fx::ONE);
        assert_eq!(storage.get_next(FieldChannel::Oxygen, 0, 0), Fx::ZERO);
        storage.copy_current_to_next_channel(FieldChannel::Oxygen);
        assert_eq!(storage.get_next(FieldChannel::Oxygen, 0, 0), Fx::ONE);
        storage.set_next(FieldChannel::Oxygen, 1, 0, Fx::from_int(2));
        assert_eq!(storage.get(FieldChannel::Oxygen, 1, 0), Fx::ZERO);
        storage.swap_channel(FieldChannel::Oxygen);
        assert_eq!(storage.get(FieldChannel::Oxygen, 1, 0), Fx::from_int(2));
        assert_eq!(storage.get_next(FieldChannel::Oxygen, 1, 0), Fx::ZERO);
        storage.swap_buffers();
        assert_eq!(storage.get(FieldChannel::Oxygen, 1, 0), Fx::ZERO);
        assert_eq!(
            storage.get_next(FieldChannel::Oxygen, 1, 0),
            Fx::from_int(2)
        );
    }

    #[test]
    fn fill_totals_and_mutable_slices() {
        let mut storage = FieldStorage::new(2, 2).unwrap();
        storage.fill(FieldChannel::Signal, Fx::from_int(3));
        assert_eq!(storage.total_raw(FieldChannel::Signal), 4 * 3 * 65536);
        assert_eq!(storage.totals_raw()[FieldChannel::Signal.index()], 786432);
        assert_eq!(
            storage.get_next(FieldChannel::Signal, 1, 1),
            Fx::from_int(3)
        );
        storage.set(FieldChannel::Signal, 0, 0, Fx::from_raw(-65536));
        assert_eq!(storage.total_raw(FieldChannel::Signal), 3 * 196608 - 65536);

        let (current, next) = storage.current_and_next_mut(FieldChannel::Light);
        assert_eq!(current.len(), 4);
        assert_eq!(next.len(), 4);
        storage.clear();
        assert_eq!(storage.total_raw(FieldChannel::Signal), 0);
    }

    #[test]
    fn matter_totals_exclude_non_matter_channels() {
        let mut storage = FieldStorage::new(2, 2).unwrap();
        storage.set(FieldChannel::Light, 0, 0, Fx::from_int(5));
        storage.set(FieldChannel::Nutrients, 0, 0, Fx::from_int(2));
        storage.set(FieldChannel::Nutrients, 1, 0, Fx::from_raw(-Fx::ONE_RAW));
        storage.set(FieldChannel::Temperature, 0, 0, Fx::from_int(7));
        storage.set(FieldChannel::Toxins, 0, 0, Fx::from_int(3));
        storage.set(FieldChannel::Oxygen, 0, 0, Fx::from_int(4));
        storage.set(FieldChannel::CarbonDioxide, 0, 0, Fx::from_int(6));
        storage.set(FieldChannel::Signal, 0, 0, Fx::from_int(9));

        let nutrients_raw = Fx::from_int(2).raw() as i64 + Fx::from_raw(-Fx::ONE_RAW).raw() as i64;
        assert_eq!(storage.total_raw(FieldChannel::Nutrients), nutrients_raw);
        assert_eq!(
            storage.total_raw_matter(),
            nutrients_raw
                + Fx::from_int(3).raw() as i64
                + Fx::from_int(4).raw() as i64
                + Fx::from_int(6).raw() as i64
        );

        // Subset totals are indexed by channel index and zero elsewhere.
        let subset = storage.totals_raw_for(&[
            FieldChannel::Signal,
            FieldChannel::Nutrients,
            FieldChannel::Nutrients,
        ]);
        assert_eq!(subset[FieldChannel::Nutrients.index()], nutrients_raw);
        assert_eq!(
            subset[FieldChannel::Signal.index()],
            Fx::from_int(9).raw() as i64
        );
        for channel in FieldChannel::ALL {
            if channel != FieldChannel::Nutrients && channel != FieldChannel::Signal {
                assert_eq!(subset[channel.index()], 0);
            }
        }
        // Order and duplicates in the filter do not affect the result.
        let reversed = storage.totals_raw_for(&[FieldChannel::Nutrients, FieldChannel::Signal]);
        assert_eq!(subset, reversed);

        let matter = storage.totals_raw_for(&FieldChannel::MATTER_CHANNELS);
        assert_eq!(matter.iter().sum::<i64>(), storage.total_raw_matter());
        for channel in FieldChannel::NON_MATTER_CHANNELS {
            assert_eq!(matter[channel.index()], 0);
        }
    }

    #[test]
    fn resize_preserves_overlap_and_resets_next() {
        let mut storage = FieldStorage::new(2, 2).unwrap();
        storage.set(FieldChannel::Temperature, 0, 0, Fx::from_int(1));
        storage.set(FieldChannel::Temperature, 1, 0, Fx::from_int(2));
        storage.set(FieldChannel::Temperature, 0, 1, Fx::from_int(3));
        storage.set(FieldChannel::Temperature, 1, 1, Fx::from_int(4));
        storage.set_next(FieldChannel::Temperature, 0, 0, Fx::from_int(9));

        storage.resize(3, 1).unwrap();
        assert_eq!(storage.width(), 3);
        assert_eq!(storage.height(), 1);
        assert_eq!(
            storage.get(FieldChannel::Temperature, 0, 0),
            Fx::from_int(1)
        );
        assert_eq!(
            storage.get(FieldChannel::Temperature, 1, 0),
            Fx::from_int(2)
        );
        assert_eq!(storage.get(FieldChannel::Temperature, 2, 0), Fx::ZERO);
        assert_eq!(
            storage.get_next(FieldChannel::Temperature, 0, 0),
            Fx::from_int(1)
        );
        assert_eq!(storage.get_next(FieldChannel::Temperature, 2, 0), Fx::ZERO);
        assert_eq!(storage.resize(0, 1), Err(FieldError::ZeroDimensions));
    }

    #[test]
    fn signal_layers_are_independent_and_default_allocates_single_legacy_layer() {
        let legacy = FieldStorage::new(2, 2).unwrap();
        assert_eq!(legacy.signal_channel_count(), 1);
        assert_eq!(
            FieldStorage::new_with_signal_channels(2, 2, 0).unwrap_err(),
            FieldError::InvalidSignalChannelCount(0)
        );
        assert_eq!(
            FieldStorage::new_with_signal_channels(2, 2, 17).unwrap_err(),
            FieldError::InvalidSignalChannelCount(17)
        );

        let mut storage = FieldStorage::new_with_signal_channels(3, 2, 3).unwrap();
        assert_eq!(storage.signal_channel_count(), 3);
        storage.set_signal(0, 0, 0, Fx::ONE);
        storage.set_signal(1, 0, 0, Fx::from_int(2));
        storage.set_signal(2, 1, 1, Fx::from_int(3));
        assert_eq!(storage.get(FieldChannel::Signal, 0, 0), Fx::ONE);
        assert_eq!(storage.get_signal(0, 0, 0), Fx::ONE);
        assert_eq!(storage.get_signal(1, 0, 0), Fx::from_int(2));
        assert_eq!(storage.get_signal(2, 1, 1), Fx::from_int(3));
        // Independent channels.
        assert_eq!(storage.get_signal(1, 0, 1), Fx::ZERO);
        assert_eq!(storage.get_signal(2, 0, 0), Fx::ZERO);
        assert_eq!(storage.total_signal_raw(1), 2 * 65_536);
        assert_eq!(
            storage.extra_signal_totals_raw()[0],
            storage.total_signal_raw(1)
        );
        assert_eq!(
            storage.extra_signal_totals_raw()[1],
            storage.total_signal_raw(2)
        );

        // Double-buffer operations cover extra signal layers.
        storage.copy_current_to_next();
        assert_eq!(storage.get_signal_next(1, 0, 0), Fx::from_int(2));
        storage.set_signal_next(1, 1, 0, Fx::from_int(5));
        storage.swap_signal_channel(1);
        assert_eq!(storage.get_signal(1, 1, 0), Fx::from_int(5));
        assert_eq!(storage.get_signal(2, 1, 1), Fx::from_int(3));
        storage.set_signal_next(2, 1, 1, Fx::from_int(4));
        storage.swap_buffers();
        assert_eq!(storage.get_signal(2, 1, 1), Fx::from_int(4));
        assert_eq!(storage.get_signal_next(2, 1, 1), Fx::from_int(3));

        // fill_all and resize include extra signal layers.
        storage.fill_all(Fx::ZERO);
        assert_eq!(storage.get_signal(1, 0, 0), Fx::ZERO);
        storage.set_signal(2, 1, 1, Fx::from_int(7));
        storage.resize(2, 2).unwrap();
        assert_eq!(storage.get_signal(2, 1, 1), Fx::from_int(7));
        assert_eq!(storage.get_signal(2, 0, 0), Fx::ZERO);
        assert_eq!(storage.signal_channel_count(), 3);
    }

    #[test]
    fn flow_field_max_abs_component_covers_both_axes() {
        let mut flow = FlowField::new(2, 2).unwrap();
        assert_eq!(flow.max_abs_component(), Fx::ZERO);
        flow.set(0, 0, Vec2::new(Fx::from_ratio(-3, 2), Fx::HALF));
        flow.set(1, 0, Vec2::new(Fx::from_ratio(1, 4), Fx::from_ratio(7, 4)));
        flow.set(0, 1, Vec2::new(Fx::ONE, Fx::NEG_ONE));
        assert_eq!(flow.max_abs_component(), Fx::from_ratio(7, 4));
        flow.set(1, 1, Vec2::new(Fx::ZERO, Fx::from_int(-5)));
        assert_eq!(flow.max_abs_component(), Fx::from_int(5));
        // Saturation avoids overflow on the most negative fixed-point value.
        flow.set(0, 0, Vec2::new(Fx::MIN, Fx::ZERO));
        assert_eq!(flow.max_abs_component(), Fx::MAX);
    }

    #[test]
    fn flow_field_set_get_fill_and_resize() {
        let mut flow = FlowField::new(2, 2).unwrap();
        assert_eq!(flow.get(0, 0), Vec2::ZERO);
        let wind = Vec2::new(Fx::ONE, Fx::HALF);
        flow.set(1, 1, wind);
        assert_eq!(flow.try_get(1, 1), Some(wind));
        assert_eq!(flow.try_get(2, 0), None);
        assert_eq!(
            flow.try_set(2, 0, wind),
            Err(FieldError::OutOfBounds { x: 2, y: 0 })
        );
        flow.fill(Vec2::from_ints(1, 0));
        assert_eq!(flow.get(0, 0), Vec2::from_ints(1, 0));
        flow.set(0, 0, Vec2::from_ints(5, 6));
        flow.resize(1, 2).unwrap();
        assert_eq!(flow.width(), 1);
        assert_eq!(flow.height(), 2);
        assert_eq!(flow.get(0, 0), Vec2::from_ints(5, 6));
        assert_eq!(flow.get(0, 1), Vec2::from_ints(1, 0));
    }
}
