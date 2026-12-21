use super::*;

#[test]
fn unit_constants_match_adr_0009() {
    assert_eq!(U_RAW, 256);
    assert_eq!(E_RAW, 65_536);
    assert_eq!(Q_RAW, 65_536);
    assert_eq!(u_to_raw(256), E_RAW);
    assert_eq!(q_to_raw(1), Q_RAW);
    assert_eq!(u_raw(1), 256);
    assert_eq!(q_raw(1), 65_536);
}

#[test]
fn potential_values_match_table() {
    assert_eq!(potential_raw(Q_RAW, POTENTIAL_N_U_PER_Q), 0);
    assert_eq!(potential_raw(Q_RAW, POTENTIAL_F_U_PER_Q), 16_384);
    assert_eq!(potential_raw(Q_RAW, POTENTIAL_B_U_PER_Q), 12_288);
    assert_eq!(potential_raw(Q_RAW, POTENTIAL_M_U_PER_Q), 12_288);
    assert_eq!(potential_raw(Q_RAW, POTENTIAL_D_U_PER_Q), 12_288);
    assert_eq!(potential_raw(Q_RAW, POTENTIAL_X_U_PER_Q), 8_192);
    assert_eq!(potential_raw(3 * Q_RAW, POTENTIAL_F_U_PER_Q), 3 * 16_384);
}
