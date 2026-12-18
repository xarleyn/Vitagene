use vitagene_core::{CellId, GenomeId, Tick};

fn main() {
    let tick = Tick::default();
    let cells = CellId(0);
    let genomes = GenomeId(0);

    println!(
        "Vitagene headless — stage 0 scaffold (tick={}, cells={}, genomes={})",
        tick.0, cells.0, genomes.0
    );
}
