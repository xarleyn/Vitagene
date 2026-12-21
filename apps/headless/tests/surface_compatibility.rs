//! VIT-149: exercise the shared scenario parser and real VM contact paths.

#[allow(dead_code)]
#[path = "../src/assets.rs"]
mod assets;
#[allow(dead_code)]
#[path = "../src/scenario_json.rs"]
mod scenario_json;
#[allow(dead_code)]
#[path = "../src/scenario_shared.rs"]
mod scenario_shared;

use scenario_shared::{apply_scenario, parse_scenario_str, validate_scenario};
use serde_json::{Value, json};
use vitagene_core::{CellId, Fx, Vec2};
use vitagene_genome::{Genome, Kin1Cassette, assemble};
use vitagene_scheduler::{
    CompatibilityAction, DEFAULT_SURFACE_MIN_SIMILARITY_RAW, HOST_WORLD_ID, Ruleset, SimConfig,
    Simulation, SurfaceMarkers, desktop_living_simulation, marker_fingerprint,
    ruleset_hash_for_config,
};
use vitagene_world::WorldConfig;

const LIVING: &str = include_str!("../../../assets/scenarios/desktop_living.json");
const G0: &str = include_str!("../../../assets/genomes/reference/g0_phototroph.asm");
const G10: &str = include_str!("../../../assets/genomes/reference/g10_stalker.asm");
const G16: &str = include_str!("../../../assets/genomes/reference/g16_family_hunter.asm");
const SOURCE: CellId = CellId(1);
const TARGET: CellId = CellId(2);

fn apply(config: &mut SimConfig, fields: &Value) {
    let scenario = parse_scenario_str(&fields.to_string()).unwrap();
    validate_scenario(&scenario).unwrap();
    apply_scenario(config, &scenario);
    config.validate().unwrap();
}

fn calibrated() -> Value {
    json!({
        "surface_compatibility_enabled": true,
        "puncture_min_surface_similarity_q16": 0,
        "digest_min_surface_similarity_q16": 0
    })
}

#[test]
fn absent_or_explicit_defaults_preserve_old_worlds_and_hashes() {
    let mut lagoon = SimConfig::default();
    apply(&mut lagoon, &serde_json::from_str(LIVING).unwrap());
    assert_eq!(&lagoon, desktop_living_simulation().unwrap().config());
    assert!(!lagoon.mechanics.surface_compatibility_enabled);
    assert_eq!(lagoon.ruleset, Ruleset::Ecology);
    for (version, ruleset) in [
        (1, Ruleset::Legacy),
        (2, Ruleset::Ecology),
        (3, Ruleset::EcologyV3),
    ] {
        let mut expected = SimConfig::default();
        expected.set_ruleset_profile(ruleset);
        assert_eq!(
            expected.physics.solver_version,
            if version == 3 { 2 } else { 1 }
        );
        let mut implicit = SimConfig::default();
        apply(&mut implicit, &json!({"ruleset_version": version}));
        let mut explicit = SimConfig::default();
        apply(
            &mut explicit,
            &json!({
                "schema_version": 2,
                "ruleset_version": version,
                "surface_compatibility_enabled": false,
                "attach_min_surface_similarity_q16": 32768,
                "exchange_min_surface_similarity_q16": 32768,
                "puncture_min_surface_similarity_q16": 32768,
                "digest_min_surface_similarity_q16": 32768
            }),
        );
        assert_eq!(implicit, expected);
        assert_eq!(explicit, expected);
        let mut original = Simulation::from_asm(expected, G0).unwrap();
        let mut from_json = Simulation::from_asm(explicit, G0).unwrap();
        assert_eq!(original.state_hash(), from_json.state_hash());
        original.run_ticks(4).unwrap();
        from_json.run_ticks(4).unwrap();
        assert_eq!(original.state_hash(), from_json.state_hash());
        let snapshot = from_json.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
        assert_eq!(
            snapshot.physics.solver_version,
            implicit.physics.solver_version
        );
        assert!(snapshot.world_config.surface.is_none());
        assert!(snapshot.scheduler.surface.is_none());
    }
}

#[test]
fn custom_threshold_alone_changes_config_identity_without_enabling_the_filter() {
    let mut config = SimConfig::default();
    let old = Simulation::from_asm(config.clone(), G0).unwrap();
    apply(
        &mut config,
        &json!({"digest_min_surface_similarity_q16": 0}),
    );
    assert!(!config.mechanics.surface_compatibility_enabled);
    let changed = Simulation::from_asm(config, G0).unwrap();
    assert_ne!(old.state_hash(), changed.state_hash());
    assert_ne!(
        ruleset_hash_for_config(old.config(), HOST_WORLD_ID).unwrap(),
        ruleset_hash_for_config(changed.config(), HOST_WORLD_ID).unwrap()
    );
    assert!(old.replay_log().genesis_binding_v1().is_some());
    assert_ne!(
        old.replay_log().genesis_binding_v1(),
        changed.replay_log().genesis_binding_v1()
    );
}

#[test]
fn partial_overrides_preserve_kin_selection_and_roundtrip_all_four_thresholds() {
    let mut config = SimConfig::default();
    let original = ruleset_hash_for_config(&config, HOST_WORLD_ID).unwrap();
    apply(
        &mut config,
        &json!({
            "schema_version": 2,
            "attach_min_surface_similarity_q16": 0,
            "exchange_min_surface_similarity_q16": 65536,
            "puncture_min_surface_similarity_q16": 1,
            "digest_min_surface_similarity_q16": 8192,
            "kin_relatedness_threshold_q16": 49152
        }),
    );
    assert!(!config.mechanics.surface_compatibility_enabled);
    apply(&mut config, &json!({"surface_compatibility_enabled": true}));
    assert!(config.mechanics.surface_compatibility_enabled);
    assert_eq!(config.mechanics.kin_relatedness_threshold_q16, 49152);
    assert_eq!(config.mechanics.attach_min_surface_similarity_raw, 0);
    assert_eq!(config.mechanics.exchange_min_surface_similarity_raw, 65536);
    assert_eq!(config.combat.puncture_min_surface_similarity_raw, 1);
    assert_eq!(config.combat.digest_min_surface_similarity_raw, 8192);
    assert_ne!(
        original,
        ruleset_hash_for_config(&config, HOST_WORLD_ID).unwrap()
    );
    let mut sim = Simulation::from_asm(config, G0).unwrap();
    sim.run_ticks(4).unwrap();
    let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.config().mechanics, sim.config().mechanics);
    assert_eq!(restored.config().combat, sim.config().combat);
    assert_eq!(restored.state_hash(), sim.state_hash());
    restored.run_ticks(4).unwrap();
    sim.run_ticks(4).unwrap();
    assert_eq!(restored.state_hash(), sim.state_hash());
}

#[test]
fn invalid_thresholds_switch_types_and_duplicates_are_rejected() {
    for action in ["attach", "exchange", "puncture", "digest"] {
        let key = format!("{action}_min_surface_similarity_q16");
        for value in [-1, 65537] {
            let file = parse_scenario_str(&format!(r#"{{"{key}":{value}}}"#)).unwrap();
            assert!(validate_scenario(&file).unwrap_err().contains(&key));
        }
        for value in ["true", "0.5", r#""32768""#, "null"] {
            assert!(parse_scenario_str(&format!(r#"{{"{key}":{value}}}"#)).is_err());
        }
        assert!(parse_scenario_str(&format!(r#"{{"{key}":0,"{key}":1}}"#)).is_err());
    }
    assert!(parse_scenario_str(r#"{"surface_compatibility_enabled":1}"#).is_err());
    assert!(
        parse_scenario_str(
            r#"{"surface_compatibility_enabled":true,"surface_compatibility_enabled":false}"#
        )
        .is_err()
    );
    assert!(parse_scenario_str(r#"{"digest_min_surface_similarity_q61":0}"#).is_err());
}

fn pair(hunter: &str, target: Genome, fields: &Value) -> Simulation {
    let mut config = SimConfig::default();
    apply(&mut config, &serde_json::from_str(LIVING).unwrap());
    apply(&mut config, fields);
    // Isolate the contact without changing the living preset's physics,
    // environmental parameters, costs, light cycle or VM cadence.
    config.initial_cells = 2;
    config.world = WorldConfig::new(16, 16, Fx::ONE).with_chunk_size(16);
    let positions = [
        Vec2::new(Fx::from_int(6), Fx::from_int(8)),
        Vec2::new(Fx::from_int(8), Fx::from_int(8)),
    ];
    Simulation::new_with_founders_at(
        config,
        &[assemble(hunter).unwrap(), target],
        Some(&positions),
    )
    .unwrap()
}

fn first_digest(mut sim: Simulation) -> Simulation {
    // g10 disperses at birth and starts tracking at age 10. g16 can
    // strike on the first VM tick. Wait for a real attempt in both cases.
    for _ in 0..60 {
        sim.step().unwrap();
        assert!(sim.audit().balanced);
        let events = sim.tick_capture();
        if events.contacts.iter().any(|hit| hit.digest)
            || events
                .compatibility_rejections
                .iter()
                .any(|e| e.action == CompatibilityAction::Digest)
        {
            return sim;
        }
    }
    panic!("neither a successful digest nor a surface rejection occurred");
}

fn markers(names: &[&str]) -> SurfaceMarkers {
    SurfaceMarkers::from_marker_ids(names.iter().map(|name| marker_fingerprint(name)).collect())
}

#[test]
fn reference_g10_and_g16_can_feed_on_g0_only_with_open_attack_thresholds() {
    for (hunter, genes, has_kin) in [
        (G10, &["Scatter", "Track", "Split"][..], false),
        (G16, &["Hunt", "Split"][..], true),
    ] {
        let run = |fields: Value| first_digest(pair(hunter, assemble(G0).unwrap(), &fields));
        let off = run(json!({}));
        let strict = run(json!({"surface_compatibility_enabled":true}));
        let open = run(calibrated());
        assert_eq!(off.tick(), strict.tick());
        assert_eq!(off.tick(), open.tick());
        assert_eq!(strict.surface_markers(SOURCE), Some(markers(genes)));
        assert_eq!(
            strict.surface_markers(TARGET),
            Some(markers(&["Metabolize", "Reproduce"]))
        );
        assert_eq!(strict.kin_profile(SOURCE).unwrap().has_kin1(), has_kin);
        assert!(!strict.kin_profile(TARGET).unwrap().has_kin1());
        assert_eq!(strict.relatedness_q16(SOURCE, TARGET), Some(0));
        assert_eq!(strict.counters().digests, 0);
        assert_eq!(strict.counters().punctures, 0);
        assert!(strict.tick_capture().contacts.is_empty());
        let denied = &strict.tick_capture().compatibility_rejections;
        assert_eq!(denied.len(), 1 + usize::from(has_kin));
        assert_eq!(strict.counters().immune_rejections, denied.len() as u64);
        for event in denied {
            assert_eq!((event.source, event.target), (SOURCE, TARGET));
            assert_eq!(event.similarity_raw, 0);
            assert_eq!(event.threshold_raw, DEFAULT_SURFACE_MIN_SIMILARITY_RAW);
        }
        for sim in [&off, &open] {
            let bite = sim
                .tick_capture()
                .contacts
                .iter()
                .find(|hit| hit.digest)
                .unwrap();
            assert_eq!((bite.source, bite.target), (SOURCE, TARGET));
            assert!(bite.energy_received_raw > 0 && bite.biomass_raw > 0);
            assert_eq!(sim.counters().digests, 1);
            assert_eq!(sim.counters().punctures, u64::from(has_kin));
            assert_eq!(sim.counters().immune_rejections, 0);
        }
        assert_eq!(
            open.config().mechanics.attach_min_surface_similarity_raw,
            DEFAULT_SURFACE_MIN_SIMILARITY_RAW
        );
        assert_eq!(
            open.config().mechanics.exchange_min_surface_similarity_raw,
            DEFAULT_SURFACE_MIN_SIMILARITY_RAW
        );
        assert_eq!(off.tick_capture().contacts, open.tick_capture().contacts);
        assert_ne!(off.state_hash(), open.state_hash());
        eprintln!(
            "{} vs g0 tick={} disabled_and_calibrated={:?} strict={denied:?}",
            if has_kin { "g16" } else { "g10" },
            off.tick().get(),
            off.tick_capture().contacts,
        );
    }
}

#[test]
fn g16_selects_nonkin_then_tests_the_kin1_score_at_the_contact_boundary() {
    let family = Kin1Cassette::decode(&assemble(G16).unwrap()).unwrap();
    let g0 = assemble(G0).unwrap();
    let mut sibling = pair(G16, g0.clone().with_kin1_cassette(&family), &calibrated());
    for _ in 0..12 {
        sibling.step().unwrap();
        assert!(sibling.audit().balanced);
        assert!(sibling.tick_capture().contacts.is_empty());
        assert!(sibling.tick_capture().compatibility_rejections.is_empty());
    }
    assert_eq!(sibling.surface_similarity_q16(SOURCE, TARGET), Some(0));
    assert_eq!(sibling.relatedness_q16(SOURCE, TARGET), Some(Fx::ONE.raw()));

    let mut loci = family.loci();
    for allele in &mut loci[2..] {
        *allele ^= 1;
    }
    let partial = g0.with_kin1_cassette(&Kin1Cassette::from_loci(loci));
    let score = Fx::ONE.raw() / 4;
    let mut policy = calibrated();
    policy["digest_min_surface_similarity_q16"] = json!(score);
    let accepted = first_digest(pair(G16, partial.clone(), &policy));
    assert_eq!(accepted.surface_similarity_q16(SOURCE, TARGET), Some(0));
    assert_eq!(accepted.relatedness_q16(SOURCE, TARGET), Some(score));
    assert_eq!(accepted.counters().digests, 1);
    policy["digest_min_surface_similarity_q16"] = json!(score + 1);
    let blocked = first_digest(pair(G16, partial, &policy));
    assert_eq!(blocked.counters().punctures, 1);
    assert_eq!(blocked.counters().digests, 0);
    let rejected = &blocked.tick_capture().compatibility_rejections;
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0].action, CompatibilityAction::Digest);
    assert_eq!(rejected[0].similarity_raw, score);
    assert_eq!(rejected[0].threshold_raw, score + 1);
}
