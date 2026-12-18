//! Official assembly, disassembly and domain-separated genome digest helpers.

use vitagene_genome::{
    AsmError, Genome, GenomeError, ISA_VERSION, assemble as genome_assemble,
    assemble_to_bytes as genome_assemble_to_bytes, disassemble as genome_disassemble,
};

use crate::error::LabError;

/// Domain separation prefix for the v1 genome digest.
///
/// Matches `docs/13-debugger-contract.md` and `vitagene-protocol`:
/// `digest = BLAKE3("VGEG1" || isa_version_le_u32 || canonical_bytes)`.
pub const GENOME_DIGEST_DOMAIN: &[u8] = b"VGEG1";

/// Compute the domain-separated genome digest for an explicit ISA version.
pub fn genome_digest(isa_version: u32, genome_bytes: &[u8]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(GENOME_DIGEST_DOMAIN);
    hasher.update(&isa_version.to_le_bytes());
    hasher.update(genome_bytes);
    *hasher.finalize().as_bytes()
}

/// Compute the v1 genome digest using [`vitagene_genome::ISA_VERSION`].
pub fn genome_digest_v1(genome_bytes: &[u8]) -> [u8; 32] {
    genome_digest(u32::from(ISA_VERSION), genome_bytes)
}

/// Result of an official assembly call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssembledGenome {
    /// Parsed and structurally validated genome.
    pub genome: Genome,
    /// Canonical VGEN v1 bytes.
    pub bytes: Vec<u8>,
    /// v1 genome digest of `bytes`.
    pub digest: [u8; 32],
    /// ISA version declared by the canonical format.
    pub isa_version: u32,
}

impl AssembledGenome {
    /// Canonical disassembly of the assembled genome.
    pub fn disassembly(&self) -> String {
        disassemble(&self.genome)
    }

    /// Number of genes.
    pub fn gene_count(&self) -> usize {
        self.genome.genes.len()
    }

    /// Total number of instructions across all genes.
    pub fn instruction_count(&self) -> usize {
        self.genome.instruction_count()
    }
}

/// Assemble source text into a canonical genome, bytes and digest.
pub fn assemble(source: &str) -> Result<AssembledGenome, LabError> {
    let genome = genome_assemble(source).map_err(LabError::Assembly)?;
    let bytes = genome.encode().map_err(LabError::Genome)?;
    let digest = genome_digest_v1(&bytes);
    Ok(AssembledGenome {
        genome,
        bytes,
        digest,
        isa_version: u32::from(ISA_VERSION),
    })
}

/// Assemble source text directly into canonical VGEN v1 bytes.
pub fn assemble_to_bytes(source: &str) -> Result<Vec<u8>, LabError> {
    genome_assemble_to_bytes(source).map_err(LabError::Assembly)
}

/// Encode a genome into canonical VGEN v1 bytes.
pub fn canonical_bytes(genome: &Genome) -> Result<Vec<u8>, LabError> {
    genome.encode().map_err(LabError::Genome)
}

/// Decode canonical VGEN v1 bytes into a validated genome.
pub fn decode_genome(bytes: &[u8]) -> Result<Genome, LabError> {
    Genome::decode(bytes).map_err(LabError::Genome)
}

/// Canonical disassembly of a genome.
pub fn disassemble(genome: &Genome) -> String {
    genome_disassemble(genome)
}

/// Decode canonical bytes and disassemble them.
pub fn disassemble_bytes(bytes: &[u8]) -> Result<String, LabError> {
    let genome = Genome::decode(bytes).map_err(LabError::Genome)?;
    Ok(genome_disassemble(&genome))
}

/// Raw typed error conversion helper for callers that only need the underlying
/// genome error.
pub fn map_asm_error(error: AsmError) -> LabError {
    LabError::Assembly(error)
}

/// Raw typed error conversion helper for callers that only need the underlying
/// genome error.
pub fn map_genome_error(error: GenomeError) -> LabError {
    LabError::Genome(error)
}
