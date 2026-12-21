use super::*;
use proptest::prelude::*;

fn id(n: u64) -> CellId {
    CellId::new(n)
}

fn pos(x: i32, y: i32) -> Vec2 {
    Vec2::from_ints(x, y)
}

#[test]
fn constructor_validation() {
    assert_eq!(
        SpatialIndex::new(Vec2::ZERO, Fx::ONE, Boundary::Toroidal),
        Err(SpatialError::InvalidExtent)
    );
    assert_eq!(
        SpatialIndex::new(Vec2::from_ints(4, 4), Fx::ZERO, Boundary::Walled),
        Err(SpatialError::InvalidCellSize)
    );
    let index =
        SpatialIndex::new(Vec2::from_ints(10, 5), Fx::from_int(2), Boundary::Walled).unwrap();
    assert_eq!(index.cells_x(), 5);
    assert_eq!(index.cells_y(), 3);
    assert!(index.is_empty());
    assert_eq!(
        SpatialIndex::new(Vec2::from_ints(8, 8), Fx::from_raw(1), Boundary::Walled),
        Err(SpatialError::GridOverflow)
    );
}

#[test]
fn insert_update_remove_lifecycle() {
    let mut index = SpatialIndex::new(Vec2::from_ints(10, 10), Fx::ONE, Boundary::Walled).unwrap();
    index.insert(id(1), pos(1, 1)).unwrap();
    assert_eq!(
        index.insert(id(1), pos(2, 2)),
        Err(SpatialError::DuplicateId(id(1)))
    );
    assert_eq!(index.len(), 1);
    assert!(index.contains(id(1)));
    assert_eq!(index.get(id(1)), Some(pos(1, 1)));
    assert_eq!(index.cell_coords(pos(1, 1)), (1, 1));

    index.update(id(1), pos(8, 9)).unwrap();
    assert_eq!(index.get(id(1)), Some(pos(8, 9)));
    assert_eq!(index.query_radius(pos(1, 1), Fx::from_int(2)), Vec::new());
    assert_eq!(index.query_radius(pos(8, 9), Fx::from_int(1)), vec![id(1)]);
    assert_eq!(
        index.update(id(2), pos(0, 0)),
        Err(SpatialError::UnknownId(id(2)))
    );

    assert_eq!(index.remove(id(1)), Some(pos(8, 9)));
    assert_eq!(index.remove(id(1)), None);
    assert!(index.is_empty());

    index.upsert(id(3), pos(3, 3)).unwrap();
    index.upsert(id(3), pos(4, 4)).unwrap();
    assert_eq!(index.get(id(3)), Some(pos(4, 4)));
    assert_eq!(index.len(), 1);
}

#[test]
fn ordered_removals_keep_fine_and_coarse_bucket_contents_and_order() {
    let mut index =
        SpatialIndex::new(Vec2::from_ints(24, 24), Fx::ONE, Boundary::Toroidal).unwrap();
    for i in 1..=64 {
        let position = if i % 2 == 0 {
            pos(1, 1)
        } else {
            pos(i as i32, 2)
        };
        index.insert(id(i), position).unwrap();
    }
    let order = [6, 8, 64, 13, 9, 6, 72, 10, 11, 12, 4, 34, 3, 5, 23].map(id);
    for n in 0..=order.len() {
        let mut reference = index.clone();
        for &cell in &order[..n] {
            reference.remove(cell);
        }
        let mut actual = index.clone();
        actual.remove_cells_in_order(&order[..n]);
        assert_eq!(actual, reference);
    }
}

#[test]
fn positions_normalize_by_boundary() {
    let torus = SpatialIndex::new(Vec2::from_ints(10, 10), Fx::ONE, Boundary::Toroidal).unwrap();
    let mut torus = torus;
    torus
        .insert(id(1), Vec2::new(Fx::from_int(-1), Fx::from_int(12)))
        .unwrap();
    assert_eq!(
        torus.get(id(1)),
        Some(Vec2::new(Fx::from_int(9), Fx::from_int(2)))
    );
    torus
        .insert(id(2), Vec2::new(Fx::from_int(10), Fx::from_int(10)))
        .unwrap();
    assert_eq!(torus.get(id(2)), Some(Vec2::ZERO));

    let mut walled = SpatialIndex::new(Vec2::from_ints(10, 10), Fx::ONE, Boundary::Walled).unwrap();
    walled
        .insert(id(1), Vec2::new(Fx::from_int(-3), Fx::from_int(20)))
        .unwrap();
    assert_eq!(
        walled.get(id(1)),
        Some(Vec2::new(Fx::ZERO, Fx::from_int(10)))
    );
}

#[test]
fn queries_are_sorted_regardless_of_insertion_order() {
    let mut forward =
        SpatialIndex::new(Vec2::from_ints(10, 10), Fx::ONE, Boundary::Walled).unwrap();
    let mut reverse =
        SpatialIndex::new(Vec2::from_ints(10, 10), Fx::ONE, Boundary::Walled).unwrap();
    let entries = [(5u64, 2, 2), (1, 3, 3), (9, 2, 3), (3, 2, 2), (7, 0, 0)];
    for &(i, x, y) in &entries {
        forward.insert(id(i), pos(x, y)).unwrap();
    }
    for &(i, x, y) in entries.iter().rev() {
        reverse.insert(id(i), pos(x, y)).unwrap();
    }
    let expected = vec![id(1), id(3), id(5), id(9)];
    assert_eq!(forward.query_aabb(pos(2, 2), pos(3, 3)), expected);
    assert_eq!(reverse.query_aabb(pos(2, 2), pos(3, 3)), expected);
    let expected_radius = vec![id(1), id(3), id(5), id(9)];
    assert_eq!(
        reverse.query_radius(pos(2, 2), Fx::from_ratio(15, 10)),
        expected_radius
    );
    assert_eq!(
        forward.iter().collect::<Vec<_>>(),
        reverse.iter().collect::<Vec<_>>()
    );
}

#[test]
fn toroidal_and_walled_radius_differ_across_boundary() {
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        let mut index = SpatialIndex::new(Vec2::from_ints(10, 10), Fx::ONE, boundary).unwrap();
        index.insert(id(1), pos(0, 5)).unwrap();
        index.insert(id(2), pos(9, 5)).unwrap();
        index
            .insert(id(3), Vec2::new(Fx::from_int(9), Fx::from_int(5)))
            .unwrap();
        let center = Vec2::new(Fx::from_int(9) + Fx::HALF, Fx::from_int(5));
        let hits = index.query_radius(center, Fx::ONE);
        if boundary == Boundary::Toroidal {
            assert_eq!(hits, vec![id(1), id(2), id(3)]);
        } else {
            assert!(hits.contains(&id(3)));
            assert!(!hits.contains(&id(1)));
        }
    }
}

#[test]
fn toroidal_aabb_wraps_and_walled_clamps() {
    let extent = Vec2::from_ints(10, 10);
    let min = Vec2::new(-Fx::HALF, Fx::ZERO);
    let max = Vec2::new(Fx::HALF, Fx::from_int(10));
    for boundary in [Boundary::Toroidal, Boundary::Walled] {
        let mut index = SpatialIndex::new(extent, Fx::ONE, boundary).unwrap();
        index
            .insert(id(1), Vec2::new(Fx::from_raw(16384), Fx::from_int(5)))
            .unwrap(); // 0.25
        index
            .insert(
                id(2),
                Vec2::new(Fx::from_raw(9 * 65536 + 49152), Fx::from_int(5)),
            )
            .unwrap(); // 9.75
        let hits = index.query_aabb(min, max);
        if boundary == Boundary::Toroidal {
            assert_eq!(hits, vec![id(1), id(2)]);
        } else {
            assert_eq!(hits, vec![id(1)]);
        }
    }
}

#[test]
fn invalid_queries_return_empty() {
    let mut index = SpatialIndex::new(Vec2::from_ints(4, 4), Fx::ONE, Boundary::Walled).unwrap();
    index.insert(id(1), pos(1, 1)).unwrap();
    assert!(index.query_radius(pos(1, 1), Fx::ZERO).is_empty());
    assert!(index.query_radius(pos(1, 1), Fx::NEG_ONE).is_empty());
    assert!(index.query_aabb(pos(3, 3), pos(1, 1)).is_empty());
    assert!(index.query_aabb(pos(10, 10), pos(20, 20)).is_empty());
}

#[test]
fn dense_cluster_and_sparse_points() {
    let mut index =
        SpatialIndex::new(Vec2::from_ints(100, 100), Fx::ONE, Boundary::Walled).unwrap();
    // Dense cluster: 500 cells in the same spatial bucket.
    for i in 0..500u64 {
        let x = Fx::from_raw((i as i32 % 100) * 327);
        let y = Fx::from_raw((i as i32 % 25) * 327);
        index.insert(id(i + 1), Vec2::new(x, y)).unwrap();
    }
    // Sparse points elsewhere.
    for i in 0..50u64 {
        index
            .insert(
                id(10_000 + i),
                pos(50 + (i as i32 % 40), 50 + (i as i32 / 40)),
            )
            .unwrap();
    }
    let cluster_hits = index.query_aabb(pos(0, 0), pos(1, 1));
    assert_eq!(cluster_hits.len(), 500);
    assert!(cluster_hits.windows(2).all(|w| w[0] < w[1]));
    let sparse_hits = index.query_aabb(pos(50, 50), pos(50, 50));
    assert_eq!(sparse_hits, vec![id(10_000)]);
    // Query in an empty region only scans that bucket.
    assert!(index.query_aabb(pos(20, 20), pos(30, 30)).is_empty());
}

fn reference_normalize(value: i64, extent: i64, boundary: Boundary) -> i64 {
    match boundary {
        Boundary::Toroidal => value.rem_euclid(extent),
        Boundary::Walled => value.clamp(0, extent),
    }
}

fn reference_radius(
    entries: &[(CellId, i64, i64)],
    extent: (i64, i64),
    boundary: Boundary,
    center: (i64, i64),
    radius: i64,
) -> Vec<CellId> {
    if radius <= 0 {
        return Vec::new();
    }
    let mut out: Vec<CellId> = entries
        .iter()
        .filter(|&&(_, x, y)| {
            let mut dx = x - center.0;
            let mut dy = y - center.1;
            if boundary == Boundary::Toroidal {
                dx = dx.rem_euclid(extent.0);
                if dx > extent.0 / 2 {
                    dx -= extent.0;
                }
                dy = dy.rem_euclid(extent.1);
                if dy > extent.1 / 2 {
                    dy -= extent.1;
                }
            }
            let d2 = dx as i128 * dx as i128 + dy as i128 * dy as i128;
            d2 <= radius as i128 * radius as i128
        })
        .map(|&(id, _, _)| id)
        .collect();
    out.sort_unstable();
    out
}

fn reference_aabb(
    entries: &[(CellId, i64, i64)],
    extent: (i64, i64),
    boundary: Boundary,
    min: (i64, i64),
    max: (i64, i64),
) -> Vec<CellId> {
    if max.0 < min.0 || max.1 < min.1 {
        return Vec::new();
    }
    let inside = |p: i64, lo: i64, hi: i64, ext: i64| match boundary {
        Boundary::Walled => p >= lo && p <= hi,
        Boundary::Toroidal => {
            let span = hi - lo;
            if span >= ext {
                true
            } else {
                (p - lo).rem_euclid(ext) <= span
            }
        }
    };
    let mut out: Vec<CellId> = entries
        .iter()
        .filter(|&&(_, x, y)| {
            inside(x, min.0, max.0, extent.0) && inside(y, min.1, max.1, extent.1)
        })
        .map(|&(id, _, _)| id)
        .collect();
    out.sort_unstable();
    out
}

#[test]
fn aabb_partial_buckets_match_brute_force() {
    let extent = pos(10, 7);
    let raw = |p: Vec2| (i64::from(p.x.raw()), i64::from(p.y.raw()));
    let (ex, ey) = raw(extent);
    let low = Vec2::new(Fx::MIN, Fx::MIN);
    let high = Vec2::new(Fx::MAX, Fx::MAX);
    let queries = [
        (pos(9, 5), pos(10, 5)),
        (pos(-2, 5), pos(0, 5)),
        (pos(3, 6), pos(3, 7)),
        (pos(3, -2), pos(3, 0)),
        (pos(9, 6), pos(11, 8)),
        (pos(-1, -1), pos(1, 1)),
        (pos(2, 2), pos(11, 8)),
        (pos(10, 7), pos(10, 7)),
        (pos(30, -21), pos(40, -14)),
        (low, low),
        (high, high),
        (low, high),
        (high, low),
    ];
    for boundary in [Boundary::Walled, Boundary::Toroidal] {
        for size in [Fx::from_int(3), Fx::from_ratio(5, 2), Fx::from_int(12)] {
            let mut index = SpatialIndex::new(extent, size, boundary).unwrap();
            let mut entries = Vec::new();
            let points = (0..=10).flat_map(|x| (0..=7).map(move |y| pos(x, y)));
            for (i, point) in points.chain([low, high]).enumerate() {
                // Descending IDs make accidental bucket-order results visible.
                let cell = id(100 - i as u64);
                index.insert(cell, point).unwrap();
                let (x, y) = raw(point);
                entries.push((
                    cell,
                    reference_normalize(x, ex, boundary),
                    reference_normalize(y, ey, boundary),
                ));
            }
            for (min, max) in queries {
                let expected = reference_aabb(&entries, (ex, ey), boundary, raw(min), raw(max));
                let actual = index.query_aabb(min, max);
                assert_eq!(actual, expected, "{boundary:?} {size:?} {min:?}..{max:?}");
                assert!(actual.windows(2).all(|w| w[0] < w[1]));
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn queries_match_brute_force(
        ext_x in 1i32..=12,
        ext_y in 1i32..=12,
        toroidal in any::<bool>(),
        raw_entries in prop::collection::vec((-2i32..=14, -2i32..=14), 0..24),
        qx in -3i32..=15,
        qy in -3i32..=15,
        qx2 in -3i32..=15,
        qy2 in -3i32..=15,
        radius_raw in -65536i32..=8 * 65536,
    ) {
        let extent = Vec2::from_ints(ext_x, ext_y);
        let boundary = if toroidal { Boundary::Toroidal } else { Boundary::Walled };
        let mut index = SpatialIndex::new(extent, Fx::ONE, boundary).unwrap();
        let mut entries = Vec::new();
        for (i, &(x, y)) in raw_entries.iter().enumerate() {
            let cell_id = id(i as u64 + 1);
            let p = Vec2::from_ints(x, y);
            index.insert(cell_id, p).unwrap();
            let normalized = index.get(cell_id).unwrap();
            entries.push((cell_id, normalized.x.raw() as i64, normalized.y.raw() as i64));
        }
        let ext = (ext_x as i64 * 65536, ext_y as i64 * 65536);
        let center_raw = (qx as i64 * 65536, qy as i64 * 65536);
        let expected_radius = reference_radius(&entries, ext, boundary, center_raw, radius_raw as i64);
        let actual_radius = index.query_radius(
            Vec2::from_ints(qx, qy),
            Fx::from_raw(radius_raw),
        );
        prop_assert_eq!(actual_radius, expected_radius);

        let min_out = Vec2::from_ints(qx.min(qx2), qy.min(qy2));
        let max_out = Vec2::from_ints(qx.max(qx2), qy.max(qy2));
        let expected_aabb = reference_aabb(
            &entries,
            ext,
            boundary,
            (min_out.x.raw() as i64, min_out.y.raw() as i64),
            (max_out.x.raw() as i64, max_out.y.raw() as i64),
        );
        prop_assert_eq!(index.query_aabb(min_out, max_out), expected_aabb);
    }

    #[test]
    fn normalized_positions_match_reference(
        x in -100_000i32..=100_000,
        y in -100_000i32..=100_000,
        toroidal in any::<bool>(),
    ) {
        let extent = Vec2::from_ints(10, 7);
        let boundary = if toroidal { Boundary::Toroidal } else { Boundary::Walled };
        let index = SpatialIndex::new(extent, Fx::ONE, boundary).unwrap();
        let p = Vec2::new(Fx::from_raw(x), Fx::from_raw(y));
        let normalized = index.normalize(p);
        prop_assert_eq!(
            normalized.x.raw() as i64,
            reference_normalize(x as i64, 10 * 65536, boundary)
        );
        prop_assert_eq!(
            normalized.y.raw() as i64,
            reference_normalize(y as i64, 7 * 65536, boundary)
        );
    }
}
