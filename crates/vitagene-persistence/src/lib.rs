//! Vitagene persistence: durable content-addressed `.vgo` store (Zstandard),
//! transactional SQLite catalog, checkpoint manifests and synchronous
//! reference commit/load/verify repository.
//!
//! This crate consumes snapshot DTOs from `vitagene-protocol`; it does not
//! know about ECS memory, pointers, GPU buffers or simulation crates.
#![forbid(unsafe_code)]

pub mod cas;
pub mod catalog;
pub mod error;
pub mod repository;
pub mod vgs;

pub use cas::{
    CasLimits, CasStore, DEFAULT_AUTOSAVE_COMPRESSION_LEVEL, DEFAULT_MANUAL_COMPRESSION_LEVEL,
    PutOutcome, StoredHeader, StoredObject, decode_vgo_bytes,
};
pub use catalog::{CATALOG_FILENAME, CATALOG_SCHEMA_VERSION, CheckpointStatus};
pub use error::PersistenceError;
pub use repository::{
    BranchInfo, CheckpointFilter, CheckpointState, CheckpointSummary, CommitRequest, CorruptObject,
    LoadedCheckpoint, VerifyReport, WorldRepository,
};
pub use vgs::{
    ValidatedVgs, VgsCasImportSummary, VgsExportSummary, VgsObject, export_vgs, read_vgs_bytes,
    read_vgs_file,
};
