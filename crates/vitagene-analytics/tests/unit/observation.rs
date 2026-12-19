
use super::*;

#[test]
fn field_totals_are_canonical_sorted_and_merged() {
    let totals = [
        FieldTotal {
            field_id: 3,
            total: Fx::from_int(2),
        },
        FieldTotal {
            field_id: 1,
            total: Fx::from_int(1),
        },
        FieldTotal {
            field_id: 3,
            total: Fx::from_int(4),
        },
    ];
    let canonical = canonicalize_field_totals(&totals);
    assert_eq!(canonical.len(), 2);
    assert_eq!(canonical[0].field_id, 1);
    assert_eq!(canonical[0].total, Fx::from_int(1));
    assert_eq!(canonical[1].field_id, 3);
    assert_eq!(canonical[1].total, Fx::from_int(6));
}

#[test]
fn sample_roundtrips_to_observation() {
    let cell = CellObservation {
        cell_id: CellId(1),
        genome_id: GenomeId(2),
        organism_id: OrganismId(3),
        birth_depth: 4,
        energy: Fx::from_int(5),
        age: 6,
        kind: 7,
    };
    let totals = [FieldTotal {
        field_id: 9,
        total: Fx::HALF,
    }];
    let obs =
        WorldObservation::new(Tick(10), std::slice::from_ref(&cell)).with_field_totals(&totals);
    let sample = PopulationSample::from_observation(&obs);
    assert_eq!(sample.tick, Tick(10));
    assert_eq!(sample.cells, vec![cell]);
    assert_eq!(sample.field_totals, totals.to_vec());
    let borrowed = sample.observation();
    assert_eq!(borrowed.tick, obs.tick);
    assert_eq!(borrowed.cells, obs.cells);
    assert_eq!(borrowed.field_totals, obs.field_totals);
    assert_eq!(PopulationSample::from_cells(Tick(1), vec![]).cells.len(), 0);
}
