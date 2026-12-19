use super::*;

fn env(cell: u64, ordinal: u16, tick: u64, intent: ActionIntent) -> ActionEnvelope {
    ActionEnvelope::new(Tick(tick), CellId(cell), ordinal, intent)
}

#[test]
fn ordering_is_priority_then_cell_then_tick_then_ordinal() {
    let mut envelopes = vec![
        env(
            2,
            0,
            6,
            ActionIntent::Absorb {
                channel: 0,
                amount: 1,
            },
        ),
        env(
            1,
            1,
            2,
            ActionIntent::Synthesize {
                product: 2,
                amount: 1,
            },
        ),
        env(
            1,
            0,
            6,
            ActionIntent::Absorb {
                channel: 0,
                amount: 1,
            },
        ),
        env(
            1,
            0,
            2,
            ActionIntent::Convert {
                from: 0,
                to: 1,
                amount: 1,
            },
        ),
        env(1, 0, 2, ActionIntent::Divide),
    ];
    order_action_envelopes(&mut envelopes);
    let keys: Vec<(u64, u16, u64, u8)> = envelopes
        .iter()
        .map(|e| {
            (
                e.source_cell.raw(),
                e.action_ordinal,
                e.tick.get(),
                e.priority(),
            )
        })
        .collect();
    assert_eq!(
        keys,
        vec![
            (1, 0, 6, PRIORITY_ABSORB),
            (2, 0, 6, PRIORITY_ABSORB),
            (1, 1, 2, PRIORITY_SYNTHESIZE),
            (1, 0, 2, PRIORITY_CONVERT),
            (1, 0, 2, PRIORITY_DIVIDE),
        ]
    );
}

#[test]
fn ordering_is_independent_of_input_permutation() {
    let base = vec![
        env(
            3,
            0,
            6,
            ActionIntent::Absorb {
                channel: 0,
                amount: 1,
            },
        ),
        env(
            1,
            0,
            4,
            ActionIntent::Absorb {
                channel: 1,
                amount: 1,
            },
        ),
        env(
            1,
            0,
            6,
            ActionIntent::Synthesize {
                product: 2,
                amount: 1,
            },
        ),
        env(
            2,
            0,
            2,
            ActionIntent::Convert {
                from: 0,
                to: 1,
                amount: 1,
            },
        ),
        env(
            1,
            1,
            4,
            ActionIntent::Convert {
                from: 0,
                to: 1,
                amount: 1,
            },
        ),
    ];
    let mut a = base.clone();
    let mut b = base;
    b.reverse();
    b.swap(0, 2);
    order_action_envelopes(&mut a);
    order_action_envelopes(&mut b);
    assert_eq!(a, b);
    let enc_a: Vec<Vec<u8>> = a
        .iter()
        .map(|e| {
            let mut out = Vec::new();
            encode_envelope(e, &mut out);
            out
        })
        .collect();
    let enc_b: Vec<Vec<u8>> = b
        .iter()
        .map(|e| {
            let mut out = Vec::new();
            encode_envelope(e, &mut out);
            out
        })
        .collect();
    assert_eq!(enc_a, enc_b);
}

#[test]
fn metabolic_keys_follow_v1_resource_namespace() {
    let catalog = ReactionCatalog::default_v1();
    assert_eq!(
        metabolic_key(
            &catalog,
            &ActionIntent::Absorb {
                channel: 0,
                amount: 1
            }
        ),
        Ok(MetabolicKey::Absorb(0))
    );
    // Numeric metabolism channels: 0=N, 1=F, 2=B, 3=M, 4=D, 5=X.
    assert_eq!(
        metabolic_key(
            &catalog,
            &ActionIntent::Convert {
                from: 0,
                to: 1,
                amount: 65_536
            }
        ),
        Ok(MetabolicKey::Reaction(0)),
        "N -> F is photosynthesis (reaction 0)"
    );
    assert_eq!(
        metabolic_key(
            &catalog,
            &ActionIntent::Synthesize {
                product: 2,
                amount: 65_536
            }
        ),
        Ok(MetabolicKey::Reaction(3)),
        "synthesize B is biomass synthesis (reaction 3)"
    );
    assert_eq!(
        metabolic_key(
            &catalog,
            &ActionIntent::Synthesize {
                product: 3,
                amount: 65_536
            }
        ),
        Ok(MetabolicKey::Reaction(4)),
        "synthesize M is membrane synthesis (reaction 4)"
    );
    // GeneVM Channel::Biomass id (6) is outside the metabolism namespace.
    assert_eq!(
        metabolic_key(
            &catalog,
            &ActionIntent::Synthesize {
                product: 6,
                amount: 65_536
            }
        ),
        Err(MetabolicError::UnsupportedChannel(6))
    );
}
