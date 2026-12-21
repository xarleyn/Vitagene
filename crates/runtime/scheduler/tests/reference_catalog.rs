//! Check the reference catalog against the embedded programs and real GeneVM traces.

use std::collections::BTreeSet;

use vitagene_cell::units::{U_RAW, u_raw};
use vitagene_genevm::{ActionIntent, CellActions, GeneVm, SenseInputs, StopReason};
use vitagene_genome::{Channel, Q16_ONE as Q, ScanChannel, assemble};
use vitagene_scheduler::SimConfig;
use vitagene_scheduler::host::{LIVING_ROSTER, OPEN_LAGOON_ROSTER, REFERENCE_GENOMES};

const INDEX: &str = include_str!("../../../../assets/genomes/reference/README.md");
const PROGRAMS: &str = include_str!("../../../../assets/genomes/reference/programs.md");
// programs.md records the single-tick branches of the original Lagoon.
const CLASSIC_END: usize = 16;
const BREATHING_LAGOON: &str = include_str!("../../../../assets/scenarios/breathing_lagoon.json");

#[test]
fn readme_lists_exactly_the_embedded_programs_in_order_with_their_copy_costs() {
    // The PHN1 and KIN1 tables are independent of the built-in program list.
    let names: Vec<_> = INDEX
        .lines()
        .filter_map(|line| {
            line.strip_prefix("## `")
                .or_else(|| line.strip_prefix("| [`"))?
                .split_once(".asm`")
                .map(|(name, _)| name)
        })
        .collect();
    assert_eq!(
        names,
        REFERENCE_GENOMES
            .iter()
            .map(|entry| entry.0)
            .collect::<Vec<_>>()
    );
    let config = SimConfig::default();
    for (index, &(name, source)) in REFERENCE_GENOMES.iter().enumerate().skip(3) {
        if index < CLASSIC_END {
            assert!(LIVING_ROSTER.contains(&index), "{name} missing from lagoon");
        } else if (19..=22).contains(&index) {
            assert!(
                OPEN_LAGOON_ROSTER.contains(&index),
                "{name} missing from open_lagoon"
            );
        }
        if (22..=25).contains(&index) {
            assert!(
                BREATHING_LAGOON.contains(&format!("\"../genomes/reference/{name}.asm\"")),
                "{name} missing from breathing_lagoon"
            );
        }
        let length = assemble(source).unwrap().instruction_count();
        let price = config.cell.replication_copy_cost_raw(length as u32);
        assert_eq!(price % U_RAW, 0);
        let row = format!(
            "| [`{name}.asm`]({name}.asm) | {length} | {} |",
            price / U_RAW
        );
        let link = format!("](programs.md#g{index})");
        assert!(
            INDEX.lines().any(
                |line| line.starts_with(&row) && (index >= CLASSIC_END || line.contains(&link))
            ),
            "{row} {link}"
        );
    }
}

fn whole_units(raw: i32) -> i64 {
    assert_eq!(i64::from(raw) % U_RAW, 0);
    i64::from(raw) / U_RAW
}

#[test]
fn classic_catalog_covers_every_gene_promoter_and_observed_execution_path() {
    let mut config = SimConfig::default();
    config.vm.trace_capacity = config.vm.instructions_per_tick as usize;
    // Keep promoters and registers intact. Each sample starts a fresh VM,
    // including the program's real initialization and self-silencing.
    let samples = [
        // light, energy (u), age, neighbors, distance in Q16.16 world units
        (Q, 2600, 4, 2, 2 * Q),
        (Q, 600, 10, 2, 2 * Q),
        (0, 600, 10, 2, 2 * Q),
        (0, 2600, 80, 2, 2 * Q),
        (Q, 1450, 10, 0, 0),
        (Q, 1450, 10, 1, 9 * Q / 4),
    ];
    for (index, &(name, source)) in REFERENCE_GENOMES[..CLASSIC_END].iter().enumerate().skip(3) {
        let genome = assemble(source).unwrap();
        let mut bare = genome.clone();
        bare.noncoding.clear();
        let heading = format!("G{index}");
        let section = PROGRAMS
            .split("\n## ")
            .find(|s| s.lines().next() == Some(heading.as_str()))
            .unwrap_or_else(|| panic!("missing catalog section for {name}"));
        assert!(section.contains(&format!("]({name}.asm)")));
        let mut published: Vec<_> = section
            .lines()
            .filter(|line| line.starts_with("| `"))
            .collect();
        published.sort_unstable();
        let mut observed = BTreeSet::new();
        let mut covered = BTreeSet::new();
        for (light, energy, age, neighbors, distance) in samples {
            let inputs = SenseInputs::new()
                .with_channel(Channel::Light, light)
                .with_channel(Channel::Energy, energy * Q)
                .with_channel(Channel::Age, age * Q)
                .with_channel(Channel::Neighbors, neighbors * Q)
                .with_channel(Channel::Biomass, 16 * Q)
                .with_channel(Channel::Damage, Q / 4)
                .with_scan(ScanChannel::NearestDist, distance);
            let mut vm = GeneVm::with_fuel(config.vm.clone(), u_raw(energy));
            let mut actions = CellActions::new();
            let report = vm.run_tick(&genome, &inputs, &mut actions);
            assert_eq!(report.stop_reason, StopReason::AllGenesDone, "{name}");
            assert_eq!((report.faults, vm.trace.dropped()), (0, 0));
            // Same VM inputs, with and without a phenotype cassette. The
            // world may later charge different phenotype maintenance costs.
            let mut plain = GeneVm::with_fuel(config.vm.clone(), u_raw(energy));
            let mut plain_actions = CellActions::new();
            assert_eq!(plain.run_tick(&bare, &inputs, &mut plain_actions), report);
            assert_eq!(plain_actions.as_slice(), actions.as_slice());
            let mut total = 0;
            for id in report.genes_activated {
                covered.insert(id);
                let gene = &genome.genes[usize::from(id)];
                let declaration = format!("GENE {} PRIORITY {}", gene.name, gene.priority);
                let tail = source
                    .lines()
                    .find_map(|line| line.strip_prefix(&declaration))
                    .unwrap();
                let when = match tail.trim().strip_prefix("WHEN ") {
                    Some(condition) => format!("`{condition}`"),
                    None => "всегда".to_owned(),
                };
                let events: Vec<_> = vm.trace.iter().filter(|event| event.gene == id).collect();
                let steps = events.len();
                let intents = events.iter().filter(|event| event.action.is_some()).count();
                let opcodes = events
                    .iter()
                    .map(|e| e.opcode.unwrap().mnemonic())
                    .collect::<Vec<_>>()
                    .join(" ");
                let activation = whole_units(config.vm.gene_activation_cost(gene));
                let execution = whole_units(events.iter().map(|e| -e.fuel_delta).sum());
                let spent = activation + execution;
                total += spent;
                observed.insert(format!(
                    "| `{}` | {} | {when} | {steps} | {intents} | {activation} + {execution} = {spent} | `{opcodes}` |",
                    gene.name, gene.priority
                ));
            }
            assert_eq!(total, whole_units(report.total_fuel_spent), "{name}");
            let doses: Vec<_> = actions
                .as_slice()
                .iter()
                .filter_map(|action| match action {
                    ActionIntent::Digest { amount, .. } => Some(*amount),
                    _ => None,
                })
                .collect();
            match name {
                "g10_stalker" if age >= 10 && energy < 1650 => {
                    assert_eq!(
                        doses.len(),
                        usize::from(distance > 0 && distance < 9 * Q / 4)
                    );
                }
                "g14_tide" if light == 0 && energy < 1400 => assert_eq!(doses, [Q, Q]),
                "g15_siphon" if neighbors > 0 && energy < 1750 => assert_eq!(doses, [Q / 2]),
                _ => {}
            }
        }
        assert_eq!(
            covered.len(),
            genome.genes.len(),
            "unexercised gene in {name}"
        );
        assert_eq!(
            published,
            observed.into_iter().collect::<Vec<_>>(),
            "{name}"
        );
    }
}

#[test]
fn hunters_remember_hunger_sleep_after_a_meal_and_delay_division() {
    for (index, wake, full) in [(19, 448, 2816), (20, 480, 2560)] {
        let genome = assemble(REFERENCE_GENOMES[index].1).unwrap();
        let mut vm = GeneVm::with_fuel(SimConfig::default().vm, u_raw(4000));
        let mut run = |energy: i32, distance: i32| {
            let inputs = SenseInputs::new()
                .with_channel(Channel::Energy, energy * Q)
                .with_channel(Channel::Biomass, 16 * Q)
                .with_scan(ScanChannel::NonKinNearestDist, distance);
            let mut actions = CellActions::new();
            let report = vm.run_tick(&genome, &inputs, &mut actions);
            assert_eq!(report.faults, 0);
            (report.total_fuel_spent, actions.as_slice().to_vec())
        };
        let hunts = |actions: &[ActionIntent]| {
            actions
                .iter()
                .any(|a| matches!(a, ActionIntent::Digest { .. } | ActionIntent::Move { .. }))
        };
        assert!(!hunts(&run(wake, Q).1));
        assert_eq!(run(wake, Q), (0, vec![]));
        assert!(
            run(wake - 1, 0)
                .1
                .iter()
                .any(|a| matches!(a, ActionIntent::Move { .. }))
        );
        let feeding = run(full - 1, Q).1;
        assert_eq!(
            feeding,
            vec![
                ActionIntent::Digest {
                    target: 2,
                    amount: Q
                };
                2
            ]
        );
        let sated = run(full, Q).1;
        assert!(!hunts(&sated));
        assert!(sated.contains(&ActionIntent::Replicate));
        for delay in 1..=4 {
            let actions = run(full, Q).1;
            assert!(!hunts(&actions) && !actions.contains(&ActionIntent::Replicate));
            assert_eq!(actions.contains(&ActionIntent::Divide), delay == 4);
        }
        assert_eq!(run(wake, Q), (0, vec![]));
        assert!(hunts(&run(wake - 1, Q).1));
    }
}
