//! Observe the tissue through the same recipe and GeneVM as the desktop.
#![allow(dead_code)]

#[path = "../src/assets.rs"]
mod assets;
#[path = "../src/scenario_json.rs"]
mod scenario_json;
#[path = "../src/scenario_shared.rs"]
mod scenario_shared;

use assets::AssetResolver;
use scenario_shared::{apply_scenario, load_founders, parse_scenario_str, validate_scenario};
use std::collections::BTreeSet;
use std::path::PathBuf;
use vitagene_cell::DeathCause;
use vitagene_core::{CellId, Fx, Vec2};
use vitagene_genome::{ScanChannel, assemble};
use vitagene_protocol::{sim::FrameCellV1 as Flag, snapshot_v2::SchedulerStateV2};
use vitagene_scheduler::{HOST_WORLD_ID, SimConfig, Simulation};

const CENTER: CellId = CellId(13);
const TISSUE: u64 = 25;
const CORE: [u64; 9] = [7, 8, 9, 12, 13, 14, 17, 18, 19];

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets")
}

fn launch(root: PathBuf) -> Simulation {
    launch_with(root, |_| {})
}

fn launch_with(root: PathBuf, configure: impl FnOnce(&mut SimConfig)) -> Simulation {
    load_world(root, "scenarios/solar_corona.json", configure)
}

fn living() -> Simulation {
    load_world(repository(), "scenarios/living_corona.json", |_| {})
}

fn mending() -> Simulation {
    load_world(repository(), "scenarios/mending_corona.json", |_| {})
}

fn pulse() -> Simulation {
    load_world(repository(), "scenarios/pulse_corona.json", |_| {})
}

#[test]
fn pulse_feeds_the_wound_and_restores_mid_flow() {
    use vitagene_protocol::sim::SIM_TRANSFER_ENERGY;
    for victims in [RIM_LOSS, &CORE] {
        let mut sim = pulse();
        let sites = wound(&mut sim, victims);
        let gas = sim.gas_inventory().unwrap().closed_sums();
        let mut counts = [0u64; 7];
        let mut first = None;
        let mut resumed = None::<Simulation>;
        for _ in 0..600 {
            sim.step().unwrap();
            assert!(sim.audit().balanced);
            assert_eq!(gas, sim.gas_inventory().unwrap().closed_sums());
            if let Some(other) = &mut resumed {
                other.step().unwrap();
                assert_eq!(sim.state_hash(), other.state_hash());
            }
            for event in &sim.tick_capture().transfers {
                assert!(event.bond_id.is_some());
                counts[usize::from(event.substance)] += 1;
                if event.substance == SIM_TRANSFER_ENERGY && resumed.is_none() {
                    let mut other = restored_tissue(&sim);
                    other
                        .set_execution_runtime(
                            vitagene_scheduler::ExecutionRuntime::new(2, 8).unwrap(),
                        )
                        .unwrap();
                    resumed = Some(other);
                }
            }
            if first.is_none() && attached_replacements(&sim, &sites) == sites.len() {
                first = Some(sim.tick().get());
            }
        }
        let end = attached_replacements(&sim, &sites);
        println!(
            "pulse lost={victims:?} first={first:?} at_720={end} counts={counts:?} hash={}",
            sim.state_hash_hex()
        );
        assert_eq!(sim.counters().vm_faults, 0);
        assert!(resumed.is_some());
        assert!(counts[1..=3].iter().all(|count| *count > 0));
        assert_eq!(end, victims.len());
        let (closed, hash) = if victims == CORE {
            (
                426,
                "1fd5b7d8e0b2d0f9e650271bf2a3deeb5fcbdc5e3df1a269a97be8a40d2b9b64",
            )
        } else {
            (
                210,
                "2f5fd827ebdb6a73f25f981b33bcbb39f2b6c45c1bff4b2fc6eb8f99b60c8d5f",
            )
        };
        assert_eq!(first, Some(closed));
        assert_eq!(sim.state_hash_hex(), hash);
    }
}

#[test]
fn pulse_valves_change_the_outcome_of_a_deep_cut() {
    let mut outcomes = Vec::new();
    for (energy, matter) in [(true, true), (false, true), (true, false), (false, false)] {
        let mut sim = load_with_genomes(
            repository(),
            "scenarios/pulse_corona.json",
            |_| {},
            |src| {
                // Preserve both copy cost and VM fuel. R5 is scratch space.
                let mut src = src.to_owned();
                if !energy {
                    src = src.replace("TRANSFER R7, R6, 6", "LOAD R5, #0");
                }
                if !matter {
                    src = src
                        .replace("TRANSFER R9, R6, 2", "LOAD R5, #0")
                        .replace("TRANSFER R8, R6, 3", "LOAD R5, #0");
                }
                src
            },
        );
        let sites = wound(&mut sim, &CORE);
        let result = closure(&mut sim, &sites);
        println!("energy={energy} structure={matter} first_and_final={result:?}");
        outcomes.push(result);
    }
    assert_eq!(
        outcomes,
        [(Some(426), 9), (Some(600), 9), (Some(696), 9), (None, 7)]
    );
}

#[test]
fn pulse_survives_founder_turnover_and_reconnects() {
    let mut sim = pulse();
    let family = sim.cells().get(CENTER).unwrap().genome;
    let gas = sim.gas_inventory().unwrap().closed_sums();
    sim.run_ticks(3900).unwrap();
    let mut descendants = sim
        .cells()
        .iter()
        .filter(|c| c.genome == family && c.birth_tick.get() > 0);
    let first = descendants.next().unwrap();
    let component = sim.components().component_of(first.id).unwrap();
    let linked = 1 + descendants
        .filter(|c| sim.components().component_of(c.id) == Some(component))
        .count();
    assert!(linked >= TISSUE as usize);
    assert!(sim.audit().balanced);
    assert_eq!(gas, sim.gas_inventory().unwrap().closed_sums());
    assert_eq!(sim.counters().vm_faults, 0);
}

fn load_world(root: PathBuf, path: &str, configure: impl FnOnce(&mut SimConfig)) -> Simulation {
    load_with_genomes(root, path, configure, str::to_owned)
}

fn load_with_genomes(
    root: PathBuf,
    path: &str,
    configure: impl FnOnce(&mut SimConfig),
    edit: impl Fn(&str) -> String,
) -> Simulation {
    let resolver = AssetResolver::new(None, None, None, root);
    let loaded = resolver.load_scenario(path).unwrap();
    let file = parse_scenario_str(&loaded.source).unwrap();
    validate_scenario(&file).unwrap();
    let mut config = SimConfig::default();
    apply_scenario(&mut config, &file);
    configure(&mut config);
    let founders =
        load_founders(&resolver, None, Some(&file), loaded.dir.as_deref(), &config).unwrap();
    let genomes: Vec<_> = founders
        .roster
        .iter()
        .map(|(_, source)| assemble(&edit(source)).unwrap())
        .collect();
    Simulation::new_with_founders_at(config, &genomes, founders.positions.as_deref()).unwrap()
}

fn restored_tissue(sim: &Simulation) -> Simulation {
    let mut snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    assert!(
        !snapshot
            .scheduler
            .combat
            .as_ref()
            .unwrap()
            .tissue
            .is_empty()
    );
    let bytes = snapshot.scheduler.encode_payload().unwrap();
    snapshot.scheduler = SchedulerStateV2::decode_payload(&bytes).unwrap();
    let restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(restored.state_hash(), sim.state_hash());
    let tissue = &mut snapshot.scheduler.combat.as_mut().unwrap().tissue;
    tissue.push(tissue.last().unwrap().clone());
    assert!(snapshot.scheduler.encode_payload().is_err());
    assert!(Simulation::from_snapshot_v2(&snapshot).is_err());
    let tissue = &mut snapshot.scheduler.combat.as_mut().unwrap().tissue;
    tissue.pop();
    tissue.last_mut().unwrap().cell_id = u64::MAX;
    assert!(Simulation::from_snapshot_v2(&snapshot).is_err());
    restored
}

fn flags(sim: &Simulation, id: CellId) -> u16 {
    sim.snapshot_frame(1, HOST_WORLD_ID, vitagene_scheduler::HOST_BRANCH_ID, 0)
        .unwrap()
        .cells
        .into_iter()
        .find(|c| c.cell_id == id.raw())
        .unwrap()
        .visual_flags
}

fn covers(sim: &Simulation, id: CellId, site: Vec2) -> bool {
    let cell = sim.cells().get(id).unwrap();
    let d = sim.world().min_image_delta(cell.position, site);
    i128::from(d.x.raw()).pow(2) + i128::from(d.y.raw()).pow(2)
        <= i128::from(cell.radius.raw()).pow(2)
}

#[test]
fn living_corona_regrows_the_centre_rim_and_corner_and_reconnects() {
    for victim in [CENTER, CellId(3), CellId(1)] {
        let mut sim = living();
        sim.run_ticks(120).unwrap();
        let lost = sim.cells().get(victim).unwrap().clone();
        let neighbours: Vec<_> = lost
            .bond_slots
            .iter()
            .flatten()
            .map(|&id| sim.bonds().get(id).unwrap().other(victim).unwrap())
            .collect();
        sim.kill_cell(victim, DeathCause::UserCommand)
            .unwrap()
            .unwrap();
        assert!(neighbours.iter().all(|&id| {
            sim.sense_inputs(id).unwrap().scan_value(ScanChannel::Empty) == Fx::ONE.raw()
        }));
        assert_ne!(flags(&sim, neighbours[0]) & Flag::OPEN_GAP, 0);
        assert_eq!(flags(&sim, CellId(25)) & Flag::OPEN_GAP, 0);
        let mut resumed = restored_tissue(&sim);
        resumed.set_workers(2).unwrap();
        let mut fills = vec![];
        for _ in 0..160 {
            sim.step().unwrap();
            assert!(sim.audit().balanced);
            for d in &sim.tick_capture().divisions {
                let id = CellId(d.child_cell_id);
                if d.child_genome_id == lost.genome && covers(&sim, id, lost.position) {
                    assert!(neighbours.contains(&CellId(d.parent_cell_id)));
                    assert_ne!(flags(&sim, id) & Flag::REGROWN, 0);
                    fills.push((d.tick, id));
                }
            }
        }
        resumed.run_ticks(160).unwrap();
        assert_eq!(sim.state_hash(), resumed.state_hash());
        assert_eq!(fills.len(), 1);
        let (tick, id) = fills[0];
        let bonds = sim
            .cells()
            .get(id)
            .unwrap()
            .bond_slots
            .iter()
            .flatten()
            .count();
        println!("lost={victim:?} tick=120 replacement={id:?} born={tick} bonds_at_280={bonds}");
        assert!(bonds >= 2 && covers(&sim, id, lost.position));
        assert_eq!(
            sim.components().component_of(id),
            sim.components().component_of(CellId(8))
        );
        assert!(
            neighbours.iter().all(|&id| sim
                .sense_inputs(id)
                .unwrap()
                .scan_value(ScanChannel::Empty)
                == 0)
        );
    }
}

#[test]
fn vacancy_without_a_genetic_response_does_not_spawn_a_replacement() {
    let mut sim = load_with_genomes(
        repository(),
        "scenarios/living_corona.json",
        |_| {},
        |source| source.replace("SCAN EMPTY -> R11", "LOAD R11, #0"),
    );
    sim.run_ticks(120).unwrap();
    let site = sim.cells().get(CENTER).unwrap().position;
    sim.kill_cell(CENTER, DeathCause::UserCommand)
        .unwrap()
        .unwrap();
    sim.run_ticks(160).unwrap();
    assert!(sim.cells().iter().all(|cell| !covers(&sim, cell.id, site)));
    assert_ne!(flags(&sim, CellId(8)) & Flag::OPEN_GAP, 0);
    assert!(sim.audit().balanced);
}

#[test]
fn living_corona_replaces_a_worn_out_founder_without_intervention() {
    let mut sim = living();
    let family = sim.cells().get(CENTER).unwrap().genome;
    let mut losses = Vec::new();
    let mut replacements = Vec::new();
    for _ in 0..3600 {
        sim.step().unwrap();
        assert!(sim.audit().balanced);
        for d in &sim.tick_capture().deaths {
            if d.genome_id == family
                && d.cell_id <= TISSUE
                && d.cause == DeathCause::MaintenanceUnpaid
                && sim.config().ruleset.maintenance_at(1, d.tick) > 1
            {
                losses.push((
                    d.cell_id,
                    d.tick,
                    Vec2::new(Fx::from_raw(d.x_q16_16), Fx::from_raw(d.y_q16_16)),
                ));
            }
        }
        for d in &sim.tick_capture().divisions {
            let id = CellId(d.child_cell_id);
            if d.child_genome_id == family
                && flags(&sim, id) & Flag::REGROWN != 0
                && let Some(&(lost, tick, site)) = losses
                    .iter()
                    .rev()
                    .find(|&&(_, _, site)| covers(&sim, id, site))
            {
                println!(
                    "aged={lost} death={tick} regrown={} child={id:?} parent={}",
                    d.tick, d.parent_cell_id
                );
                replacements.push((id, site));
            }
        }
        if replacements.iter().any(|&(id, site)| {
            sim.cells()
                .get(id)
                .is_some_and(|c| c.bond_slots.iter().any(Option::is_some) && covers(&sim, id, site))
        }) {
            println!("connected_at={}", sim.tick().get());
            assert_eq!(sim.tick().get(), 2784);
            assert_eq!(
                sim.state_hash_hex(),
                "573c7b5dc3403fcac86c05327b7028e6e3a69f6719a7d72ca1d9340158a10b6d"
            );
            return;
        }
    }
    panic!("no wound from a worn-out founder was covered and reattached");
}

#[test]
fn living_corona_broadcasts_impact_and_neighbours_pay_for_protection() {
    let mut sim = living();
    let mut hits = BTreeSet::new();
    let mut broadcasters = BTreeSet::new();
    let mut listeners = BTreeSet::new();
    let mut resumed: Option<Simulation> = None;
    for t in 1..=120 {
        sim.step().unwrap();
        if let Some(other) = &mut resumed {
            other.step().unwrap();
            assert_eq!(sim.state_hash(), other.state_hash());
        }
        for h in &sim.tick_capture().contacts {
            if h.target.raw() <= TISSUE && h.damage_raw == 0 && h.mitigated_raw > 0 {
                assert_eq!(
                    (h.energy_received_raw, h.biomass_raw, h.membrane_raw),
                    (0, 0, 0)
                );
                assert_eq!(
                    sim.sense_inputs(h.target).unwrap().received_signal(15),
                    Fx::ONE.raw()
                );
                hits.insert(h.target);
                if resumed.is_none() {
                    resumed = Some(restored_tissue(&sim));
                }
            }
        }
        for pulse in &sim.tick_capture().signal_emits {
            assert_ne!(flags(&sim, pulse.cell_id) & Flag::ALARM, 0);
            broadcasters.insert(pulse.cell_id);
        }
        for brace in &sim.tick_capture().reinforcements {
            if t > 6
                && !broadcasters.is_empty()
                && !hits.contains(&brace.cell_id)
                && brace.energy_spent_raw > 0
            {
                listeners.insert(brace.cell_id);
            }
        }
        assert!(sim.audit().balanced);
    }
    println!(
        "shielded={hits:?} emitters={broadcasters:?} listeners={listeners:?} emits={} mitigation={}",
        sim.counters().emits,
        sim.counters().damage_mitigated_raw
    );
    assert!(!hits.is_disjoint(&broadcasters) && !listeners.is_empty());
    assert!(
        sim.counters().emit_energy_spent_raw > 0 && sim.counters().reinforce_energy_spent_raw > 0
    );
    assert_eq!(sim.bonds().len(), 40);
}

fn rim(id: CellId) -> bool {
    id.raw() <= TISSUE && !CORE.contains(&id.raw())
}

const CUT: u64 = 120;
const RIM_LOSS: &[u64] = &[2, 3, 4];

fn wound(sim: &mut Simulation, victims: &[u64]) -> Vec<Vec2> {
    sim.run_ticks(CUT).unwrap();
    assert_eq!(sim.bonds().len(), 40);
    let mut sites = vec![];
    for &id in victims {
        sites.push(sim.cells().get(CellId(id)).unwrap().position);
        sim.kill_cell(CellId(id), DeathCause::UserCommand)
            .unwrap()
            .unwrap();
    }
    assert!(sim.audit().balanced);
    sites
}

fn attached_replacements(sim: &Simulation, sites: &[Vec2]) -> usize {
    let anchor = sim.cells().get(CellId(1)).unwrap();
    let original = sim.components().component_of(anchor.id).unwrap();
    let mut counted = BTreeSet::new();
    sites
        .iter()
        .filter(|&&site| {
            sim.cells().iter().any(|c| {
                c.birth_tick.get() > CUT
                    && c.genome == anchor.genome
                    && c.bond_slots.iter().any(Option::is_some)
                    && covers(sim, c.id, site)
                    && sim.components().component_of(c.id) == Some(original)
                    && counted.insert(c.id)
            })
        })
        .count()
}

fn closure(sim: &mut Simulation, sites: &[Vec2]) -> (Option<u64>, usize) {
    let gas = sim.gas_inventory().unwrap().closed_sums();
    let mut first = None;
    for _ in 0..600 {
        sim.step().unwrap();
        assert!(sim.audit().balanced);
        assert_eq!(gas, sim.gas_inventory().unwrap().closed_sums());
        if first.is_none() && attached_replacements(sim, sites) == sites.len() {
            first = Some(sim.tick().get());
        }
    }
    assert_eq!(sim.counters().vm_faults, 0);
    (first, attached_replacements(sim, sites))
}

#[test]
fn multi_site_repair_grows_inward_even_when_the_last_victim_loses_all_bonds() {
    for victims in [
        &[12, 13, 14][..],
        &[7, 8, 12, 13],
        RIM_LOSS,
        &[8, 12, 13, 14, 18],
        &[8, 12, 14, 18, 13],
        &CORE,
        &[7, 8, 9, 12, 14, 17, 18, 19, 13],
    ] {
        let mut sim = mending();
        let sites = wound(&mut sim, victims);
        let (first, end) = closure(&mut sim, &sites);
        println!("lost={victims:?} closed={first:?} at_720={end}");
        assert!(first.is_some(), "{victims:?}");
        if victims == CORE {
            assert_eq!(end, CORE.len());
        }
    }
}

fn control(cinch: bool, supply: bool) -> Simulation {
    load_with_genomes(
        repository(),
        "scenarios/mending_corona.json",
        |_| {},
        |src| {
            let mut text = src.to_owned();
            if !cinch {
                text = text.replace("MOVE R11, R5", "ADD R11, R11, R10");
            }
            if !supply {
                text = text
                    .replace("TRANSFER R0, R5, 2", "ADD R11, R11, R10")
                    .replace("TRANSFER R0, R5, 3", "ADD R11, R11, R10");
            }
            text
        },
    )
}

#[test]
fn both_repair_genes_contribute_to_closing_the_deep_cut() {
    let mut times = Vec::new();
    for (name, mut sim) in [
        ("G27", living()),
        ("G28", mending()),
        ("no cinch", control(false, true)),
        ("no supply", control(true, false)),
        ("neither", control(false, false)),
    ] {
        let sites = wound(&mut sim, &CORE);
        let (first, end) = closure(&mut sim, &sites);
        println!(
            "{name} closed={first:?} at_720={end} hash={}",
            sim.state_hash_hex()
        );
        times.push(first);
        if name == "G28" {
            assert_eq!(end, CORE.len());
            assert_eq!(
                sim.state_hash_hex(),
                "ae7ea92817ea83dbc9f9220b4d5569009554404faf8b6493efc0e066b85b48ae"
            );
        }
    }
    assert_eq!(times, [None, Some(506), Some(602), Some(698), None]);
}

#[test]
fn supply_request_is_local_to_two_bonds_and_the_edge_keeps_its_stock() {
    let mut sim = mending();
    let sites = wound(&mut sim, RIM_LOSS);
    // Middle column, from the lip to the undamaged opposite rim.
    let demand = |id| sim.sense_inputs(CellId(id)).unwrap().received_signal(12);
    assert_eq!(demand(8), 0);
    assert_eq!(demand(13), Fx::ONE.raw());
    assert_eq!(demand(18), Fx::HALF.raw());
    assert_eq!(demand(23), 0);
    let lip = sim.cells().get(CellId(8)).unwrap();
    let inputs = sim.sense_inputs(lip.id).unwrap();
    assert_eq!(inputs.received_signal(11), lip.free_membrane_raw());
    assert_eq!(
        inputs.received_signal(13),
        sim.world()
            .min_image_delta(lip.position, sites[1])
            .length()
            .raw()
    );
    assert_eq!(sim.sense_inputs(CENTER).unwrap().received_signal(13), 0);
}

#[test]
fn the_centre_supplies_both_materials_through_a_relay_and_lips_contract() {
    let mut spans = Vec::new();
    for (cinch, supply) in [(true, true), (false, true), (true, false)] {
        let mut sim = control(cinch, supply);
        let sites = wound(&mut sim, RIM_LOSS);
        let mut routed = BTreeSet::new();
        let mut transfers = 0;
        let mut from_centre = [0; 2];
        let mut arrived = [0; 2];
        let mut moves = 0;
        for _ in 0..48 {
            sim.step().unwrap();
            for tr in &sim.tick_capture().transfers {
                if matches!(tr.substance, 2 | 3) {
                    transfers += 1;
                    assert!(tr.bond_id.is_some());
                    let ix = (tr.substance - 2) as usize;
                    if tr.source == CENTER && flags(&sim, tr.target) & Flag::OPEN_GAP != 0 {
                        from_centre[ix] += 1;
                    }
                    if CORE.contains(&tr.source.raw())
                        && flags(&sim, tr.target) & Flag::OPEN_GAP == 0
                    {
                        routed.insert((tr.target, ix));
                    }
                    if routed.contains(&(tr.source, ix))
                        && flags(&sim, tr.target) & Flag::OPEN_GAP != 0
                    {
                        arrived[ix] += 1;
                    }
                }
            }
            assert!(sim.audit().balanced);
        }
        for &id in &[1, 5, 7, 8, 9] {
            moves += sim.career(CellId(id)).unwrap().counts.movement_raw;
        }
        let edge = sim.cells().get(CellId(8)).unwrap();
        let span = sim
            .world()
            .min_image_delta(edge.position, sites[1])
            .length()
            .raw();
        println!(
            "cinch={cinch} supply={supply} transfers={transfers} from13={from_centre:?} relay={arrived:?} cost={moves} span={span}"
        );
        assert_eq!(moves > 0, cinch);
        assert_eq!(transfers > 0, supply);
        if supply {
            assert!(from_centre.iter().all(|&count| count > 0));
            assert!(arrived.iter().all(|&count| count > 0));
        }
        spans.push(span);
    }
    assert!(spans[0] < spans[1]);
}

#[test]
fn multi_wound_queue_round_trips_and_replays_every_tick() {
    let mut sim = mending();
    wound(&mut sim, &CORE);
    let mut snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let bytes = snapshot.scheduler.encode_payload().unwrap();
    assert!(bytes.windows(4).any(|tag| tag == b"TIS2"));
    let queue = &mut snapshot
        .scheduler
        .combat
        .as_mut()
        .unwrap()
        .tissue
        .iter_mut()
        .find(|t| !t.pending.is_empty())
        .unwrap()
        .pending;
    queue.push(queue[0]);
    assert!(snapshot.scheduler.encode_payload().is_err());
    assert!(Simulation::from_snapshot_v2(&snapshot).is_err());
    snapshot.scheduler = SchedulerStateV2::decode_payload(&bytes).unwrap();
    check_portable_demo(sim, snapshot, "mending-corona", "VITAGENE_WOUND_DEMO_DIR");
}

#[test]
fn pulse_demo_round_trips_and_replays_every_tick() {
    let mut sim = pulse();
    wound(&mut sim, RIM_LOSS);
    let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    check_portable_demo(sim, snapshot, "pulse-corona", "VITAGENE_PULSE_DEMO_DIR");
}

fn check_portable_demo(
    mut sim: Simulation,
    snapshot: vitagene_protocol::WorldSnapshotV2,
    name: &str,
    output_var: &str,
) {
    use vitagene_persistence::{CommitRequest, VgsImportOptions, WorldRepository};
    use vitagene_scheduler::HOST_BRANCH_ID;
    let tmp = tempfile::tempdir().unwrap();
    let src = WorldRepository::open(tmp.path().join("source")).unwrap();
    let id = src
        .commit_snapshot_v2(
            &snapshot,
            CommitRequest::manual(
                HOST_BRANCH_ID,
                None,
                concat!("vitagene-headless/", env!("CARGO_PKG_VERSION")),
            )
            .with_created_at_unix(0)
            .with_branch_name(name),
        )
        .unwrap();
    let filename = format!("{name}-{CUT}.vgs");
    let path = tmp.path().join(&filename);
    src.export_vgs_v2(&[id], &path).unwrap();
    let dest = WorldRepository::open(tmp.path().join("restore")).unwrap();
    dest.import_vgs(&path, &VgsImportOptions::default())
        .unwrap();
    let mut restored = Simulation::from_snapshot_v2(&dest.load_checkpoint_v2(id).unwrap()).unwrap();
    restored.set_workers(2).unwrap();
    assert_eq!(sim.state_hash(), restored.state_hash());
    for _ in 0..600 {
        sim.step().unwrap();
        restored.step().unwrap();
        assert_eq!(
            sim.state_hash(),
            restored.state_hash(),
            "tick {}",
            sim.tick().get()
        );
    }
    if let Some(dir) = std::env::var_os(output_var) {
        let output = PathBuf::from(dir);
        std::fs::create_dir_all(&output).unwrap();
        let target = output.join(&filename);
        assert!(!target.exists(), "refusing to overwrite an existing demo");
        std::fs::copy(path, target).unwrap();
    }
}

#[test]
fn clones_weave_feed_recycle_and_share_the_night_reserve() {
    let mut sim = launch(repository());
    let family = sim.cells().get(CENTER).unwrap().genome;
    let gas = sim.gas_inventory().unwrap().closed_sums();
    let cycle = sim.config().light_cycle.unwrap();
    assert_eq!(sim.config().initial_detritus_raw_per_cell, 0);
    assert_eq!(sim.config().initial_fuel_raw_per_cell, 0);
    assert_eq!(sim.bonds().len(), 0);
    for cell in sim.cells().iter() {
        assert_eq!(cell.genome == family, cell.id.raw() <= TISSUE);
    }

    let mut first_join = None;
    let mut first_kill = None;
    let mut hunters = BTreeSet::new();
    let mut scavengers = BTreeSet::new();
    let mut producers = BTreeSet::new();
    let mut recipients = BTreeSet::new();
    let mut respired = BTreeSet::new();
    let mut fuel_out = 0;
    let mut waste_in = 0;
    let mut nutrients_in = 0;
    let mut night_out = 0;
    let mut peak = 0;
    let mut dawn = 0;
    for t in 1..=2 * cycle.period_ticks {
        sim.step().unwrap();
        let dark = cycle.level_raw_at(sim.tick()) == 0;
        let center = sim.cells().get(CENTER).unwrap();
        if t < cycle.on_ticks {
            peak = peak.max(center.f_raw);
        }
        if t == cycle.period_ticks - 1 {
            dawn = center.f_raw;
        }
        let organism = sim.components().component_of(CENTER).unwrap();
        if sim.components().component_size(organism) == Some(TISSUE as usize) {
            first_join.get_or_insert(t);
        }
        if first_join.is_some() {
            for id in 1..=TISSUE {
                assert_eq!(
                    sim.components().component_of(CellId(id)),
                    Some(organism),
                    "tick {t}"
                );
            }
        }
        for contact in &sim.tick_capture().contacts {
            assert!(first_join.is_some());
            assert!(rim(contact.source));
            assert_ne!(
                sim.career(contact.target).unwrap().genome,
                sim.career(CENTER).unwrap().genome
            );
            if contact.energy_received_raw > 0 {
                hunters.insert(contact.source);
            }
            if contact.ruptured {
                first_kill.get_or_insert(t);
            }
        }
        for tr in &sim.tick_capture().transfers {
            assert!(tr.bond_id.is_some());
            assert_eq!(sim.cells().get(tr.target).unwrap().genome, family);
            if CORE.contains(&tr.source.raw()) && rim(tr.target) && tr.substance == 1 {
                fuel_out += tr.amount_raw;
                recipients.insert(tr.target);
            }
            if tr.source == CENTER && dark && t < cycle.period_ticks && tr.substance == 1 {
                night_out += tr.amount_raw;
            }
            if rim(tr.source) && CORE.contains(&tr.target.raw()) {
                match tr.substance {
                    0 => nutrients_in += tr.amount_raw,
                    4 => waste_in += tr.amount_raw,
                    _ => {}
                }
            }
        }
        for flow in &sim.gas_activity().flows {
            let Some(id) = flow.cell_id else { continue };
            if flow.amount_raw == 0 {
                continue;
            }
            match flow.reaction_id {
                0 if CORE.contains(&id.raw()) && !dark => {
                    producers.insert(id);
                }
                1 if recipients.contains(&id) => {
                    respired.insert(id);
                }
                2 if rim(id) && sim.career(id).unwrap().counts.absorptions > 0 => {
                    assert!(first_kill.is_some_and(|k| k < t));
                    scavengers.insert(id);
                }
                _ => {}
            }
        }
        assert!(sim.audit().balanced);
        assert_eq!(sim.gas_inventory().unwrap().closed_sums(), gas);
    }
    let q = Fx::ONE.raw() as u64;
    println!(
        "join={first_join:?} kill={first_kill:?} hunters={hunters:?} scavengers={scavengers:?} respired={respired:?} peak={} dawn={} night={} F={} D={} N={}",
        peak / Fx::ONE.raw(),
        dawn / Fx::ONE.raw(),
        night_out / q,
        fuel_out / q,
        waste_in / q,
        nutrients_in / q
    );
    assert_eq!(producers.len(), CORE.len());
    assert!(peak > dawn && night_out > 0);
    assert!(hunters.len() >= 4 && scavengers.len() >= 2);
    assert!(!hunters.is_disjoint(&scavengers));
    assert!(fuel_out > 0 && waste_in > 0 && nutrients_in > 0);
    assert!(respired.len() >= 4);
    assert_eq!(sim.counters().vm_faults, 0);
}

#[test]
fn supplied_rim_needs_less_backup_photosynthesis() {
    let mut supplied = launch(repository());
    // Keep the same bonds, positions, instructions and execution costs.
    // Make the additional action fee unaffordable for all donors in the control.
    let mut isolated = launch_with(repository(), |config| {
        config.mechanics.transfer_cost_raw = i32::MAX;
    });
    let mut photosynthesis = [0; 2];
    for (world, total) in [&mut supplied, &mut isolated]
        .into_iter()
        .zip(&mut photosynthesis)
    {
        for _ in 0..world.config().light_cycle.unwrap().on_ticks {
            world.step().unwrap();
            *total += world
                .gas_activity()
                .flows
                .iter()
                .filter(|flow| {
                    flow.cell_id.is_some_and(rim) && flow.reaction_id == 0 && flow.amount_raw > 0
                })
                .count();
        }
        assert!(world.audit().balanced);
        assert!((1..=TISSUE).all(|id| world.cells().get(CellId(id)).is_some()));
    }
    assert!(supplied.counters().transfers > 0);
    assert_eq!(isolated.counters().transfers, 0);
    let [connected, control] = photosynthesis;
    println!("rim light reactions with transfers={connected} without transfers={control}");
    assert!(connected < control);
}

#[test]
fn packaged_tissue_resumes_during_the_first_night_and_grows_as_one() {
    let empty = tempfile::tempdir().unwrap();
    let mut disk = launch(repository());
    let mut packaged = launch(empty.path().to_owned());
    assert_eq!(disk.genesis_digest(), packaged.genesis_digest());
    let cycle = disk.config().light_cycle.unwrap();
    let night = cycle.on_ticks + 1;
    disk.run_ticks(night).unwrap();
    packaged.set_workers(2).unwrap();
    packaged.run_ticks(night).unwrap();
    assert_eq!(disk.state_hash(), packaged.state_hash());
    let snapshot = packaged.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    let mut restored = Simulation::from_snapshot_v2(&snapshot).unwrap();
    restored.set_workers(2).unwrap();
    let remaining = 6 * cycle.period_ticks - night;
    disk.run_ticks(remaining).unwrap();
    restored.run_ticks(remaining).unwrap();
    assert_eq!(disk.state_hash(), restored.state_hash());
    assert_eq!(disk.components().component_count(), 1);
    assert!(disk.cells().len() > TISSUE as usize);
    assert!(disk.cells().iter().any(|c| c.birth_depth > 0));
    assert!(disk.audit().balanced && restored.audit().balanced);
}

#[test]
fn the_same_cell_switches_from_storage_to_defence_after_losing_neighbours() {
    let mut sim = launch(repository());
    sim.run_ticks(120).unwrap();
    let genome = sim.cells().get(CENTER).unwrap().genome;
    assert!(sim.cells().get(CENTER).unwrap().f_raw > 0);
    assert_eq!(sim.career(CENTER).unwrap().counts.attack_attempts, 0);
    // Expose the centre by removing two rows of its neighbours.
    for id in 1..=10 {
        sim.kill_cell(CellId(id), DeathCause::UserCommand)
            .unwrap()
            .unwrap();
    }
    sim.run_ticks(6).unwrap();
    assert_eq!(sim.cells().get(CENTER).unwrap().genome, genome);
    assert!(sim.career(CENTER).unwrap().counts.attack_attempts > 0);
    assert!(sim.audit().balanced);
}

#[test]
fn one_founder_can_build_connected_tissue_without_a_template() {
    let config = SimConfig {
        initial_cells: 1,
        ..SimConfig::default()
    };
    let mut sim = Simulation::from_asm(
        config,
        include_str!("../../../assets/genomes/reference/g26_corona.asm"),
    )
    .unwrap();
    sim.run_ticks(1800).unwrap();
    assert!(sim.cells().len() >= 5);
    assert_eq!(sim.components().component_count(), 1);
    assert!(sim.audit().balanced);
}
