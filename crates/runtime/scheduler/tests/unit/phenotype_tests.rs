//! VIT-83 derived visual phenotype cache, palette and frame/table mapping tests.

use super::*;
use vitagene_core::{Fx, Vec2};
use vitagene_genome::{
    PhenotypeMutationKind, PhenotypeV1, SplitMix64, assemble, integrate_donor_gene, q0_16_to_q16,
};
use vitagene_protocol::sim_v2_queries::{
    VISUAL_PHENOTYPE_PALETTE_VERSION, VISUAL_PHENOTYPE_SCHEMA_VERSION, visual_phenotype_color_index,
};

fn hex_bytes(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn asm_with_noncoding(noncoding: &[u8], gene_name: &str, instruction: &str) -> String {
    format!(
        "NONCODING {}\nGENE {gene_name}\n    {instruction}\nEND\n",
        hex_bytes(noncoding)
    )
}

fn custom_phenotype() -> PhenotypeV1 {
    PhenotypeV1 {
        pigment_warm: 42_000,
        pigment_cool: 12_345,
        pigment_dark: 5_000,
        pigment_sat: 50_000,
        wall_thickness: 32_768,
        wall_waviness: 12_000,
        shape_class: 2,
        shape_param: 21_845,
    }
}

fn asm_with_phenotype(phenotype: &PhenotypeV1, gene_name: &str) -> String {
    asm_with_noncoding(&phenotype.encode_cassette(), gene_name, "HALT")
}

fn cache_config() -> SimConfig {
    SimConfig {
        initial_cells: 0,
        max_cells: 64,
        seed: 42,
        ..SimConfig::default()
    }
}

#[test]
fn phenotype_cache_hits_misses_defaults_and_invalidation() {
    let custom = custom_phenotype();
    let mut sim = Simulation::from_asm(cache_config(), &asm_with_phenotype(&custom, "Pigment"))
        .expect("sim builds");
    let founder = sim.genomes().iter().next().expect("founder genome").0;
    assert_eq!(sim.phenotype_cache_stats(), PhenotypeCacheStats::default());

    let first = sim.cached_phenotype(founder).expect("founder phenotype");
    assert_eq!(
        sim.phenotype_cache_stats(),
        PhenotypeCacheStats {
            entries: 1,
            hits: 0,
            misses: 1
        }
    );
    assert!(first.cassette_present);
    assert_eq!(first.phenotype, custom);
    assert_eq!(first.visual, visual_phenotype(&custom));
    assert_eq!(first.visual.schema_version, VISUAL_PHENOTYPE_SCHEMA_VERSION);
    assert_eq!(
        first.visual.palette_version,
        VISUAL_PHENOTYPE_PALETTE_VERSION
    );
    assert_eq!(first.visual.palette_version, 1);
    assert_eq!(first.visual.wall_thickness_q16, q0_16_to_q16(32_768));
    assert_eq!(first.visual.wall_waviness_q16, q0_16_to_q16(12_000));
    assert_eq!(first.visual.shape_class, 2);
    assert_eq!(first.visual.shape_param_q16, q0_16_to_q16(21_845));
    assert_eq!(
        first.visual.phenotype_digest,
        custom.phenotype_digest_with_palette(1)
    );
    assert_eq!(
        first.color_index,
        visual_phenotype_color_index(first.visual.rgb8)
    );
    assert_ne!(first.visual.rgb8, [0x80, 0x80, 0x80]);

    // A repeat lookup and a second cell with the same genome are cache hits.
    assert_eq!(sim.cached_phenotype(founder), Some(first));
    let cell_a = sim
        .spawn_cell_at(founder, Vec2::new(Fx::from_int(3), Fx::from_int(3)))
        .expect("spawn cell a");
    let cell_b = sim
        .spawn_cell_at(founder, Vec2::new(Fx::from_int(7), Fx::from_int(3)))
        .expect("spawn cell b");
    assert_eq!(sim.cached_phenotype(founder), Some(first));
    assert_eq!(
        sim.phenotype_cache_stats(),
        PhenotypeCacheStats {
            entries: 1,
            hits: 2,
            misses: 1
        }
    );

    // Genome without PHN1: honest neutral default fallback.
    let neutral_genome = assemble("GENE Neutral\n    HALT\nEND\n").expect("neutral asm");
    let neutral_id = sim
        .genomes
        .intern_genome(&neutral_genome)
        .expect("intern neutral");
    let neutral = sim.cached_phenotype(neutral_id).expect("neutral phenotype");
    assert!(!neutral.cassette_present);
    assert_eq!(neutral.phenotype, PhenotypeV1::default());
    assert_eq!(neutral.visual, visual_phenotype(&PhenotypeV1::default()));
    assert_eq!(
        neutral.visual.phenotype_digest,
        PhenotypeV1::default().phenotype_digest()
    );
    assert_eq!(neutral.visual.rgb8, [0x80, 0x80, 0x80]);
    assert_eq!(neutral.visual.wall_thickness_q16, 0);
    assert_eq!(neutral.visual.wall_waviness_q16, 0);
    assert_eq!(neutral.visual.shape_class, 0);
    assert_eq!(neutral.visual.shape_param_q16, 0);
    assert_eq!(
        neutral.color_index,
        visual_phenotype_color_index([0x80, 0x80, 0x80])
    );
    let neutral_cell = sim
        .spawn_cell_at(neutral_id, Vec2::new(Fx::from_int(11), Fx::from_int(3)))
        .expect("spawn neutral cell");

    // Genome with a malformed PHN1 header also falls back to the default.
    let mut malformed = [0u8; vitagene_genome::PHN1_CASSETTE_LEN];
    malformed[..4].copy_from_slice(b"PHN1");
    malformed[4] = 2;
    let malformed_asm = asm_with_noncoding(&malformed, "Malformed", "HALT");
    let malformed_id = intern_asm_for_test(&mut sim, &malformed_asm);
    let malformed_entry = sim
        .cached_phenotype(malformed_id)
        .expect("malformed fallback");
    assert!(!malformed_entry.cassette_present);
    assert_eq!(malformed_entry.visual, neutral.visual);
    assert_eq!(
        sim.phenotype_cache_stats(),
        PhenotypeCacheStats {
            entries: 3,
            hits: 2,
            misses: 3
        }
    );

    // Simulation accessors used by host queries: cell -> cached phenotype.
    for (cell_id, expected) in [(cell_a, first), (cell_b, first), (neutral_cell, neutral)] {
        let cell = sim.cells().get(cell_id).expect("cell exists");
        assert_eq!(sim.cached_phenotype(cell.genome), Some(expected));
    }

    // Explicit invalidation makes exactly one genome miss again.
    let before = sim.phenotype_cache_stats();
    assert!(sim.invalidate_phenotype_cache(founder));
    assert!(!sim.invalidate_phenotype_cache(founder));
    let recomputed = sim.cached_phenotype(founder).expect("recomputed");
    assert_eq!(recomputed, first);
    assert_eq!(
        sim.phenotype_cache_stats(),
        PhenotypeCacheStats {
            entries: before.entries,
            hits: before.hits,
            misses: before.misses + 1
        }
    );

    // Clear and deterministic rebuild over all interned genomes.
    sim.clear_phenotype_cache();
    assert_eq!(sim.phenotype_cache_stats(), PhenotypeCacheStats::default());
    let founder_after_clear = sim.cached_phenotype(founder).expect("after clear");
    assert_eq!(founder_after_clear, first);
    assert_eq!(sim.phenotype_cache_stats().misses, 1);

    sim.rebuild_phenotype_cache();
    let rebuilt = sim.phenotype_cache_stats();
    assert_eq!(rebuilt.entries, sim.genomes().len());
    assert_eq!(rebuilt.misses, sim.genomes().len() as u64);
    assert_eq!(rebuilt.hits, 0);
    let rebuilt_visuals: Vec<_> = sim
        .genomes()
        .iter()
        .map(|(id, _)| sim.cached_phenotype(id).expect("rebuilt entry").visual)
        .collect();
    sim.rebuild_phenotype_cache();
    let again: Vec<_> = sim
        .genomes()
        .iter()
        .map(|(id, _)| sim.cached_phenotype(id).expect("rebuilt entry").visual)
        .collect();
    assert_eq!(rebuilt_visuals, again);
    let _ = malformed_id;
}

fn intern_asm_for_test(sim: &mut Simulation, asm: &str) -> vitagene_core::GenomeId {
    let genome = assemble(asm).expect("asm assembles");
    sim.genomes.intern_genome(&genome).expect("intern genome")
}

#[test]
fn phenotype_cache_validates_genome_digest_and_recomputes_after_replacement() {
    let custom = custom_phenotype();
    let sim_a =
        Simulation::from_asm(cache_config(), &asm_with_phenotype(&custom, "A")).expect("sim a");
    let neutral_genome = assemble("GENE Neutral\n    HALT\nEND\n").expect("neutral asm");
    let sim_b = Simulation::from_asm(
        cache_config(),
        &asm_with_noncoding(&neutral_genome.noncoding, "B", "HALT"),
    )
    .expect("sim b");
    let id_a = sim_a.genomes().iter().next().expect("a founder").0;
    let id_b = sim_b.genomes().iter().next().expect("b founder").0;
    assert_eq!(id_a, id_b, "fresh stores both assign GenomeId(1)");

    let mut cache = PhenotypeCache::new();
    let first = cache.resolve(sim_a.genomes(), id_a).expect("first");
    assert_eq!(first.visual, visual_phenotype(&custom));
    assert_eq!(cache.stats().misses, 1);
    // Same GenomeId handle but a different store entry/digest must not reuse
    // the stale cached phenotype.
    let second = cache.resolve(sim_b.genomes(), id_b).expect("second");
    assert_eq!(second.visual, visual_phenotype(&PhenotypeV1::default()));
    assert_ne!(second.genome_digest, first.genome_digest);
    assert_eq!(
        cache.stats(),
        PhenotypeCacheStats {
            entries: 1,
            hits: 0,
            misses: 2
        }
    );
    // Resolving the unchanged store again is a hit for the current entry.
    let third = cache.resolve(sim_b.genomes(), id_b).expect("third");
    assert_eq!(third.visual, second.visual);
    assert_eq!(cache.stats().hits, 1);
}

#[test]
fn phenotype_cache_mutation_hgt_restore_and_replay_are_deterministic() {
    let custom = custom_phenotype();
    let recipient_asm = asm_with_phenotype(&custom, "Recipient");
    let donor_asm = "GENE Donor\n    LOAD R0, #7\n    HALT\nEND\n";
    let config = SimConfig {
        initial_cells: 1,
        max_cells: 64,
        seed: 7,
        ..SimConfig::default()
    };
    let mut sim = Simulation::from_asm(config.clone(), &recipient_asm).expect("sim builds");
    let recipient_id = sim.genomes().iter().next().expect("founder").0;
    let hash_before_cache = sim.state_hash();
    let recipient_entry = sim
        .cached_phenotype(recipient_id)
        .expect("recipient phenotype");
    assert!(recipient_entry.cassette_present);
    assert_eq!(
        sim.state_hash(),
        hash_before_cache,
        "populating the phenotype cache must not change state_hash"
    );

    // Mutation: new GenomeId -> one new miss, old id stays cached.
    let recipient_genome = sim.genomes().get(recipient_id).expect("genome").clone();
    let mutated =
        recipient_genome.mutate_phenotype(PhenotypeMutationKind::Point, &mut SplitMix64::new(11));
    let mutated_id = sim.genomes.intern_genome(&mutated).expect("intern mutated");
    assert_ne!(mutated_id, recipient_id);
    let mutated_entry = sim.cached_phenotype(mutated_id).expect("mutated phenotype");
    assert!(mutated_entry.cassette_present);
    assert_ne!(mutated_entry.visual, recipient_entry.visual);
    assert_ne!(
        mutated_entry.visual.phenotype_digest,
        recipient_entry.visual.phenotype_digest
    );
    assert_eq!(sim.cached_phenotype(recipient_id), Some(recipient_entry));

    // HGT integration carries the recipient non-coding cassette and interns a
    // new genome id -> cache miss with the same visual phenotype, never stale.
    let donor_genome = assemble(donor_asm).expect("donor asm");
    let recombined =
        integrate_donor_gene(&recipient_genome, &donor_genome, 0).expect("integrate donor gene");
    assert_eq!(recombined.noncoding, recipient_genome.noncoding);
    let hgt_id = sim.genomes.intern_genome(&recombined).expect("intern hgt");
    assert_ne!(hgt_id, recipient_id);
    assert_ne!(hgt_id, mutated_id);
    let hgt_entry = sim.cached_phenotype(hgt_id).expect("hgt phenotype");
    assert_eq!(hgt_entry.phenotype, recipient_entry.phenotype);
    assert_eq!(hgt_entry.visual, recipient_entry.visual);
    let hash_with_genomes = sim.state_hash();
    assert_eq!(sim.cached_phenotype(recipient_id), Some(recipient_entry));
    assert_eq!(sim.cached_phenotype(mutated_id), Some(mutated_entry));
    assert_eq!(sim.cached_phenotype(hgt_id), Some(hgt_entry));
    assert_eq!(
        sim.state_hash(),
        hash_with_genomes,
        "cache operations must not change state_hash"
    );

    // Snapshot restore creates a fresh empty cache and reproduces the same
    // derived phenotypes deterministically; state_hash is unchanged.
    let snapshot = sim.to_snapshot_v2(HOST_WORLD_ID).expect("snapshot");
    let restored = Simulation::from_snapshot_v2(&snapshot).expect("restore");
    assert_eq!(restored.state_hash(), hash_with_genomes);
    assert_eq!(
        restored.phenotype_cache_stats(),
        PhenotypeCacheStats::default()
    );
    let restored_recipient = restored
        .cached_phenotype(recipient_id)
        .expect("restored recipient");
    assert_eq!(restored_recipient.visual, recipient_entry.visual);
    assert_eq!(
        restored.phenotype_cache_stats(),
        PhenotypeCacheStats {
            entries: 1,
            hits: 0,
            misses: 1
        }
    );
    let restored_mutated = restored
        .cached_phenotype(mutated_id)
        .expect("restored mutated");
    assert_eq!(restored_mutated.visual, mutated_entry.visual);
    let restored_hgt = restored.cached_phenotype(hgt_id).expect("restored hgt");
    assert_eq!(restored_hgt.visual, hgt_entry.visual);
    assert_eq!(restored.state_hash(), hash_with_genomes);

    // Replay/step determinism: identical seeds and genomes produce identical
    // visuals/frames/hashes before and after restore.
    let mut left = Simulation::from_asm(config.clone(), &recipient_asm).expect("left");
    let mut right = Simulation::from_asm(config.clone(), &recipient_asm).expect("right");
    let founders = left.genomes().iter().next().expect("founder").0;
    left.spawn_cell_at(founders, Vec2::new(Fx::from_int(5), Fx::from_int(5)))
        .expect("spawn left");
    right
        .spawn_cell_at(founders, Vec2::new(Fx::from_int(5), Fx::from_int(5)))
        .expect("spawn right");
    left.run_ticks(12).expect("left run");
    right.run_ticks(12).expect("right run");
    assert_eq!(left.state_hash(), right.state_hash());
    let left_frame = left
        .snapshot_frame(3, HOST_WORLD_ID, HOST_BRANCH_ID, 12)
        .expect("left frame");
    let right_frame = right
        .snapshot_frame(3, HOST_WORLD_ID, HOST_BRANCH_ID, 12)
        .expect("right frame");
    assert_eq!(left_frame, right_frame);
    let snap = left.to_snapshot_v2(HOST_WORLD_ID).expect("left snapshot");
    let mut restored_run = Simulation::from_snapshot_v2(&snap).expect("restored run");
    restored_run.run_ticks(12).expect("restored run ticks");
    left.run_ticks(12).expect("left second run");
    assert_eq!(restored_run.state_hash(), left.state_hash());
    let restored_frame = restored_run
        .snapshot_frame(4, HOST_WORLD_ID, HOST_BRANCH_ID, 24)
        .expect("restored frame");
    let live_frame = left
        .snapshot_frame(4, HOST_WORLD_ID, HOST_BRANCH_ID, 24)
        .expect("live frame");
    assert_eq!(restored_frame, live_frame);
}

#[test]
fn phenotype_frame_colors_match_cached_visual_phenotypes_for_all_cells() {
    let custom = custom_phenotype();
    let default_genome = assemble("GENE Neutral\n    HALT\nEND\n").expect("neutral asm");
    let mut sim = Simulation::from_asm(cache_config(), &asm_with_phenotype(&custom, "Pigment"))
        .expect("sim builds");
    let pigment_id = sim.genomes().iter().next().expect("founder").0;
    let neutral_id = sim.genomes.intern_genome(&default_genome).expect("intern");
    for (genome, x, y) in [
        (pigment_id, 3, 3),
        (pigment_id, 8, 3),
        (neutral_id, 3, 9),
        (neutral_id, 8, 9),
    ] {
        sim.spawn_cell_at(genome, Vec2::new(Fx::from_int(x), Fx::from_int(y)))
            .expect("spawn");
    }
    let frame = sim
        .snapshot_frame(1, HOST_WORLD_ID, HOST_BRANCH_ID, 0)
        .expect("frame");
    assert_eq!(frame.cells.len(), 4);
    let pigment_visual = visual_phenotype(&custom);
    let neutral_visual = visual_phenotype(&PhenotypeV1::default());
    let expected_pigment_index = visual_phenotype_color_index(pigment_visual.rgb8);
    let expected_neutral_index = visual_phenotype_color_index(neutral_visual.rgb8);
    assert_ne!(expected_pigment_index, expected_neutral_index);
    for cell in &frame.cells {
        let genome = sim
            .cells()
            .get(vitagene_core::CellId::new(cell.cell_id))
            .unwrap()
            .genome;
        let expected = if genome == pigment_id {
            expected_pigment_index
        } else {
            expected_neutral_index
        };
        assert_eq!(cell.phenotype_color_index, expected);
        let entry = sim.cached_phenotype(genome).expect("cached");
        assert_eq!(cell.phenotype_color_index, entry.color_index);
    }
}
