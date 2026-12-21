//! Opt-in paired experiment. The only input is a verified, local VGS export.
use super::*;
use crate::intervention::AppliedInterventionOutcome;
use std::path::Path;
use vitagene_cell::units::{q_raw, u_raw};
use vitagene_persistence::{CommitRequest, WorldRepository, read_vgs_file};
use vitagene_protocol::sim_v2::{
    InjectGenomeProposalV1, InterventionKindV1, SelectionOriginV1, SpawnPlacementV1,
};
use vitagene_protocol::{WorldSnapshotV2, dto::GenomeV1};

const START: u64 = 37_384;
const PAUSED: &str = "398e5cf4838da853bf11f7862d3a49942acd7977f33e0ad51a67e46aabfb6ea4";
const DAY: u64 = 300;
const DAYS: u64 = 32;
const QUANTUM: f64 = Q_RAW as f64;

fn restore(file: &Path) -> Simulation {
    let archive = read_vgs_file(file, &Default::default()).unwrap();
    let roots = archive.root_manifests().unwrap();
    let manifest = roots
        .iter()
        .filter(|m| m.tick <= START)
        .max_by_key(|m| m.tick)
        .unwrap();
    let mut payloads = BTreeMap::new();
    for desc in &manifest.sections {
        if desc.object_kind().is_ok()
            && let Some(obj) = archive.object(&desc.object_digest)
        {
            payloads.insert((desc.kind, desc.logical_key.clone()), obj.payload.clone());
        }
    }
    let snapshot = WorldSnapshotV2::from_manifest_sections(manifest, &payloads).unwrap();
    let mut sim = Simulation::from_snapshot_v2(&snapshot).unwrap();
    assert_eq!(sim.config().ruleset, Ruleset::EcologyV8);
    sim.run_ticks(START - manifest.tick).unwrap();
    assert_eq!(sim.state_hash_hex(), PAUSED);
    sim
}

fn export(sim: &Simulation, file: &Path) {
    assert!(!file.exists());
    let snapshot = sim.to_snapshot_v2_complete(HOST_WORLD_ID).unwrap();
    assert_eq!(
        Simulation::from_snapshot_v2(&snapshot)
            .unwrap()
            .state_hash(),
        sim.state_hash()
    );
    let dir = tempfile::tempdir().unwrap();
    let repo = WorldRepository::open(dir.path()).unwrap();
    let req = CommitRequest::manual(crate::HOST_BRANCH_ID, None, "toxin-trial")
        .with_branch_name("trial")
        .with_created_at_unix(0);
    let id = repo.commit_snapshot_v2(&snapshot, req).unwrap();
    repo.export_vgs_v2(&[id], file).unwrap();
    read_vgs_file(file, &Default::default()).unwrap();
}

fn seed(sim: &mut Simulation, source: &str) -> BTreeSet<u64> {
    let bytes = assemble(source).unwrap().encode().unwrap();
    let genome = GenomeV1::new(u32::from(vitagene_genome::ISA_VERSION), bytes);
    let mut ids = BTreeSet::new();
    for y in (12..96).step_by(24) {
        for x in (6..96).step_by(12) {
            let pos = (y - 12..y + 12)
                .flat_map(|j| (x - 6..x + 6).map(move |i| (i, j)))
                .filter_map(|(i, j)| {
                    sim.world()
                        .cell_center(i, j)
                        .map(|p| (i.abs_diff(x).pow(2) + j.abs_diff(y).pow(2), p))
                })
                .filter(|(_, p)| !sim.is_reef(*p))
                .min_by_key(|(r, _)| *r)
                .expect("open water in sector")
                .1;
            let kind = InterventionKindV1::InjectGenome(InjectGenomeProposalV1 {
                genome: genome.clone(),
                placement: SpawnPlacementV1 {
                    x_q16_16: pos.x.raw(),
                    y_q16_16: pos.y.raw(),
                    orientation_q16_16: 0,
                },
                initial_matter_raw: q_raw(12) as u64,
                initial_energy_raw: u_raw(1088) as u64,
                selection_origin: SelectionOriginV1::UserDirected,
            });
            let AppliedInterventionOutcome::InjectedGenome { cell_id, .. } =
                sim.apply_intervention(&kind).unwrap().outcome
            else {
                panic!()
            };
            ids.insert(cell_id);
        }
    }
    ids
}

#[derive(Default)]
struct DayStats {
    toxins: i64,
    intake: i64,
    oxidized: i64,
    deaths: u64,
    poisoned: u64,
    native_poisoned: u64,
    born: u64,
    family_born: u64,
    shield: u64,
    converted: BTreeSet<u64>,
    family_shield: u64,
    wakes: u64,
}

#[test]
#[ignore = "requires VITAGENE_TRIAL_VGS and an unused VITAGENE_TRIAL_DIR"]
fn paired_straits() {
    let file = std::env::var("VITAGENE_TRIAL_VGS").unwrap();
    let out = std::path::PathBuf::from(std::env::var("VITAGENE_TRIAL_DIR").unwrap());
    let mode = std::env::var("VITAGENE_TRIAL_MODE").unwrap();
    let days = std::env::var("VITAGENE_TRIAL_DAYS")
        .map_or(DAYS, |value| value.parse::<u64>().expect("integer days"));
    assert!((1..=4 * DAYS).contains(&days));
    let mut sim = restore(Path::new(&file));
    std::fs::create_dir(&out).unwrap();
    if mode == "source" {
        export(&sim, &out.join("paused.vgs"));
        return;
    }
    if mode != "legacy" {
        sim.config.set_ruleset_profile(Ruleset::EcologyV12);
        sim.config.validate().unwrap();
        sim.catalog = sim.config.ruleset.reaction_catalog();
    }
    let mut descendants = match mode.as_str() {
        "legacy" | "control" => BTreeSet::new(),
        "placebo" => seed(
            &mut sim,
            &BLOOM
                .replace("ABSORB 5, R0", "LOAD R14, #0")
                .replace("CONVERT R0, 5, 0", "LOAD R14, #0"),
        ),
        "bloom" => seed(&mut sim, BLOOM),
        _ => panic!("unknown trial arm"),
    };
    assert!(sim.audit().balanced);
    export(&sim, &out.join("start.vgs"));
    let mut d = DayStats::default();
    let mut asleep = BTreeSet::new();
    println!(
        "START {mode} {} {}",
        sim.cells().len(),
        sim.state_hash_hex()
    );
    println!(
        "tick,cells,residents,family,water,internal,absorbed,converted,oxidized,workers,resting,shield,born,family_born,deaths,poisoned,resident_poisoned,family_shield,wakes"
    );
    for elapsed in 1..=DAY * days {
        sim.step().unwrap();
        let cap = sim.tick_capture();
        d.family_shield += cap
            .reinforcements
            .iter()
            .filter(|action| descendants.contains(&action.cell_id.raw()))
            .count() as u64;
        for div in &cap.divisions {
            d.born += 1;
            if descendants.contains(&div.parent_cell_id) {
                descendants.insert(div.child_cell_id);
                d.family_born += 1;
            }
        }
        for death in &cap.deaths {
            d.deaths += 1;
            if death.cause == vitagene_cell::DeathCause::ToxinDamage {
                d.poisoned += 1;
                d.native_poisoned += u64::from(!descendants.contains(&death.cell_id));
            }
            descendants.remove(&death.cell_id);
            asleep.remove(&death.cell_id);
        }
        if sim
            .config
            .cadence
            .is_due(sim.tick(), sim.config.cadence.genevm_hz)
        {
            for &id in &descendants {
                if sim.is_dormant(CellId(id)) {
                    asleep.insert(id);
                } else if asleep.remove(&id) {
                    d.wakes += 1;
                }
            }
        }
        d.shield += cap.reinforcements.len() as u64;
        let gas = sim.gas_activity();
        d.intake += gas.toxin_absorbed_raw;
        for flow in &gas.flows {
            if flow.reaction_id == REACTION_DETOXIFICATION && flow.amount_raw > 0 {
                d.toxins += flow.amount_raw;
                d.converted.insert(flow.cell_id.unwrap().raw());
            }
            if flow.reaction_id == crate::REACTION_PHOTOOXIDATION {
                d.oxidized += flow.amount_raw;
            }
        }
        if elapsed % DAY == 0 {
            assert!(sim.audit().balanced);
            let n = sim.cells().len();
            let water = sim.world().field_total_raw(FieldChannel::Toxins);
            let internal = sim.cells().iter().map(|c| i64::from(c.x_raw)).sum::<i64>();
            println!(
                "{},{},{},{},{:.4},{:.4},{:.4},{:.4},{:.4},{},{},{},{},{},{},{},{},{},{}",
                sim.tick().get(),
                n,
                n - descendants.len(),
                descendants.len(),
                water as f64 / QUANTUM,
                internal as f64 / QUANTUM,
                d.intake as f64 / QUANTUM,
                d.toxins as f64 / QUANTUM,
                d.oxidized as f64 / QUANTUM,
                d.converted.len(),
                asleep.len(),
                d.shield,
                d.born,
                d.family_born,
                d.deaths,
                d.poisoned,
                d.native_poisoned,
                d.family_shield,
                d.wakes
            );
            if elapsed == DAY * DAYS && days > DAYS {
                println!("MID {mode} {}", sim.state_hash_hex());
                export(&sim, &out.join("day32.vgs"));
            }
            if std::env::var_os("VITAGENE_TRIAL_DETAIL").is_some() {
                for id in descendants.iter().take(6) {
                    let c = sim.cells.get(CellId(*id)).unwrap();
                    println!(
                        "CELL {id} age {} E {} N {} F {} B {} M {} X {} D {} local nutrients {} CO2 {}",
                        c.age_ticks,
                        c.energy_raw / u_raw(1),
                        c.n_raw / q_raw(1),
                        c.f_raw / q_raw(1),
                        c.b_raw / q_raw(1),
                        c.m_raw / q_raw(1),
                        c.x_raw / q_raw(1),
                        c.damage_raw,
                        sim.world
                            .sample_field(FieldChannel::Nutrients, c.position)
                            .raw()
                            / q_raw(1),
                        sim.world
                            .sample_field(FieldChannel::CarbonDioxide, c.position)
                            .raw()
                            / q_raw(1)
                    );
                }
            }
            d = DayStats::default();
        }
    }
    println!("END {mode} {}", sim.state_hash_hex());
    export(&sim, &out.join("end.vgs"));
}
