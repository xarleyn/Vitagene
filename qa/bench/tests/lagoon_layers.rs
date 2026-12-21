//! VIT-221. Produce the inputs for vitagene-gpu/tests/lagoon_layers.rs.
//! The snapshot is local to target/ and is never a checkpoint or a replay.
#![forbid(unsafe_code)]
#![allow(dead_code)]

#[path = "../../../apps/headless/src/assets.rs"]
mod assets;
#[path = "../../../apps/headless/src/scenario_json.rs"]
mod scenario_json;
#[path = "../../../apps/headless/src/scenario_shared.rs"]
mod scenario_shared;

use assets::AssetResolver;
use scenario_shared::{apply_scenario, load_founders, parse_scenario_str, validate_scenario};
use std::{hint::black_box, path::Path, time::Instant};
use vitagene_render::field_overlay::plan_render_field_overlays;
use vitagene_render::{
    Camera, FieldRange, GLOW_PALETTE, RenderCell, RenderFieldLayer, ViewSize, WorldRect,
    WorldSnapshot, build_view_frame, normalize_absolute,
};
use vitagene_scheduler::{Ruleset, SimConfig, Simulation};
use vitagene_world::FieldChannel;

const SIDE: u32 = 512;
const WARMUP: usize = 30;
const SAMPLES: usize = 300;

fn snapshot(root: &Path) -> Simulation {
    let resolver = AssetResolver::new(None, None, None, root.to_owned());
    let loaded = resolver
        .load_scenario("scenarios/breathing_lagoon.json")
        .unwrap();
    let scenario = parse_scenario_str(&loaded.source).unwrap();
    validate_scenario(&scenario).unwrap();
    let mut config = SimConfig::default();
    apply_scenario(&mut config, &scenario);
    assert_eq!(config.ruleset, Ruleset::EcologyV4);
    // As in the CLI, resize before calculating the four shoals' coordinates.
    config.seed = 42;
    config.world.width_cells = SIDE;
    config.world.height_cells = SIDE;
    let founders = load_founders(
        &resolver,
        None,
        Some(&scenario),
        loaded.dir.as_deref(),
        &config,
    )
    .unwrap();
    let genomes: Vec<_> = founders
        .roster
        .iter()
        .map(|(_, source)| vitagene_genome::assemble(source).unwrap())
        .collect();
    let mut sim =
        Simulation::new_with_founders_at(config, &genomes, founders.positions.as_deref()).unwrap();
    sim.run_ticks(300).unwrap();
    assert!(sim.audit().balanced);
    sim
}

// Like the host's absolute field catalog and the desktop's FieldGrid, but
// directly from committed row-major fields. No wire queries in this probe.
fn layer(sim: &Simulation, channel: FieldChannel) -> RenderFieldLayer {
    let values = sim.world().fields().current(channel);
    let min = values.iter().map(|v| v.raw()).min().unwrap();
    let max = values.iter().map(|v| v.raw()).max().unwrap();
    assert!(min < max);
    let range = FieldRange::new(min, max);
    let index = channel.index() as u16;
    RenderFieldLayer {
        id: u32::from(index),
        field_id: index,
        channel: index,
        bounds: WorldRect::new(0.0, 0.0, SIDE as f32, SIDE as f32),
        width: SIDE as u16,
        height: SIDE as u16,
        values: values
            .iter()
            .map(|v| (normalize_absolute(v.raw(), range).unwrap() * 255.0).round() as u8)
            .collect(),
        opacity: 0.5,
        units: "q Q16.16".into(),
        range,
        tick: sim.tick().0,
        ..Default::default()
    }
}

// Same packed 20-byte instances as the existing viewport_cells_readback shader.
fn append_cells(sim: &Simulation, output: &mut Vec<u8>) {
    let mut scene = WorldSnapshot::new(sim.tick().0);
    scene.cells = sim
        .cells()
        .iter()
        .map(|cell| RenderCell {
            id: cell.id.0,
            x: cell.position.x.raw(),
            y: cell.position.y.raw(),
            radius: cell.radius.raw(),
            kind: cell.genome.0 as u16,
            ..Default::default()
        })
        .collect();
    let side = SIDE as f32;
    let frame = build_view_frame(
        &scene,
        &Camera::new(side / 2.0, side / 2.0, 1.0),
        ViewSize::new(side, side),
        &Default::default(),
    );
    assert_eq!(frame.cells.len(), scene.cells.len());
    let scale = 2.0 / side;
    for cell in &frame.cells {
        let radius = cell.screen_radius * scale;
        for value in [
            cell.screen_x * scale - 1.0,
            1.0 - cell.screen_y * scale,
            radius,
            radius,
        ] {
            output.extend_from_slice(&value.to_le_bytes());
        }
        let color = GLOW_PALETTE[usize::from(cell.palette)];
        output.extend_from_slice(&[color.r, color.g, color.b, 255]);
    }
}

#[test]
#[ignore = "VIT-221: generate the 512x512 gas overlay fixture before the hardware test"]
fn lagoon_layers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let sim = snapshot(&root);
    let layers =
        [FieldChannel::Oxygen, FieldChannel::CarbonDioxide].map(|channel| layer(&sim, channel));
    let raster = || {
        let plan = plan_render_field_overlays(&layers, sim.tick().0, layers.len());
        assert_eq!(plan.active.len(), layers.len());
        [plan.active[0].bgra8(), plan.active[1].bgra8()]
    };
    // Time only a full cache miss from normalized values to two BGRA8 images.
    let mut times = Vec::with_capacity(SAMPLES);
    for frame in 0..WARMUP + SAMPLES {
        let start = Instant::now();
        let images = black_box(raster());
        let elapsed = start.elapsed();
        if frame >= WARMUP {
            times.push(elapsed);
        }
        drop(images);
    }
    times.sort_unstable();
    let ms = |p: usize| times[(p * SAMPLES).div_ceil(100) - 1].as_secs_f64() * 1000.0;
    println!(
        "tick={} state_hash={} live={} raster_ms p50={:.3} p95={:.3} max={:.3}",
        sim.tick().0,
        sim.state_hash_hex(),
        sim.cells().len(),
        ms(50),
        ms(95),
        ms(100)
    );
    let mut data = sim.state_hash_hex().into_bytes();
    for pixels in raster() {
        data.extend_from_slice(&pixels);
    }
    append_cells(&sim, &mut data);
    let target = root.join("target");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("lagoon-layers-512.bgra"), data).unwrap();
}
