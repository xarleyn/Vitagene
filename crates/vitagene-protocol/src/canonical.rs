//! Canonical little-endian binary encoding primitives.
//!
//! Rules (see `docs/protocol/save-format-v1.md`):
//! - fixed-width little-endian scalars, never `usize`;
//! - length-prefixed byte arrays/strings with explicit schema limits;
//! - no implicit padding;
//! - dense arrays preserve their schema order; map-like structures are encoded
//!   in sorted key order by the DTO encoders;
//! - every read is bounds- and limit-checked, allocations are bounded by the
//!   schema limit and by the remaining input length.

use std::cmp::Ordering;

use crate::error::ProtocolError;
use crate::ids::Digest;

/// Canonical binary encoder writing into an in-memory buffer.
#[derive(Debug, Clone, Default)]
pub struct Encoder {
    buf: Vec<u8>,
}

impl Encoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            buf: Vec::with_capacity(capacity),
        }
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.buf
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn write_raw(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    pub fn write_u8(&mut self, value: u8) {
        self.buf.push(value);
    }

    pub fn write_bool(&mut self, value: bool) {
        self.buf.push(u8::from(value));
    }

    /// Option tag: 0 = absent, 1 = present (followed by the value fields).
    pub fn write_option_tag(&mut self, present: bool) {
        self.buf.push(u8::from(present));
    }

    pub fn write_i8(&mut self, value: i8) {
        self.buf.push(value as u8);
    }

    pub fn write_u16(&mut self, value: u16) {
        self.buf.extend_from_slice(&value.to_le_bytes());
    }

    pub fn write_i16(&mut self, value: i16) {
        self.buf.extend_from_slice(&value.to_le_bytes());
    }

    pub fn write_u32(&mut self, value: u32) {
        self.buf.extend_from_slice(&value.to_le_bytes());
    }

    pub fn write_i32(&mut self, value: i32) {
        self.buf.extend_from_slice(&value.to_le_bytes());
    }

    pub fn write_u64(&mut self, value: u64) {
        self.buf.extend_from_slice(&value.to_le_bytes());
    }

    pub fn write_i64(&mut self, value: i64) {
        self.buf.extend_from_slice(&value.to_le_bytes());
    }

    pub fn write_u128(&mut self, value: u128) {
        self.buf.extend_from_slice(&value.to_le_bytes());
    }

    pub fn write_digest(&mut self, digest: &Digest) {
        self.buf.extend_from_slice(digest.as_bytes());
    }

    /// Write finite `f32` as IEEE-754 bits. Non-finite values are rejected;
    /// signed zero is preserved bit-exactly.
    pub fn write_f32_finite(&mut self, value: f32) -> Result<(), ProtocolError> {
        if !value.is_finite() {
            return Err(ProtocolError::NonFiniteFloat);
        }
        self.write_u32(value.to_bits());
        Ok(())
    }

    /// Write finite `f64` as IEEE-754 bits. Non-finite values are rejected;
    /// signed zero is preserved bit-exactly.
    pub fn write_f64_finite(&mut self, value: f64) -> Result<(), ProtocolError> {
        if !value.is_finite() {
            return Err(ProtocolError::NonFiniteFloat);
        }
        self.write_u64(value.to_bits());
        Ok(())
    }

    fn checked_len(len: usize, max_len: usize, field: &'static str) -> Result<u32, ProtocolError> {
        if len > max_len {
            return Err(ProtocolError::LengthLimitExceeded {
                field,
                actual: len as u64,
                limit: max_len as u64,
            });
        }
        u32::try_from(len).map_err(|_| ProtocolError::LengthOverflow { field })
    }

    /// Write a `u32` length prefix followed by raw bytes, enforcing `max_len`.
    pub fn write_len_bytes_u32(
        &mut self,
        bytes: &[u8],
        max_len: usize,
        field: &'static str,
    ) -> Result<(), ProtocolError> {
        let len = Self::checked_len(bytes.len(), max_len, field)?;
        self.write_u32(len);
        self.write_raw(bytes);
        Ok(())
    }

    /// Write a `u32` byte length followed by UTF-8 string bytes.
    pub fn write_str_u32(
        &mut self,
        value: &str,
        max_len: usize,
        field: &'static str,
    ) -> Result<(), ProtocolError> {
        self.write_len_bytes_u32(value.as_bytes(), max_len, field)
    }

    /// Write a `u32` count after checking `count <= max_count`.
    pub fn write_count_u32(
        &mut self,
        count: usize,
        max_count: usize,
        field: &'static str,
    ) -> Result<(), ProtocolError> {
        let count_u32 = Self::checked_len(count, max_count, field)?;
        self.write_u32(count_u32);
        Ok(())
    }
}

/// Canonical binary decoder over an immutable byte slice.
#[derive(Debug, Clone)]
pub struct Decoder<'a> {
    input: &'a [u8],
    pos: usize,
}

impl<'a> Decoder<'a> {
    pub fn new(input: &'a [u8]) -> Self {
        Self { input, pos: 0 }
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    pub fn remaining(&self) -> usize {
        self.input.len().saturating_sub(self.pos)
    }

    pub fn is_empty(&self) -> bool {
        self.remaining() == 0
    }

    pub fn ensure_remaining(&self, needed: usize) -> Result<(), ProtocolError> {
        let available = self.remaining();
        if needed > available {
            return Err(ProtocolError::UnexpectedEof { needed, available });
        }
        Ok(())
    }

    pub fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], ProtocolError> {
        self.ensure_remaining(len)?;
        let start = self.pos;
        let end = start
            .checked_add(len)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        let slice = self
            .input
            .get(start..end)
            .ok_or(ProtocolError::ArithmeticOverflow)?;
        self.pos = end;
        Ok(slice)
    }

    pub fn read_u8(&mut self) -> Result<u8, ProtocolError> {
        Ok(self.read_bytes(1)?[0])
    }

    pub fn read_bool(&mut self) -> Result<bool, ProtocolError> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(ProtocolError::InvalidBool(other)),
        }
    }

    pub fn read_option_tag(&mut self) -> Result<bool, ProtocolError> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(ProtocolError::InvalidOptionTag(other)),
        }
    }

    pub fn read_i8(&mut self) -> Result<i8, ProtocolError> {
        Ok(self.read_u8()? as i8)
    }

    pub fn read_u16(&mut self) -> Result<u16, ProtocolError> {
        let bytes = self.read_bytes(2)?;
        let mut array = [0u8; 2];
        array.copy_from_slice(bytes);
        Ok(u16::from_le_bytes(array))
    }

    pub fn read_i16(&mut self) -> Result<i16, ProtocolError> {
        let bytes = self.read_bytes(2)?;
        let mut array = [0u8; 2];
        array.copy_from_slice(bytes);
        Ok(i16::from_le_bytes(array))
    }

    pub fn read_u32(&mut self) -> Result<u32, ProtocolError> {
        let bytes = self.read_bytes(4)?;
        let mut array = [0u8; 4];
        array.copy_from_slice(bytes);
        Ok(u32::from_le_bytes(array))
    }

    pub fn read_i32(&mut self) -> Result<i32, ProtocolError> {
        let bytes = self.read_bytes(4)?;
        let mut array = [0u8; 4];
        array.copy_from_slice(bytes);
        Ok(i32::from_le_bytes(array))
    }

    pub fn read_u64(&mut self) -> Result<u64, ProtocolError> {
        let bytes = self.read_bytes(8)?;
        let mut array = [0u8; 8];
        array.copy_from_slice(bytes);
        Ok(u64::from_le_bytes(array))
    }

    pub fn read_i64(&mut self) -> Result<i64, ProtocolError> {
        let bytes = self.read_bytes(8)?;
        let mut array = [0u8; 8];
        array.copy_from_slice(bytes);
        Ok(i64::from_le_bytes(array))
    }

    pub fn read_u128(&mut self) -> Result<u128, ProtocolError> {
        let bytes = self.read_bytes(16)?;
        let mut array = [0u8; 16];
        array.copy_from_slice(bytes);
        Ok(u128::from_le_bytes(array))
    }

    pub fn read_digest(&mut self) -> Result<Digest, ProtocolError> {
        let bytes = self.read_bytes(Digest::LEN)?;
        let mut array = [0u8; 32];
        array.copy_from_slice(bytes);
        Ok(Digest::from_bytes(array))
    }

    /// Read a finite `f32` encoded as IEEE-754 bits.
    pub fn read_f32_finite(&mut self) -> Result<f32, ProtocolError> {
        let value = f32::from_bits(self.read_u32()?);
        if !value.is_finite() {
            return Err(ProtocolError::NonFiniteFloat);
        }
        Ok(value)
    }

    /// Read a finite `f64` encoded as IEEE-754 bits.
    pub fn read_f64_finite(&mut self) -> Result<f64, ProtocolError> {
        let value = f64::from_bits(self.read_u64()?);
        if !value.is_finite() {
            return Err(ProtocolError::NonFiniteFloat);
        }
        Ok(value)
    }

    /// Read a `u32` count and check it against `max_count`.
    pub fn read_count_u32(
        &mut self,
        max_count: usize,
        field: &'static str,
    ) -> Result<usize, ProtocolError> {
        let count = self.read_u32()?;
        let count_usize =
            usize::try_from(count).map_err(|_| ProtocolError::LengthOverflow { field })?;
        if count_usize > max_count {
            return Err(ProtocolError::LengthLimitExceeded {
                field,
                actual: count as u64,
                limit: max_count as u64,
            });
        }
        Ok(count_usize)
    }

    /// Read a `u32` length prefix and return the bounded byte slice.
    /// The length is checked against both `max_len` and remaining input
    /// before any copy/allocation happens.
    pub fn read_len_bytes_u32(
        &mut self,
        max_len: usize,
        field: &'static str,
    ) -> Result<&'a [u8], ProtocolError> {
        let len = self.read_u32()?;
        let len_usize =
            usize::try_from(len).map_err(|_| ProtocolError::LengthOverflow { field })?;
        if len_usize > max_len {
            return Err(ProtocolError::LengthLimitExceeded {
                field,
                actual: len as u64,
                limit: max_len as u64,
            });
        }
        self.read_bytes(len_usize)
    }

    /// Read a UTF-8 string with a `u32` byte length and explicit byte limit.
    pub fn read_string_u32(
        &mut self,
        max_len: usize,
        field: &'static str,
    ) -> Result<String, ProtocolError> {
        let bytes = self.read_len_bytes_u32(max_len, field)?;
        let s =
            std::str::from_utf8(bytes).map_err(|e| ProtocolError::InvalidUtf8(e.to_string()))?;
        Ok(s.to_owned())
    }

    /// Fail if any unread bytes remain.
    pub fn finish(self) -> Result<(), ProtocolError> {
        let remaining = self.remaining();
        if remaining != 0 {
            return Err(ProtocolError::TrailingBytes(remaining));
        }
        Ok(())
    }
}

/// Compare two byte strings in canonical lexicographic order.
pub fn canonical_bytes_cmp(a: &[u8], b: &[u8]) -> Ordering {
    a.cmp(b)
}

/// Validate that `items` is strictly increasing according to `key`.
pub fn validate_strictly_sorted_by<T, K, F>(
    items: &[T],
    mut key: F,
    what: &'static str,
) -> Result<(), ProtocolError>
where
    K: Ord,
    F: FnMut(&T) -> K,
{
    for pair in items.windows(2) {
        let first = key(&pair[0]);
        let second = key(&pair[1]);
        match first.cmp(&second) {
            Ordering::Less => {}
            Ordering::Equal => return Err(ProtocolError::DuplicateEntry(what)),
            Ordering::Greater => return Err(ProtocolError::NonCanonicalOrdering(what)),
        }
    }
    Ok(())
}

/// Sort a slice canonically by `key` (stable).
pub fn sort_by_canonical_key<T, K, F>(items: &mut [T], key: F)
where
    K: Ord,
    F: FnMut(&T) -> K,
{
    items.sort_by_key(key);
}

#[cfg(test)]
#[path = "../tests/unit/canonical.rs"]
mod tests;
