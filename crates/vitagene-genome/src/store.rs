//! Content-addressed immutable genome store (BLAKE3, 256-bit digests).
//!
//! Genomes are interned by the BLAKE3 digest of their canonical binary
//! encoding. Identical genomes deduplicate to the same [`GenomeId`]; mutation
//! produces a new byte string and therefore a new identity. The store is
//! snapshot-friendly: [`GenomeStore::export_snapshot`] emits stable entries
//! (`GenomeId` + digest + bytes) in ascending id order and
//! [`GenomeStore::from_snapshot`] restores the same `GenomeId` handles.

use std::collections::BTreeMap;

use vitagene_core::GenomeId;

use crate::genome::{Genome, GenomeError};

/// 256-bit BLAKE3 digest of canonical genome bytes.
pub type Digest = [u8; 32];

/// Compute the BLAKE3 digest of canonical genome bytes.
pub fn digest_bytes(bytes: &[u8]) -> Digest {
    *blake3::hash(bytes).as_bytes()
}

#[derive(Debug, Clone)]
struct Entry {
    digest: Digest,
    bytes: Vec<u8>,
    genome: Genome,
}

/// One serialized store entry used by snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenomeStoreEntry {
    /// Stable handle within the store.
    pub id: GenomeId,
    /// BLAKE3 digest of `bytes`.
    pub digest: Digest,
    /// Canonical binary genome.
    pub bytes: Vec<u8>,
}

/// Portable snapshot of a [`GenomeStore`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenomeStoreSnapshot {
    /// Entries sorted by ascending [`GenomeId`].
    pub entries: Vec<GenomeStoreEntry>,
    /// Next id that would be assigned by the exporting store.
    pub next_id: u64,
}

/// Errors from interning or restoring genomes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    /// Genome bytes failed canonical decoding/validation.
    #[error("invalid genome: {0}")]
    Genome(#[from] GenomeError),
    /// Bytes decoded but were not the canonical encoding (defensive check).
    #[error("genome bytes are not in canonical form")]
    NonCanonical,
    /// Snapshot entry digest does not match its bytes.
    #[error("digest mismatch for genome id {id}")]
    DigestMismatch {
        /// Id of the corrupted entry.
        id: u64,
    },
    /// Snapshot contains the same id twice.
    #[error("duplicate genome id {0} in snapshot")]
    DuplicateId(u64),
    /// Snapshot contains the same digest under two ids.
    #[error("duplicate genome digest in snapshot")]
    DuplicateDigest,
    /// Store exhausted the 64-bit genome id space.
    #[error("genome id space exhausted")]
    IdSpaceExhausted,
}

/// Immutable content-addressed storage of canonical genomes.
///
/// `GenomeId(0)` is reserved and never assigned to an interned genome.
#[derive(Debug, Clone)]
pub struct GenomeStore {
    entries: BTreeMap<u64, Entry>,
    by_digest: BTreeMap<Digest, u64>,
    next_id: u64,
}

impl Default for GenomeStore {
    fn default() -> Self {
        Self::new()
    }
}

impl GenomeStore {
    /// Create an empty store. The first interned genome receives `GenomeId(1)`.
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            by_digest: BTreeMap::new(),
            next_id: 1,
        }
    }

    /// Number of interned genomes.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when no genome has been interned.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Intern canonical genome bytes, returning the existing id if an equal
    /// genome was already interned.
    ///
    /// The bytes are decoded and validated first; malformed input returns a
    /// typed error and leaves the store unchanged.
    pub fn intern(&mut self, bytes: &[u8]) -> Result<GenomeId, StoreError> {
        let genome = Genome::decode(bytes)?;
        let canonical = genome.encode()?;
        if canonical.as_slice() != bytes {
            return Err(StoreError::NonCanonical);
        }
        let digest = digest_bytes(bytes);
        if let Some(existing) = self.by_digest.get(&digest) {
            return Ok(GenomeId(*existing));
        }
        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or(StoreError::IdSpaceExhausted)?;
        self.by_digest.insert(digest, id);
        self.entries.insert(
            id,
            Entry {
                digest,
                bytes: bytes.to_vec(),
                genome,
            },
        );
        Ok(GenomeId(id))
    }

    /// Encode and intern a [`Genome`], deduplicating equal genomes.
    pub fn intern_genome(&mut self, genome: &Genome) -> Result<GenomeId, StoreError> {
        let bytes = genome.encode()?;
        let digest = digest_bytes(&bytes);
        if let Some(existing) = self.by_digest.get(&digest) {
            return Ok(GenomeId(*existing));
        }
        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or(StoreError::IdSpaceExhausted)?;
        self.by_digest.insert(digest, id);
        self.entries.insert(
            id,
            Entry {
                digest,
                bytes,
                genome: genome.clone(),
            },
        );
        Ok(GenomeId(id))
    }

    /// Get the decoded genome for an id.
    pub fn get(&self, id: GenomeId) -> Option<&Genome> {
        self.entries.get(&id.0).map(|entry| &entry.genome)
    }

    /// Get the canonical bytes for an id.
    pub fn get_bytes(&self, id: GenomeId) -> Option<&[u8]> {
        self.entries.get(&id.0).map(|entry| entry.bytes.as_slice())
    }

    /// Get the BLAKE3 digest for an id.
    pub fn get_digest(&self, id: GenomeId) -> Option<Digest> {
        self.entries.get(&id.0).map(|entry| entry.digest)
    }

    /// Look up an interned id by its digest.
    pub fn lookup_digest(&self, digest: &Digest) -> Option<GenomeId> {
        self.by_digest.get(digest).copied().map(GenomeId)
    }

    /// True if `id` exists in the store.
    pub fn contains(&self, id: GenomeId) -> bool {
        self.entries.contains_key(&id.0)
    }

    /// Iterate over `(GenomeId, &Genome)` in ascending id order.
    pub fn iter(&self) -> impl Iterator<Item = (GenomeId, &Genome)> {
        self.entries
            .iter()
            .map(|(id, entry)| (GenomeId(*id), &entry.genome))
    }

    /// Iterate over `(GenomeId, &[u8])` in ascending id order.
    pub fn iter_bytes(&self) -> impl Iterator<Item = (GenomeId, &[u8])> {
        self.entries
            .iter()
            .map(|(id, entry)| (GenomeId(*id), entry.bytes.as_slice()))
    }

    /// Export a deterministic snapshot sorted by id.
    pub fn export_snapshot(&self) -> GenomeStoreSnapshot {
        let entries = self
            .entries
            .iter()
            .map(|(id, entry)| GenomeStoreEntry {
                id: GenomeId(*id),
                digest: entry.digest,
                bytes: entry.bytes.clone(),
            })
            .collect();
        GenomeStoreSnapshot {
            entries,
            next_id: self.next_id,
        }
    }

    /// Restore a store from a snapshot, preserving `GenomeId` handles.
    ///
    /// Every entry is validated: ids must be non-zero and unique, digests must
    /// match the BLAKE3 hash of the bytes, bytes must decode canonically, and
    /// digests must be unique.
    pub fn from_snapshot(snapshot: GenomeStoreSnapshot) -> Result<Self, StoreError> {
        let mut store = Self::new();
        let mut max_id = 0u64;
        for entry in snapshot.entries {
            if entry.id.0 == 0 {
                return Err(StoreError::DuplicateId(0));
            }
            if store.entries.contains_key(&entry.id.0) {
                return Err(StoreError::DuplicateId(entry.id.0));
            }
            let actual = digest_bytes(&entry.bytes);
            if actual != entry.digest {
                return Err(StoreError::DigestMismatch { id: entry.id.0 });
            }
            if store.by_digest.contains_key(&actual) {
                return Err(StoreError::DuplicateDigest);
            }
            let genome = Genome::decode(&entry.bytes)?;
            let canonical = genome.encode()?;
            if canonical.as_slice() != entry.bytes.as_slice() {
                return Err(StoreError::NonCanonical);
            }
            max_id = max_id.max(entry.id.0);
            store.by_digest.insert(actual, entry.id.0);
            store.entries.insert(
                entry.id.0,
                Entry {
                    digest: actual,
                    bytes: entry.bytes,
                    genome,
                },
            );
        }
        store.next_id = snapshot.next_id.max(max_id.saturating_add(1)).max(1);
        Ok(store)
    }
}
