use super::*;
use crate::config::SimConfig;
use crate::host::G0_PHOTOTROPH_ASM;

fn g0_sim() -> Simulation {
    Simulation::from_asm(SimConfig::default(), G0_PHOTOTROPH_ASM).expect("g0 sim")
}

#[test]
fn level_ladder_is_explicit_and_parses() {
    assert_eq!(LodLevel::ALL.len(), 4);
    for level in LodLevel::ALL {
        assert_eq!(LodLevel::from_number(level.number()), Some(level));
        assert_eq!(LodLevel::parse(&level.number().to_string()), Some(level));
        assert_eq!(LodLevel::parse(level.name()), Some(level));
    }
    assert_eq!(LodLevel::try_from(4u8), Err(LodError::InvalidLevel(4)));
    assert!(LodLevel::parse("9").is_none());
}

#[test]
fn lod_world_report_has_units_derived_flags_and_unavailable() {
    let sim = g0_sim();
    let report = sim.lod_view(&LodQuery::world()).unwrap();
    assert_eq!(report.schema, LOD_SCHEMA);
    assert_eq!(report.schema_version, 1);
    assert_eq!(report.level, 0);
    assert_eq!(report.level_name, "world");
    assert!(report.read_only);
    assert!(!report.authoritative);
    assert_eq!(report.tick, 0);
    assert_eq!(report.state_hash, sim.state_hash_hex());
    assert_eq!(report.units.energy_raw_per_u, 256);
    assert_eq!(report.units.energy_raw_per_e, 65_536);
    assert_eq!(report.units.matter_raw_per_q, 65_536);
    let LodData::World(world) = &report.data else {
        panic!("expected world data");
    };
    assert_eq!(world.live_cells, 8);
    assert_eq!(world.births, 0);
    assert_eq!(world.deaths, 0);
    assert!(world.balanced);
    assert_eq!(world.mean_energy.as_value().map(|e| e.raw), Some(131_072));
    assert_eq!(world.mean_energy.as_value().map(|e| e.u), Some(512));
    assert!(matches!(
        &world.mean_energy,
        LodValue::Available { derived: true, .. }
    ));
    assert_eq!(world.max_birth_depth.as_value().copied(), Some(0));
    assert_eq!(world.median_birth_depth_x2.as_value().copied(), Some(0));
    assert!(matches!(
        &world.species_count,
        LodValue::Unavailable { reason } if reason.contains("not tracked")
    ));
    assert!(!world.unavailable.is_empty());
    // The data serializes with explicit derived and unavailable tags.
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["data"]["mean_energy"]["derived"], true);
    assert_eq!(json["data"]["species_count"]["status"], "unavailable");
    assert!(json["data"]["species_count"]["reason"].is_string());
}

#[test]
fn lod_world_unavailable_for_empty_population() {
    let mut sim = g0_sim();
    for id in sim.cells().ids().collect::<Vec<_>>() {
        sim.kill_cell(id, vitagene_cell::DeathCause::MaintenanceUnpaid)
            .unwrap();
    }
    // kill_cell only removes; simulate an empty store check through public
    // world report (bounds none, derived fields unavailable).
    let report = sim.lod_view(&LodQuery::world()).unwrap();
    let LodData::World(world) = report.data else {
        panic!("expected world data");
    };
    assert_eq!(world.live_cells, 0);
    assert!(world.bounds.is_none());
    assert!(world.mean_energy.as_value().is_none());
    assert!(matches!(
        world.mean_energy,
        LodValue::Unavailable { reason } if reason == "no live cells"
    ));
    assert!(matches!(
        world.max_birth_depth,
        LodValue::Unavailable { reason } if reason == "no live cells"
    ));
    assert!(matches!(
        world.median_birth_depth_x2,
        LodValue::Unavailable { reason } if reason == "no live cells"
    ));
}

#[test]
fn lod_is_read_only_and_deterministic_for_all_levels() {
    let mut sim = g0_sim();
    sim.run_ticks(12).unwrap();
    let before_hash = sim.state_hash();
    let before_counters = sim.counters().clone();
    let queries = [
        LodQuery::world(),
        LodQuery::chunks(),
        LodQuery::cells(0, 4),
        LodQuery::cell_detail(Some(CellId::new(1))),
    ];
    for query in &queries {
        let first = sim.lod_view(query).unwrap();
        let second = sim.lod_view(query).unwrap();
        assert_eq!(first, second);
        let json_a = serde_json::to_string(&first).unwrap();
        let json_b = serde_json::to_string(&second).unwrap();
        assert_eq!(json_a, json_b);
    }
    assert_eq!(sim.state_hash(), before_hash);
    assert_eq!(sim.counters(), &before_counters);
    assert_eq!(sim.tick().get(), 12);

    // A clone-like independent run that computes LOD does not affect the
    // next steps: two identical runs, only one reads LOD between steps.
    let mut control = g0_sim();
    control.run_ticks(12).unwrap();
    let mut observed = g0_sim();
    observed.run_ticks(12).unwrap();
    for query in &queries {
        let _ = observed.lod_view(query).unwrap();
    }
    assert_eq!(observed.state_hash(), control.state_hash());
    observed.run_ticks(6).unwrap();
    control.run_ticks(6).unwrap();
    assert_eq!(observed.state_hash(), control.state_hash());
}

#[test]
fn lod_chunks_are_sorted_and_aggregate_cells() {
    let config = SimConfig {
        initial_cells: 1,
        ..SimConfig::default()
    };
    let sim = Simulation::from_asm(config, G0_PHOTOTROPH_ASM).expect("g0 sim");
    let report = sim.lod_view(&LodQuery::chunks()).unwrap();
    let LodData::Chunks(chunks) = report.data else {
        panic!("expected chunks data");
    };
    assert_eq!(chunks.chunk_size, 16);
    assert_eq!(chunks.chunks_x, 2);
    assert_eq!(chunks.chunks_y, 2);
    assert_eq!(chunks.chunk_count, 4);
    assert_eq!(chunks.chunks.len(), 4);
    let keys: Vec<(u32, u32)> = chunks
        .chunks
        .iter()
        .map(|chunk| (chunk.chunk_x, chunk.chunk_y))
        .collect();
    let mut sorted = keys.clone();
    sorted.sort_unstable();
    assert_eq!(keys, sorted);
    assert_eq!(
        chunks
            .chunks
            .iter()
            .map(|chunk| chunk.cell_count)
            .sum::<u32>(),
        1
    );
    let empty = chunks.chunks.iter().find(|chunk| chunk.cell_count == 0);
    assert!(empty.is_some());
    if let Some(chunk) = empty {
        assert!(matches!(
            chunk.mean_energy,
            LodValue::Unavailable { reason } if reason == "chunk has no live cells"
        ));
        assert!(matches!(
            chunk.dominant_genome_digest_prefix,
            LodValue::Unavailable { .. }
        ));
        assert!(matches!(chunk.bounds, LodValue::Unavailable { .. }));
    }
    let populated = chunks
        .chunks
        .iter()
        .find(|chunk| chunk.cell_count > 0)
        .unwrap();
    let prefix = populated.dominant_genome_digest_prefix.as_value().unwrap();
    assert_eq!(prefix.len(), LOD_GENOME_PREFIX_HEX_LEN);
    assert!(prefix.chars().all(|c| c.is_ascii_hexdigit()));
    assert!(matches!(
        populated.dominant_genome_digest_prefix,
        LodValue::Available { derived: true, .. }
    ));
    let mean = populated.mean_energy.as_value().unwrap();
    assert_eq!(mean.raw, 131_072);
    assert_eq!(mean.u, 512);
    assert_eq!(mean.e_q16, 131_072);
}

#[test]
fn lod_cells_page_is_sorted_validated_and_paginated() {
    let sim = g0_sim();
    let all = sim.lod_view(&LodQuery::cells(0, 100)).unwrap();
    let LodData::Cells(page) = all.data else {
        panic!("expected cells data");
    };
    assert_eq!(page.total_cells, 8);
    assert_eq!(page.returned, 8);
    assert!(!page.has_more);
    assert_eq!(page.next_offset, None);
    let ids: Vec<u64> = page.cells.iter().map(|cell| cell.cell_id).collect();
    assert_eq!(ids, (1..=8).collect::<Vec<_>>());
    let first = &page.cells[0];
    assert_eq!(first.energy_raw, 131_072);
    assert_eq!(first.energy_u.as_value().copied(), Some(512));
    assert_eq!(first.energy_e_q16.as_value().copied(), Some(131_072));
    assert!(matches!(
        first.energy_u,
        LodValue::Available { derived: true, .. }
    ));
    assert_eq!(first.age_ticks, 0);
    assert_eq!(first.birth_depth, 0);
    assert!(first.alive);
    let prefix = first.genome_digest_prefix.as_value().unwrap();
    assert_eq!(prefix.len(), LOD_GENOME_PREFIX_HEX_LEN);

    let page2 = sim.lod_view(&LodQuery::cells(3, 2)).unwrap();
    let LodData::Cells(page2) = page2.data else {
        panic!("expected cells data");
    };
    assert_eq!(page2.offset, 3);
    assert_eq!(page2.returned, 2);
    assert!(page2.has_more);
    assert_eq!(page2.next_offset, Some(5));
    assert_eq!(
        page2
            .cells
            .iter()
            .map(|cell| cell.cell_id)
            .collect::<Vec<_>>(),
        vec![4, 5]
    );

    let tail = sim.lod_view(&LodQuery::cells(7, 2)).unwrap();
    let LodData::Cells(tail) = tail.data else {
        panic!("expected cells data");
    };
    assert_eq!(tail.returned, 1);
    assert!(!tail.has_more);
    assert_eq!(tail.cells[0].cell_id, 8);

    let beyond = sim.lod_view(&LodQuery::cells(99, 2)).unwrap();
    let LodData::Cells(beyond) = beyond.data else {
        panic!("expected cells data");
    };
    assert_eq!(beyond.returned, 0);
    assert!(!beyond.has_more);
    assert_eq!(beyond.next_offset, None);
    assert!(beyond.cells.is_empty());

    assert_eq!(
        sim.lod_view(&LodQuery::cells(0, 0)).unwrap_err(),
        LodError::InvalidLimit(0)
    );
    assert_eq!(
        sim.lod_view(&LodQuery::cells(0, LOD_MAX_CELL_LIMIT + 1))
            .unwrap_err(),
        LodError::InvalidLimit(LOD_MAX_CELL_LIMIT + 1)
    );
}

#[test]
fn lod_cell_detail_reports_tracked_fields_and_honest_gaps() {
    let sim = g0_sim();
    let report = sim
        .lod_view(&LodQuery::cell_detail(Some(CellId::new(2))))
        .unwrap();
    let LodData::CellDetail(detail) = report.data else {
        panic!("expected cell detail data");
    };
    assert_eq!(detail.requested_cell_id, Some(2));
    assert_eq!(detail.resolved_cell_id, Some(2));
    let cell = detail.cell.as_value().unwrap();
    assert_eq!(cell.cell_id, 2);
    assert_eq!(cell.birth_depth, 0);
    assert_eq!(cell.lifecycle, "active");
    assert!(cell.alive);
    assert_eq!(cell.pools_raw.b_raw, 8 * 65_536);
    assert_eq!(cell.energy_u.as_value().copied(), Some(512));
    assert!(
        detail
            .unavailable
            .iter()
            .any(|field| field.field == "vm_state")
    );
    assert!(
        detail
            .unavailable
            .iter()
            .any(|field| field.field == "sensors")
    );

    let default_report = sim.lod_view(&LodQuery::cell_detail(None)).unwrap();
    let LodData::CellDetail(default_detail) = default_report.data else {
        panic!("expected cell detail data");
    };
    assert_eq!(default_detail.requested_cell_id, None);
    assert_eq!(default_detail.resolved_cell_id, Some(1));

    let missing = sim
        .lod_view(&LodQuery::cell_detail(Some(CellId::new(99))))
        .unwrap();
    let LodData::CellDetail(missing) = missing.data else {
        panic!("expected cell detail data");
    };
    assert_eq!(missing.requested_cell_id, Some(99));
    assert_eq!(missing.resolved_cell_id, None);
    assert!(matches!(
        missing.cell,
        LodValue::Unavailable { reason } if reason == "cell not found at the reported tick"
    ));
}
