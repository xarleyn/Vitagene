use super::*;

pub(super) fn validate_config(
    cfg_v1: &crate::dto::WorldConfigV1,
    cfg: &WorldConfigV2,
    push: &mut impl FnMut(&str, String),
) -> (u32, u32) {
    // Overlapping fields must agree with v1; v2-only fields come from policy.
    macro_rules! require_eq {
        ($field:expr, $a:expr, $b:expr) => {
            if ($a) != ($b) {
                push(
                    $field,
                    format!(
                        "target v2 config value {:?} conflicts with v1 value {:?}",
                        $b, $a
                    ),
                );
            }
        };
    }
    require_eq!("world_config.world_id", cfg_v1.world_id, cfg.world_id);
    require_eq!(
        "world_config.isa_version",
        cfg_v1.isa_version,
        cfg.isa_version
    );
    require_eq!(
        "world_config.ruleset_version",
        cfg_v1.ruleset_version,
        cfg.ruleset_version
    );
    require_eq!(
        "world_config.ruleset_hash",
        cfg_v1.ruleset_hash,
        cfg.ruleset_hash
    );
    require_eq!(
        "world_config.determinism_profile",
        &cfg_v1.determinism_profile,
        &cfg.determinism_profile
    );
    require_eq!("world_config.seed", cfg_v1.seed, cfg.seed);
    require_eq!(
        "world_config.geometry.chunk_size",
        u32::from(cfg_v1.chunk_size),
        cfg.geometry.chunk_size
    );
    require_eq!(
        "world_config.geometry.boundary_toroidal",
        cfg_v1.topology == TopologyV1::Toroidal,
        cfg.geometry.boundary_toroidal
    );
    require_eq!(
        "world_config.cadence.base_hz",
        u32::from(cfg_v1.tick_rate_hz),
        cfg.cadence.base_hz
    );
    require_eq!(
        "world_config.physics.tick_hz",
        u32::from(cfg_v1.tick_rate_hz),
        cfg.physics.tick_hz
    );

    let width_cells = u64::from(cfg_v1.width_chunks).checked_mul(u64::from(cfg_v1.chunk_size));
    let height_cells = u64::from(cfg_v1.height_chunks).checked_mul(u64::from(cfg_v1.chunk_size));
    let (width_cells_u32, height_cells_u32) = match (width_cells, height_cells) {
        (Some(w), Some(h)) if w <= u64::from(u32::MAX) && h <= u64::from(u32::MAX) => {
            (w as u32, h as u32)
        }
        _ => {
            push(
                "world_config.geometry",
                "width_chunks * chunk_size or height_chunks * chunk_size overflows u32".to_owned(),
            );
            (cfg.geometry.width_cells, cfg.geometry.height_cells)
        }
    };
    require_eq!(
        "world_config.geometry.width_cells",
        width_cells_u32,
        cfg.geometry.width_cells
    );
    require_eq!(
        "world_config.geometry.height_cells",
        height_cells_u32,
        cfg.geometry.height_cells
    );
    if !cfg_v1.scenario_id.is_empty() {
        push(
            "world_config.scenario_id",
            "v1 scenario_id has no v2 world-config field; refusing to drop it".to_owned(),
        );
    }
    if cfg.chemistry.diffusion_rates_raw.len() != V2_FIELD_CHANNEL_COUNT
        || cfg.chemistry.decay_rates_raw.len() != V2_FIELD_CHANNEL_COUNT
        || cfg.vm.costs.len() != V2_VM_COST_COUNT
    {
        push(
            "policy.target_config",
            "target v2 chemistry/vm cost vectors have wrong channel/opcode counts".to_owned(),
        );
    }
    (width_cells_u32, height_cells_u32)
}
