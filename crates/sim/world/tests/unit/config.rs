use super::*;

#[test]
fn default_config_is_valid() {
    let cfg = WorldConfig::default();
    assert_eq!(cfg.validate(), Ok(()));
    assert_eq!(cfg.chunks_x(), 4);
    assert_eq!(cfg.chunks_y(), 4);
    assert_eq!(cfg.chunk_count(), 16);
    assert_eq!(cfg.world_width(), Fx::from_int(256));
    assert_eq!(cfg.world_size(), Vec2::from_ints(256, 256));
    assert_eq!(cfg.boundary, Boundary::Toroidal);
}

#[test]
fn validation_rejects_invalid_configs() {
    let base = WorldConfig::new(8, 8, Fx::ONE);
    let mut cfg = base;
    cfg.width_cells = 0;
    assert_eq!(cfg.validate(), Err(WorldConfigError::ZeroDimensions));
    let mut cfg = base;
    cfg.height_cells = 0;
    assert_eq!(cfg.validate(), Err(WorldConfigError::ZeroDimensions));
    let mut cfg = base;
    cfg.chunk_size = 0;
    assert_eq!(cfg.validate(), Err(WorldConfigError::ZeroChunkSize));
    let mut cfg = base;
    cfg.cell_size = Fx::ZERO;
    assert_eq!(cfg.validate(), Err(WorldConfigError::InvalidCellSize));
    let mut cfg = base;
    cfg.cell_size = Fx::NEG_ONE;
    assert_eq!(cfg.validate(), Err(WorldConfigError::InvalidCellSize));
    let mut cfg = base;
    cfg.spatial_cell_size = Fx::ZERO;
    assert_eq!(
        cfg.validate(),
        Err(WorldConfigError::InvalidSpatialCellSize)
    );
    let mut cfg = base;
    cfg.width_cells = 100_000;
    assert_eq!(cfg.validate(), Err(WorldConfigError::ExtentOverflow));
    // Smaller cells allow many more cells within the fixed-point range.
    let mut cfg = base;
    cfg.width_cells = 1000;
    cfg.cell_size = Fx::from_ratio(1, 100);
    assert_eq!(cfg.validate(), Ok(()));
    // Degenerate spatial cell size would allocate an enormous bucket grid.
    let mut cfg = WorldConfig::new(8, 8, Fx::ONE);
    cfg.spatial_cell_size = Fx::from_raw(1);
    assert_eq!(cfg.validate(), Err(WorldConfigError::SpatialGridTooLarge));
}

#[test]
fn from_world_size_rounds_grid_up() {
    let cfg = WorldConfig::from_world_size(Fx::from_int(10), Fx::from_int(5), Fx::from_int(3));
    assert_eq!(cfg.width_cells, 4);
    assert_eq!(cfg.height_cells, 2);
    assert_eq!(cfg.validate(), Ok(()));
    let invalid = WorldConfig::from_world_size(Fx::ZERO, Fx::ONE, Fx::ONE);
    assert_eq!(invalid.validate(), Err(WorldConfigError::ZeroDimensions));
}

#[test]
fn chunk_rects_cover_non_divisible_grid_once() {
    let cfg = WorldConfig::new(10, 5, Fx::ONE)
        .with_chunk_size(4)
        .with_boundary(Boundary::Walled);
    assert_eq!(cfg.validate(), Ok(()));
    assert_eq!(cfg.chunks_x(), 3);
    assert_eq!(cfg.chunks_y(), 2);
    let rects: Vec<ChunkRect> = cfg.iter_chunks().collect();
    assert_eq!(rects.len(), 6);
    assert_eq!(rects.len(), cfg.iter_chunks().len());
    // Row-major order.
    assert_eq!(rects[0].pos, ChunkPos::new(0, 0));
    assert_eq!(rects[1].pos, ChunkPos::new(1, 0));
    assert_eq!(rects[2].pos, ChunkPos::new(2, 0));
    assert_eq!(rects[3].pos, ChunkPos::new(0, 1));
    // Edge chunks are clipped.
    let last = rects[2];
    assert_eq!((last.x0, last.y0, last.width, last.height), (8, 0, 2, 4));
    let bottom = rects[5];
    assert_eq!(
        (bottom.x0, bottom.y0, bottom.width, bottom.height),
        (8, 4, 2, 1)
    );

    let mut seen = vec![0u8; cfg.total_cells()];
    for rect in &rects {
        assert_eq!(rect.cells().len(), rect.cell_count());
        for (x, y) in rect.cells() {
            assert!(rect.contains(x, y));
            seen[y as usize * cfg.width_cells as usize + x as usize] += 1;
        }
    }
    assert!(seen.iter().all(|&count| count == 1));
    assert!(cfg.chunk_rect(ChunkPos::new(3, 0)).is_none());
    assert!(cfg.chunk_rect(ChunkPos::new(-1, 0)).is_none());
    assert!(cfg.chunk_rect(ChunkPos::new(0, 2)).is_none());
}

#[test]
fn chunk_cells_are_row_major() {
    let cfg = WorldConfig::new(5, 5, Fx::ONE).with_chunk_size(2);
    let rect = cfg.chunk_rect(ChunkPos::new(0, 0)).unwrap();
    let cells: Vec<(u32, u32)> = rect.cells().collect();
    assert_eq!(cells, vec![(0, 0), (1, 0), (0, 1), (1, 1)]);
}
