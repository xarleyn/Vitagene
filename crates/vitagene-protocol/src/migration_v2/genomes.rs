use super::*;

pub(super) fn build_genomes(
    snapshot: &WorldSnapshot,
    cfg_v1: &crate::dto::WorldConfigV1,
    push: &mut impl FnMut(&str, String),
) -> (GenomeStoreV2, BTreeMap<Digest, u64>, BTreeMap<Digest, u32>) {
    let mut genomes_sorted: Vec<&GenomeV1> = snapshot.genomes.iter().collect();
    genomes_sorted.sort_by_key(|a| (a.isa_version, a.genome_hash()));
    let mut genome_entries: Vec<GenomeEntryV2> = Vec::with_capacity(genomes_sorted.len());
    let mut genome_id_by_key: BTreeMap<Digest, u64> = BTreeMap::new();
    let mut seen_genome_keys: BTreeSet<(u32, Digest)> = BTreeSet::new();
    for (idx, genome) in genomes_sorted.iter().enumerate() {
        let key = (genome.isa_version, genome.genome_hash());
        if !seen_genome_keys.insert(key) {
            push(
                "genomes",
                format!(
                    "duplicate v1 genome logical key isa={} hash={}",
                    genome.isa_version,
                    genome.genome_hash()
                ),
            );
            continue;
        }
        if genome.isa_version != cfg_v1.isa_version {
            push(
                "genomes.isa_version",
                format!(
                    "genome ISA version {} differs from world ISA version {}; v2 stores a single ISA version",
                    genome.isa_version, cfg_v1.isa_version
                ),
            );
        }
        let id = (idx as u64) + 1;
        let digest = *blake3::hash(&genome.genome_bytes).as_bytes();
        genome_id_by_key.insert(genome.genome_hash(), id);
        if let Ok(payload) = genome.encode_payload() {
            let object_digest =
                compute_content_digest(ObjectKind::Genome, V1_SCHEMA_VERSION, &payload);
            genome_id_by_key.insert(object_digest, id);
        }
        genome_entries.push(GenomeEntryV2 {
            id,
            digest,
            bytes: genome.genome_bytes.clone(),
        });
    }
    let genome_store = GenomeStoreV2 {
        next_id: (genome_entries.len() as u64) + 1,
        entries: genome_entries,
    };

    // Lineage-derived birth depth hint (derived mapping; missing => 0).
    let mut depth_by_genome_digest: BTreeMap<Digest, u32> = BTreeMap::new();
    for seg in &snapshot.lineage_segments {
        for rec in &seg.records {
            depth_by_genome_digest
                .entry(rec.genome_digest)
                .or_insert(rec.birth_depth);
        }
    }
    (genome_store, genome_id_by_key, depth_by_genome_digest)
}
