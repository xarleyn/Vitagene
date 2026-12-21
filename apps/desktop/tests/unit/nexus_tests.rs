use super::*;

fn server(name: &str) -> LanServer {
    LanServer {
        name: name.into(),
        address: "192.168.10.11:47382".into(),
    }
}

#[test]
fn joining_requires_a_current_choice_and_exactly_eight_digits() {
    let mut form = JoinForm::default();
    let found = [server("Vitagene · ABCD")];
    assert!(form.join(&found).is_none());
    form.select(found[0].clone());
    form.edit(CODE, "paste", "01234");
    assert!(form.join(&found).is_none());
    assert_eq!(form.notice, Some("nexus.code_error"));
    form.edit(CODE, "paste", "98765432");
    form.edit(CODE, "paste", "01x23456");
    assert!(form.code.is_empty());
    assert!(form.join(&found).is_none());
    form.edit(CODE, "paste", "01234567");
    assert_eq!(
        form.join(&found),
        Some(LanAction::Join {
            server: found[0].clone(),
            code: "01234567".into()
        })
    );
    assert!(form.code.is_empty());
}

#[test]
fn an_expired_offer_or_changed_fingerprint_invalidates_the_code() {
    for mut found in [vec![], vec![server("Vitagene · different")]] {
        let mut form = JoinForm::default();
        form.select(server("Vitagene · original"));
        form.edit(CODE, "paste", "01234567");
        assert!(form.join(&found).is_none());
        assert!(form.code.is_empty());
        assert!(form.selected.is_none());
        assert_eq!(form.notice, Some("nexus.lost"));
        found.push(server("Vitagene · original"));
        assert!(form.join(&found).is_none());
    }
}

#[test]
fn a_manual_address_only_requests_discovery_and_cannot_join() {
    let mut form = JoinForm::default();
    for invalid in ["192.168", "127.0.0.1:0", "127.0.0.1:99999"] {
        form.edit(ADDRESS, "paste", invalid);
        assert!(form.probe().is_none());
    }
    let host = server("Vitagene");
    form.edit(ADDRESS, "paste", "192.168.10.11");
    assert_eq!(form.probe(), Some(LanAction::Probe(host.address.clone())));
    form.edit(ADDRESS, "paste", &host.address);
    assert_eq!(form.probe(), Some(LanAction::Probe(host.address)));
    assert!(form.selected.is_none());
}

#[test]
fn switching_roles_clears_the_join_form() {
    let mut state = Nexus::default();
    let host = server("Vitagene");
    state.observe(LanSnapshot {
        mode: LanMode::Searching,
        servers: vec![host.clone()],
        ..Default::default()
    });
    state.form.select(host);
    state.form.edit(CODE, "paste", "00001234");
    state.observe(LanSnapshot {
        mode: LanMode::Working,
        ..Default::default()
    });
    assert!(state.form.selected.is_none());
    assert!(state.form.code.is_empty());
}
