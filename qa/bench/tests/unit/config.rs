use super::*;

#[test]
fn auto_world_matches_headless_rule() {
    assert_eq!(auto_world_cells(1_000), 80);
    assert_eq!(auto_world_cells(10_000), 224);
    assert_eq!(auto_world_cells(1), 32);
}

#[test]
fn builtin_profiles_validate_and_match_schema_defaults() {
    for kind in BenchmarkKind::ALL {
        let config = build_sim_config(kind, DEFAULT_SEED, kind.default_ticks(), 16)
            .unwrap_or_else(|error| panic!("{}: {error}", kind.id()));
        assert_eq!(config.initial_cells, kind.cells());
        assert_eq!(config.max_cells, kind.max_cells());
        assert_eq!(config.world.chunk_size, 16);
        assert!(config.world.width_cells > 0);
        assert_eq!(config.world.width_cells, config.world.height_cells);
    }
    let p1k = build_sim_config(BenchmarkKind::P1k, 42, 10, 16).unwrap();
    assert_eq!(p1k.world.width_cells, 80);
    assert_eq!(p1k.cell.initial_energy_raw, energy_u_to_raw(4_096));
    let p10k = build_sim_config(BenchmarkKind::P10k, 42, 10, 16).unwrap();
    assert_eq!(p10k.world.width_cells, 224);
    assert_eq!(p10k.world.height_cells, 224);
    let e10k = build_sim_config(BenchmarkKind::E10k, 42, 10, 16).unwrap();
    assert_eq!(e10k.world.width_cells, E10K_WORLD_CELLS);
    assert_eq!(e10k.initial_spacing.raw(), E10K_SPACING_RAW);
    assert!(e10k.offspring.mutation_enabled);
    assert_eq!(e10k.offspring.mutation_rate_ppm, E10K_MUTATION_RATE_PPM);
    assert_eq!(e10k.light_uniform_raw, E10K_LIGHT_RAW);
    assert_eq!(e10k.nutrients_uniform_raw, E10K_NUTRIENTS_RAW);
}

#[test]
fn invalid_profiles_are_rejected() {
    assert!(BenchmarkKind::parse("P100K").is_none());
    assert!(BenchmarkKind::parse("P1K").is_some());
    assert!(build_sim_config(BenchmarkKind::P1k, 42, 0, 16).is_err());
    assert!(build_sim_config(BenchmarkKind::P1k, 42, 10, 0).is_err());
}
