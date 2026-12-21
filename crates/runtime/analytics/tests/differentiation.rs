//! VIT-110 differentiation observation marker tests.

use vitagene_analytics::differentiation_marker;

#[test]
fn differentiation_marker_is_deterministic_and_distinguishes_masks() {
    let a = differentiation_marker(&[true, false, true]);
    let b = differentiation_marker(&[true, false, true]);
    let c = differentiation_marker(&[false, true, false]);
    assert_eq!(a, b);
    assert_ne!(a, c);
    assert_eq!(a.gene_count, 3);
    assert_eq!(a.active_genes, 2);
    assert_eq!(c.active_genes, 1);
    assert_eq!(a.kind_tag(), (a.mask_digest & 0xFFFF) as u16);
    assert_eq!(differentiation_marker(&[]).gene_count, 0);
    assert_eq!(differentiation_marker(&[]).active_genes, 0);
}
