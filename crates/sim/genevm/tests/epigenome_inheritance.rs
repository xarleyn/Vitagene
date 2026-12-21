//! VIT-110 / ADR-0019 epigenome inheritance semantics tests.

use vitagene_genevm::{Epigenome, EpigenomeInheritanceMode};

#[test]
fn inheritance_mode_codes_and_default_are_stable() {
    assert_eq!(
        EpigenomeInheritanceMode::default(),
        EpigenomeInheritanceMode::Reset
    );
    for (mode, code, name) in [
        (EpigenomeInheritanceMode::Reset, 0u8, "reset"),
        (EpigenomeInheritanceMode::Symmetric, 1, "symmetric"),
        (EpigenomeInheritanceMode::Asymmetric, 2, "asymmetric"),
    ] {
        assert_eq!(mode.as_u8(), code);
        assert_eq!(EpigenomeInheritanceMode::from_u8(code), Some(mode));
        assert_eq!(mode.name(), name);
    }
    assert_eq!(EpigenomeInheritanceMode::from_u8(3), None);
}

#[test]
fn prepare_for_and_symmetric_inheritance_preserve_marks_and_default_new_genes_active() {
    let mut epi = Epigenome::new(3);
    assert!(epi.silence(1));
    epi.prepare_for(5);
    assert_eq!(epi.mask(), &[true, false, true, true, true]);

    let child = epi.inherited_symmetric(5);
    assert_eq!(child.mask(), epi.mask());
    assert_eq!(
        epi.inherited_for_mode(EpigenomeInheritanceMode::Symmetric, 5, 0, 1)
            .unwrap()
            .mask(),
        epi.mask()
    );

    // New genes added in the child genome default to active; shorter child
    // truncates trailing loci.
    assert_eq!(epi.inherited_symmetric(2).mask(), &[true, false]);
    assert_eq!(
        epi.inherited_symmetric(7).mask(),
        &[true, false, true, true, true, true, true]
    );

    // Reset keeps legacy semantics: no inherited mask is handed out here.
    assert_eq!(
        epi.inherited_for_mode(EpigenomeInheritanceMode::Reset, 5, 0, 1),
        None
    );
    epi.prepare_for(2);
    assert_eq!(epi.mask(), &[true, false]);
}

#[test]
fn asymmetric_poles_are_complementary_and_axis_parity_dependent() {
    for len in 1..=12usize {
        let mut parent = Epigenome::new(len);
        for index in 0..len {
            if index % 3 == 0 {
                parent.silence(index as u16);
            }
        }
        for axis in 0..16u8 {
            let pole0 = parent.asymmetric_pole(len, axis, 0);
            let pole1 = parent.asymmetric_pole(len, axis, 1);
            assert_ne!(pole0, pole1, "len={len} axis={axis} masks must differ");
            for index in 0..len {
                assert_ne!(
                    pole0.mask()[index],
                    pole1.mask()[index],
                    "poles must be complementary at locus {index}"
                );
                let locus_pole = ((index as u8).wrapping_add(axis & 1)) & 1;
                let effective = parent.effective_active(index);
                let expected0 = if locus_pole == 0 {
                    effective
                } else {
                    !effective
                };
                let expected1 = if locus_pole == 1 {
                    effective
                } else {
                    !effective
                };
                assert_eq!(pole0.mask()[index], expected0);
                assert_eq!(pole1.mask()[index], expected1);
            }
        }
    }

    // Changing axis parity flips which pole keeps the parent's original mark.
    let mut parent = Epigenome::new(4);
    parent.silence(0);
    let even = parent.asymmetric_pole(4, 0, 0);
    let odd = parent.asymmetric_pole(4, 1, 0);
    assert_eq!(even.mask(), &[false, false, true, false]);
    assert_eq!(odd.mask(), &[true, true, false, true]);
    // Same parity for the opposite pole is the complement of the first pole.
    assert_eq!(parent.asymmetric_pole(4, 2, 0).mask(), even.mask());
    assert_eq!(parent.asymmetric_pole(4, 3, 0).mask(), odd.mask());
    assert_eq!(
        parent
            .inherited_for_mode(EpigenomeInheritanceMode::Asymmetric, 4, 0, 1)
            .unwrap()
            .mask(),
        &[true, true, false, true]
    );
}

#[test]
fn asymmetric_missing_mask_entries_default_active_according_to_prepare_semantics() {
    let epi = Epigenome::default();
    let pole0 = epi.asymmetric_pole(3, 0, 0);
    let pole1 = epi.asymmetric_pole(3, 0, 1);
    assert_eq!(pole0.mask(), &[true, false, true]);
    assert_eq!(pole1.mask(), &[false, true, false]);
}
