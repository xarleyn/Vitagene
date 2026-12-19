//! VIT-138 additive career ledger extension v10: codec, validation, limits
//! and snapshot/manifest compatibility.

use std::collections::BTreeMap;

use vitagene_protocol::career::{
    CAREER_VERSION, CareerCounters, CareerSnapshotV1, CellCareerSummary, MAX_ARCHIVE,
};
use vitagene_protocol::sim::GenomeRefV1;
use vitagene_protocol::snapshot_v2::{
    SchedulerPhenotypeV2, SchedulerStateV2, V2_MAX_CELLS, WorldSnapshotV2,
};
use vitagene_protocol::{BranchId, Digest, fixture_manifest_params_v2};

fn genome_ref(seed: u8) -> GenomeRefV1 {
    GenomeRefV1::new(1, Digest::from_bytes([seed; 32]))
}

fn all_counters() -> CareerCounters {
    CareerCounters {
        offspring: 1,
        mutations: 2,
        hgt_exchanges: 3,
        hgt_integrations: 4,
        external_raw: 5,
        chemical_raw: 6,
        useful_raw: 7,
        prey_energy_raw: 8,
        energy_lost_raw: 9,
        vm_raw: 10,
        maintenance_raw: 11,
        movement_raw: 12,
        actions_raw: 13,
        bonds_raw: 14,
        repair_raw: 15,
        reinforce_raw: 16,
        division_raw: 17,
        envelope_raw: 18,
        metabolism_raw: 19,
        absorbed_raw: 20,
        converted_raw: 21,
        built_raw: 22,
        transferred_raw: 23,
        received_raw: 24,
        lost_raw: 25,
        actions: 26,
        reactions: 27,
        absorb_attempts: 28,
        absorptions: 29,
        attack_attempts: 30,
        attacks: 31,
        repair_attempts: 32,
        repairs: 33,
        transfer_attempts: 34,
        transfers: 35,
        signals: 36,
        bonds: 37,
        damage_dealt_raw: 38,
        damage_taken_raw: 39,
        healed_raw: 40,
        mitigated_raw: 41,
    }
}

fn summary(cell_id: u64, parent: Option<u64>) -> CellCareerSummary {
    CellCareerSummary {
        cell_id,
        genome: genome_ref(cell_id as u8),
        lineage_id: 1,
        parent,
        birth_depth: u32::from(parent.is_some()),
        birth_tick: 0,
        observed_from: 0,
        age_ticks: 0,
        death: None,
        counts: all_counters(),
    }
}

fn sample_snapshot(tick: u64) -> CareerSnapshotV1 {
    let mut archived = summary(1, None);
    archived.birth_tick = 0;
    archived.observed_from = 0;
    archived.age_ticks = tick.saturating_sub(2);
    archived.death = Some((tick.saturating_sub(2), 1));

    let mut live_a = summary(2, Some(1));
    live_a.birth_tick = 1;
    live_a.observed_from = 1;
    live_a.age_ticks = tick.saturating_sub(1);
    live_a.counts = all_counters();

    let mut live_b = summary(3, Some(1));
    live_b.birth_tick = 2;
    live_b.observed_from = tick.clamp(2, 5);
    live_b.age_ticks = tick.saturating_sub(2);
    live_b.counts = CareerCounters::default();

    CareerSnapshotV1 {
        capacity: 4,
        evicted: 3,
        live: vec![live_a, live_b],
        archived: vec![archived],
    }
}

fn scheduler_with_careers(careers: CareerSnapshotV1, tick: u64) -> SchedulerStateV2 {
    let mut scheduler = WorldSnapshotV2::fixture_v2().scheduler;
    scheduler.tick = tick;
    scheduler.careers = Some(careers);
    scheduler
}

#[test]
fn career_counters_merge_and_spent_accounting_are_exact() {
    let counters = all_counters();
    assert_eq!(counters.fields().count(), 41);
    let spent = 10 + 11 + 12 + 13 + 14 + 15 + 16 + 17 + 18 + 19;
    assert_eq!(counters.spent_raw(), spent);

    let mut merged = counters.clone();
    merged.merge(&counters);
    assert_eq!(merged.offspring, 2);
    assert_eq!(merged.lost_raw, 50);
    assert_eq!(merged.spent_raw(), spent * 2);

    let mut saturated = CareerCounters {
        lost_raw: u64::MAX,
        ..CareerCounters::default()
    };
    saturated.merge(&counters);
    assert_eq!(saturated.lost_raw, u64::MAX);
}

#[test]
fn career_extension_v10_is_additive_roundtrips_and_preserves_partial_and_censored() {
    let fixture = WorldSnapshotV2::fixture_v2();
    let base_scheduler = fixture.scheduler.clone();
    assert!(base_scheduler.careers.is_none());
    let base_payload = base_scheduler.encode_payload().unwrap();

    let careers = sample_snapshot(10);
    careers.validate(10).unwrap();
    assert!(!careers.archived[0].censored());
    assert!(!careers.archived[0].partial());
    assert!(careers.live[0].censored());
    assert!(!careers.live[0].partial());
    assert!(careers.live[1].censored());
    assert!(careers.live[1].partial());

    let mut scheduler = base_scheduler.clone();
    scheduler.tick = 10;
    scheduler.careers = Some(careers.clone());
    let payload = scheduler.encode_payload().unwrap();
    let base_tick10 = {
        let mut plain = base_scheduler.clone();
        plain.tick = 10;
        plain.encode_payload().unwrap()
    };
    assert_eq!(&payload[..base_tick10.len()], &base_tick10[..]);
    assert_eq!(payload[base_tick10.len()], 10);
    let decoded = SchedulerStateV2::decode_payload(&payload).unwrap();
    assert_eq!(decoded, scheduler);
    assert_eq!(decoded.careers, Some(careers.clone()));
    assert_eq!(CAREER_VERSION, 1);
    // A careers-None payload keeps the exact legacy prefix and byte length.
    assert_eq!(base_payload, base_scheduler.encode_payload().unwrap());
    assert!(base_payload.len() < payload.len());
}

#[test]
fn career_extension_v10_composes_with_phenotype_extension_v9() {
    let fixture = WorldSnapshotV2::fixture_v2();
    let base_payload = fixture.scheduler.encode_payload().unwrap();
    let phenotype = SchedulerPhenotypeV2 {
        envelope_build_energy_spent_raw: 1_024,
        envelope_maint_paid_raw: 640,
        envelope_maint_unpaid_ticks: 0,
        envelope_thickness_degraded_q16: 0,
        envelope_repair_energy_spent_raw: 0,
        cells: Vec::new(),
        pigment_maint_paid_raw: 0,
        pigment_maint_unpaid_ticks: 0,
        photodamage_applied_raw: 0,
        toxin_damage_applied_raw: 0,
        puncture_attempts: 0,
        puncture_damage_applied_raw: 0,
        digest_damage_applied_raw: 0,
    };

    let mut phenotype_only = fixture.scheduler.clone();
    phenotype_only.phenotype = Some(phenotype.clone());
    let v9_payload = phenotype_only.encode_payload().unwrap();
    assert_eq!(&v9_payload[..base_payload.len()], &base_payload[..]);
    assert_eq!(v9_payload[base_payload.len()], 9);
    assert_eq!(
        SchedulerStateV2::decode_payload(&v9_payload).unwrap(),
        phenotype_only
    );

    let mut both = phenotype_only.clone();
    both.tick = 10;
    both.phenotype = Some(phenotype);
    both.careers = Some(sample_snapshot(10));
    let v10_payload = both.encode_payload().unwrap();
    assert_eq!(v10_payload[base_payload.len()], 10);
    assert_eq!(
        SchedulerStateV2::decode_payload(&v10_payload).unwrap(),
        both
    );

    let mut careers_only = fixture.scheduler.clone();
    careers_only.tick = 10;
    careers_only.careers = Some(sample_snapshot(10));
    let payload = careers_only.encode_payload().unwrap();
    assert_eq!(payload[base_payload.len()], 10);
    assert_eq!(
        SchedulerStateV2::decode_payload(&payload).unwrap(),
        careers_only
    );
}

#[test]
fn career_validation_rejects_malformed_records_ordering_and_limits() {
    let base = sample_snapshot(10);
    base.validate(10).unwrap();

    let mut bad = base.clone();
    bad.live[1].birth_tick = 6; // birth after observed_from
    assert!(bad.validate(10).is_err());

    let mut bad = base.clone();
    bad.live[0].observed_from = 11; // observed after snapshot tick
    assert!(bad.validate(10).is_err());

    let mut bad = base.clone();
    bad.archived[0].death = Some((11, 1)); // death after snapshot tick
    assert!(bad.validate(10).is_err());

    for code in [0u8, 8, 255] {
        let mut bad = base.clone();
        bad.archived[0].death = Some((8, code));
        assert!(bad.validate(10).is_err(), "death code {code} must fail");
    }
    for code in 1..=7u8 {
        let mut ok = base.clone();
        ok.archived[0].death = Some((8, code));
        ok.validate(10).unwrap();
    }

    let mut bad = base.clone();
    bad.live[0].parent = Some(2); // parent must be strictly older
    assert!(bad.validate(10).is_err());

    let mut bad = base.clone();
    bad.live[0].age_ticks = 10; // end(10) - birth(1) == 9
    assert!(bad.validate(10).is_err());

    let mut bad = base.clone();
    bad.live[0].death = Some((9, 1)); // live records must be censored
    assert!(bad.validate(10).is_err());

    let mut bad = base.clone();
    bad.archived[0].death = None; // archived records must be dead
    assert!(bad.validate(10).is_err());

    let mut bad = base.clone();
    bad.capacity = MAX_ARCHIVE + 1;
    assert!(bad.validate(10).is_err());

    let mut bad = base.clone();
    bad.capacity = 0;
    assert!(bad.validate(10).is_err());

    let mut bad = base.clone();
    bad.live.reverse(); // live must be sorted by cell_id
    assert!(bad.validate(10).is_err());

    let mut bad = base.clone();
    let mut second_archived = bad.live[0].clone();
    second_archived.death = Some((5, 2));
    second_archived.observed_from = 0;
    second_archived.birth_tick = 0;
    second_archived.age_ticks = 5;
    bad.archived.push(second_archived); // death ticks 8 then 5
    bad.capacity = 4;
    assert!(bad.validate(10).is_err());

    let mut bad = base.clone();
    let mut duplicate = bad.archived[0].clone();
    duplicate.death = Some((9, 1));
    duplicate.age_ticks = 9;
    bad.archived.push(duplicate); // duplicate archived id + non-sorted tick
    bad.capacity = 4;
    assert!(bad.validate(10).is_err());

    let mut bad = base.clone();
    bad.archived.push(bad.live[0].clone()); // archived id also live
    bad.archived[1].death = Some((9, 1));
    bad.archived[1].age_ticks = 9;
    assert!(bad.validate(10).is_err());

    let mut bad = base.clone();
    bad.archived[0].cell_id = 2; // overlaps live id 2
    assert!(bad.validate(10).is_err());
}

#[test]
fn career_extension_rejects_bad_encoding_and_decode_limits() {
    let base_scheduler = WorldSnapshotV2::fixture_v2().scheduler;
    let base_payload = base_scheduler.encode_payload().unwrap();
    let extension = base_payload.len();

    let scheduler = scheduler_with_careers(sample_snapshot(10), 10);
    let payload = scheduler.encode_payload().unwrap();
    assert_eq!(payload[extension], 10);
    let career_start = extension + 1 + 9;

    let mut bad = payload.clone();
    bad[extension] = 11;
    assert!(SchedulerStateV2::decode_payload(&bad).is_err());

    let mut bad = payload.clone();
    bad[extension + 1] = 2;
    assert!(SchedulerStateV2::decode_payload(&bad).is_err());

    let mut bad = payload.clone();
    bad[career_start..career_start + 2].copy_from_slice(&2u16.to_le_bytes());
    assert!(SchedulerStateV2::decode_payload(&bad).is_err());

    let mut bad = payload.clone();
    bad[career_start + 2..career_start + 6].copy_from_slice(&(MAX_ARCHIVE + 1).to_le_bytes());
    assert!(SchedulerStateV2::decode_payload(&bad).is_err());

    let mut bad = payload.clone();
    let too_many_live = u32::try_from(V2_MAX_CELLS).unwrap() + 1;
    bad[career_start + 14..career_start + 18].copy_from_slice(&too_many_live.to_le_bytes());
    assert!(SchedulerStateV2::decode_payload(&bad).is_err());

    let mut bad = payload.clone();
    bad.pop();
    assert!(SchedulerStateV2::decode_payload(&bad).is_err());

    let mut bad = payload.clone();
    bad.push(0);
    assert!(SchedulerStateV2::decode_payload(&bad).is_err());

    // Archived count limit is the snapshot capacity, not just MAX_ARCHIVE.
    let archived_only = CareerSnapshotV1 {
        capacity: 1,
        evicted: u64::MAX,
        live: Vec::new(),
        archived: vec![sample_snapshot(10).archived[0].clone()],
    };
    let archived_scheduler = scheduler_with_careers(archived_only, 10);
    let encoded = archived_scheduler.encode_payload().unwrap();
    let decoded = SchedulerStateV2::decode_payload(&encoded).unwrap();
    assert_eq!(decoded.careers.as_ref().unwrap().evicted, u64::MAX);
    let archived_count_offset = career_start + 2 + 4 + 8 + 4;
    let mut bad = encoded.clone();
    bad[archived_count_offset..archived_count_offset + 4].copy_from_slice(&2u32.to_le_bytes());
    assert!(SchedulerStateV2::decode_payload(&bad).is_err());

    // Encoding validation rejects archived > capacity before writing bytes.
    let invalid_scheduler = scheduler_with_careers(
        CareerSnapshotV1 {
            capacity: 0,
            evicted: 0,
            live: Vec::new(),
            archived: vec![sample_snapshot(10).archived[0].clone()],
        },
        10,
    );
    assert!(invalid_scheduler.encode_payload().is_err());

    // Validation is also tied to the outer scheduler tick.
    let wrong_tick = scheduler_with_careers(sample_snapshot(10), 9);
    assert!(wrong_tick.encode_payload().is_err());
}

#[test]
fn career_extension_snapshot_manifest_roundtrip_and_hash_address() {
    let base = WorldSnapshotV2::fixture_v2();
    let base_hash = base.state_hash().unwrap();

    let mut snapshot = base.clone();
    let mut careers = sample_snapshot(10);
    careers.archived[0].death = Some((2, 1));
    careers.archived[0].age_ticks = 2;
    careers.live[0].birth_tick = 0;
    careers.live[0].observed_from = 0;
    careers.live[0].age_ticks = 0;
    snapshot.scheduler.tick = 10;
    snapshot.scheduler.careers = Some(careers);
    assert_ne!(snapshot.state_hash().unwrap(), base_hash);

    let mut without_careers = snapshot.clone();
    without_careers.scheduler.careers = None;
    assert_ne!(
        snapshot.state_hash().unwrap(),
        without_careers.state_hash().unwrap(),
        "career section content changes snapshot state hash/address"
    );

    let sections = snapshot.encode_sections().unwrap();
    let manifest = snapshot
        .build_manifest(
            &sections,
            fixture_manifest_params_v2(BranchId::from_u128(9), None),
        )
        .unwrap();
    assert_eq!(manifest.state_hash, snapshot.state_hash().unwrap());
    let payloads: BTreeMap<(u16, Vec<u8>), Vec<u8>> = sections
        .iter()
        .map(|section| {
            (
                (section.kind.as_u16(), section.logical_key.clone()),
                section.canonical_payload.clone(),
            )
        })
        .collect();
    let restored = WorldSnapshotV2::from_manifest_sections(&manifest, &payloads).unwrap();
    assert_eq!(restored, snapshot);
    assert_eq!(restored.scheduler.careers.as_ref().unwrap().capacity, 4);
}
