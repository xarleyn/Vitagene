use super::*;

fn env(cell: u64, ordinal: u16, tick: u64, intent: ActionIntent) -> ActionEnvelope {
    ActionEnvelope::new(Tick(tick), CellId(cell), ordinal, intent)
}

#[test]
fn vm_priority_buckets_match_flat_sort_even_with_shuffled_lanes_and_ties() {
    let intents = [
        ActionIntent::Divide,
        ActionIntent::Replicate,
        ActionIntent::Repair { amount: 1 },
        ActionIntent::Absorb {
            channel: 0,
            amount: 7,
        },
        ActionIntent::Convert {
            from: 0,
            to: 1,
            amount: 3,
        },
        ActionIntent::Synthesize {
            product: 2,
            amount: 1,
        },
        ActionIntent::Rotate { delta: -3 },
        ActionIntent::Rotate { delta: 4 },
    ];
    let mut emitted = Vec::new();
    for id in 1..=33 {
        for (ordinal, intent) in intents.into_iter().enumerate() {
            emitted.push(env(id, ordinal as u16, 3, intent));
            for tick in [4, 2, 4] {
                emitted.push(env(id, u16::MAX, tick, intent).with_provenance(
                    Some(ordinal as u16),
                    None,
                    Some(tick),
                ));
            }
        }
    }
    let mut reference = emitted.clone();
    order_action_envelopes(&mut reference);
    for shift in [0, 1, 33, 72] {
        emitted.rotate_left(shift);
        let mut batch = VmActionBatch::default();
        for action in &emitted {
            batch.push(action.clone());
        }
        assert!(batch.ordered().eq(&reference));
        assert!(batch.ordered().eq(&reference));
        emitted.reverse();
    }
    assert_eq!(VmActionBatch::default().ordered().count(), 0);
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

#[test]
fn envelope_projection_and_conflict_classes_follow_canonical_fields() {
    let intent = ActionIntent::Transfer {
        substance: 2,
        amount: 65_536,
        target: 0,
    };
    let mut envelope = ActionEnvelope::new(Tick(4), CellId(7), 3, intent);
    assert_eq!(envelope.phase, Phase::TICK);
    assert_eq!(envelope.source_gene_reference, None);
    assert_eq!(envelope.source_instruction_address, None);
    assert_eq!(envelope.reservation_ref, None);
    assert_eq!(envelope.kind(), "Transfer");
    assert_eq!(
        envelope.target(),
        ActionTarget::SubstanceTarget {
            substance: 2,
            target: 0
        }
    );
    let mut expected_payload = Vec::new();
    encode_intent(&intent, &mut expected_payload);
    assert_eq!(envelope.payload_bytes(), expected_payload);
    envelope = envelope.with_provenance(Some(5), Some(9), Some(42));
    assert_eq!(envelope.source_gene_reference, Some(5));
    assert_eq!(envelope.source_instruction_address, Some(9));
    assert_eq!(envelope.reservation_ref, Some(42));

    assert_eq!(
        action_conflict_class(&ActionIntent::Attach { target: 0 }),
        Some(ActionConflictClass::Attachment)
    );
    assert_eq!(
        action_conflict_class(&ActionIntent::Transfer {
            substance: 1,
            amount: 1,
            target: 0
        }),
        Some(ActionConflictClass::Transfer)
    );
    assert_eq!(
        action_conflict_class(&ActionIntent::Divide),
        Some(ActionConflictClass::Division)
    );
    assert_eq!(
        action_conflict_class(&ActionIntent::Digest {
            target: 0,
            amount: 1
        }),
        Some(ActionConflictClass::Contact)
    );
    assert_eq!(
        action_conflict_class(&ActionIntent::Reinforce { amount: 1 }),
        Some(ActionConflictClass::Contact)
    );
    assert_eq!(
        action_conflict_class(&ActionIntent::Move {
            heading: 0,
            distance: 1
        }),
        None
    );
    assert_eq!(
        action_target(&ActionIntent::Express { gene: 4 }),
        ActionTarget::Gene(4)
    );
    assert_eq!(
        action_target(&ActionIntent::Integrate { locus: 4 }),
        ActionTarget::Locus(4)
    );
}

#[test]
fn ordering_tie_breaks_duplicate_keys_by_phase_and_payload_bytes() {
    let a = env(1, 0, 2, ActionIntent::Rotate { delta: 1 });
    let b = env(1, 0, 2, ActionIntent::Rotate { delta: 2 });
    let mut order1 = vec![a.clone(), b.clone()];
    let mut order2 = vec![b, a];
    order_action_envelopes(&mut order1);
    order_action_envelopes(&mut order2);
    assert_eq!(order1, order2);
    assert_eq!(order1[0].payload(), &ActionIntent::Rotate { delta: 1 });

    let mut early_phase = env(1, 0, 2, ActionIntent::Divide);
    early_phase.phase = Phase::PRE_TICK;
    let late_phase = env(1, 0, 2, ActionIntent::Divide);
    let mut p1 = vec![late_phase, early_phase.clone()];
    let mut p2 = vec![early_phase, env(1, 0, 2, ActionIntent::Divide)];
    order_action_envelopes(&mut p1);
    order_action_envelopes(&mut p2);
    assert_eq!(p1[0].phase, Phase::PRE_TICK);
    assert_eq!(p1, p2);
}

#[test]
fn reservation_ledger_is_atomic_ordered_and_accounts_settle_release() {
    let mut ledger = ReservationLedger::new();
    let requests = [
        ReservationRequest::new(ReservationKey::EnergyDebit(CellId(1)), 10),
        ReservationRequest::new(
            ReservationKey::PoolDebit {
                cell: CellId(1),
                channel: 1,
            },
            5,
        ),
        ReservationRequest::new(
            ReservationKey::PoolCredit {
                cell: CellId(2),
                channel: 1,
            },
            4,
        ),
        ReservationRequest::new(
            ReservationKey::Attachment {
                source: CellId(1),
                target: CellId(2),
            },
            1,
        ),
        ReservationRequest::new(ReservationKey::Division(CellId(1)), 1),
    ];
    let ids = ledger
        .reserve_batch(&requests, Tick(3), Phase::TICK, CellId(1), 7)
        .unwrap();
    assert_eq!(ids, vec![1, 2, 3, 4, 5]);
    assert_eq!(ledger.next_id(), 6);
    assert_eq!(ledger.len(), 5);
    assert_eq!(ledger.reserved_energy(CellId(1)), 10);
    assert_eq!(ledger.reserved_pool_debit(CellId(1), 1), 5);
    assert_eq!(ledger.reserved_pool_credit(CellId(2), 1), 4);
    assert_eq!(
        ledger.entries().map(|entry| entry.id).collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5]
    );
    let first = ledger.get(1).expect("entry 1");
    assert_eq!(first.tick, Tick(3));
    assert_eq!(first.phase, Phase::TICK);
    assert_eq!(first.source_cell, CellId(1));
    assert_eq!(first.action_ordinal, 7);

    // Negative batch is rejected atomically without consuming ids.
    let before_len = ledger.len();
    let before_next = ledger.next_id();
    assert_eq!(
        ledger.reserve_batch(
            &[ReservationRequest::new(
                ReservationKey::EnergyDebit(CellId(3)),
                -1
            )],
            Tick(3),
            Phase::TICK,
            CellId(3),
            0
        ),
        Err(ReservationError::NegativeAmount)
    );
    assert_eq!(ledger.len(), before_len);
    assert_eq!(ledger.next_id(), before_next);

    // Settle one and release one; totals are updated exactly.
    assert_eq!(ledger.settle(1).unwrap().id, 1);
    assert_eq!(ledger.release(2).unwrap().id, 2);
    assert_eq!(ledger.settled_count(), 1);
    assert_eq!(ledger.released_count(), 1);
    assert_eq!(ledger.reserved_energy(CellId(1)), 0);
    assert_eq!(ledger.reserved_pool_debit(CellId(1), 1), 0);
    assert_eq!(ledger.release_involving_cell(CellId(2)), 2);
    assert_eq!(ledger.released_count(), 3);
    assert_eq!(ledger.settle(5).unwrap().id, 5);
    assert!(ledger.is_empty());
    assert_eq!(ledger.settled_count(), 2);

    // Restored parts rebuild identical totals and ordering.
    let reconstructed = ReservationLedger::from_parts(6, 2, 3, Vec::new()).unwrap();
    assert_eq!(ledger, reconstructed);
    assert_eq!(reconstructed.next_id(), 6);
    assert_eq!(reconstructed.settled_count(), 2);
    assert_eq!(reconstructed.released_count(), 3);
    assert!(ReservationLedger::from_parts(1, 0, 0, Vec::new()).is_ok());
    assert_eq!(
        ReservationLedger::from_parts(0, 0, 0, Vec::new()),
        Err(ReservationError::InvalidLedger("next_id must be positive"))
    );
}

#[test]
fn reservation_totals_keep_only_positive_sums_and_preserve_zero_entries() {
    let mut ledger = ReservationLedger::new();
    let source = CellId(1);
    let target = CellId(2);
    let key = ReservationKey::ContactAttack { source, target };
    let requests = [0, 7, 3].map(|amount| ReservationRequest::new(key, amount));
    let ids = ledger
        .reserve_batch(&requests, Tick(1), Phase::TICK, source, 0)
        .unwrap();
    ledger.settle(ids[1]).unwrap();
    assert_eq!(ledger.reserved(&key), 3);
    ledger.release(ids[2]).unwrap();
    assert!(ledger.totals.is_empty());
    assert_eq!(ledger.len(), 1);
    assert!(ledger.contains_key(&key));
    assert_eq!(ledger.reserved(&key), 0);
    assert_eq!(ledger.get(ids[0]).unwrap().amount_raw, 0);
    let restored = ReservationLedger::from_parts(
        ledger.next_id(),
        ledger.settled_count(),
        ledger.released_count(),
        ledger.entries().copied().collect(),
    )
    .unwrap();
    assert_eq!(ledger, restored);
    assert_eq!(ledger.release_involving_cell(target), 1);
    assert!(ledger.is_empty());

    // A zero-only batch reserves its ID, but no amount.
    ledger
        .reserve_batch(&requests[..1], Tick(2), Phase::TICK, source, 0)
        .unwrap();
    assert!(ledger.totals.is_empty());
    assert_eq!(ledger.release_involving_cell(source), 1);
}

#[test]
fn indexed_key_batches_match_full_scan_across_restore_and_cleanup() {
    let a = CellId(1);
    let b = CellId(2);
    let c = CellId(3);
    let division = ReservationKey::Division(a);
    let forward = ReservationKey::Attachment {
        source: a,
        target: b,
    };
    let reverse = ReservationKey::Attachment {
        source: b,
        target: a,
    };
    let other = ReservationKey::Attachment {
        source: b,
        target: c,
    };
    let mut ledger = ReservationLedger::new();
    let requests = [
        (division, 0),
        (reverse, 1),
        (other, 2),
        (forward, 0),
        (division, 1),
        (reverse, 3),
        (forward, 4),
        (ReservationKey::Division(b), 1),
    ]
    .map(|(key, amount)| ReservationRequest::new(key, amount));
    let ids = ledger
        .reserve_batch(&requests, Tick(3), Phase::TICK, a, 0)
        .unwrap();
    ledger.settle(ids[4]).unwrap();
    assert_eq!(ledger.reserved(&division), 0);
    assert!(ledger.contains_key(&division));
    let mut restored = ReservationLedger::from_parts(
        ledger.next_id(),
        ledger.settled_count(),
        ledger.released_count(),
        ledger.entries().copied().collect(),
    )
    .unwrap();
    assert_eq!(ledger, restored);
    assert_eq!(restored.release_keys(&[division, division]), 1);
    assert_eq!(ledger.release_matching(|r| r.key == division), 1);
    assert_eq!(ledger, restored);
    assert!(!restored.contains_key(&division));
    assert_eq!(restored.settle_keys(&[forward, reverse]), 4);
    assert_eq!(
        ledger.settle_matching(|r| r.key == forward || r.key == reverse),
        4
    );
    assert_eq!(ledger, restored);
    assert_eq!(restored.settle_keys(&[reverse, forward]), 0);
    assert_eq!(restored.release_keys(&[]), 0);
    assert_eq!(restored.release_involving_cell(c), 1);
    assert!(!restored.contains_key(&other));
    assert_eq!(restored.release_keys(&[ReservationKey::Division(b)]), 1);
    assert!(restored.is_empty() && restored.by_key.is_empty() && restored.totals.is_empty());
}

#[test]
fn single_division_reservations_match_full_ledger_through_release_and_exhaustion() {
    for mixed in [false, true] {
        let parent = CellId(7);
        let mut reference =
            ReservationLedger::from_parts(u64::MAX - 3, 9, u64::MAX - 1, vec![]).unwrap();
        let mut requests = vec![ReservationRequest::new(ReservationKey::Division(parent), 0)];
        if mixed {
            requests.push(ReservationRequest::new(
                ReservationKey::EnergyDebit(parent),
                2,
            ));
        }
        reference
            .reserve_batch(&requests, Tick(1), Phase::TICK, parent, 12)
            .unwrap();
        let mut fast = reference.clone();
        for i in 7..=10 {
            let id = CellId(i);
            let key = ReservationKey::Division(id);
            let expected = if reference.contains_key(&key) {
                Ok(())
            } else {
                reference
                    .reserve_batch(
                        &[ReservationRequest::new(key, 1)],
                        Tick(2),
                        Phase::TICK,
                        id,
                        3,
                    )
                    .map(|_| ())
            };
            assert_eq!(fast.ensure_division(id, Tick(2), 3), expected);
            assert_eq!(fast, reference);
        }
        assert_eq!(fast.next_id(), u64::MAX);
        fast.release_divisions();
        fast.release_divisions();
        reference.release_matching(|r| matches!(r.key, ReservationKey::Division(_)));
        assert_eq!(fast, reference);
        assert_eq!(fast.released_count(), u64::MAX);
        assert_eq!(fast.len(), usize::from(mixed));
    }
}

#[test]
fn reservation_index_is_unchanged_on_overflow_and_tracks_sparse_ids() {
    let key = ReservationKey::Division(CellId(u64::MAX));
    let mut ledger = ReservationLedger::from_parts(u64::MAX - 2, 0, 0, vec![]).unwrap();
    let requests = [ReservationRequest::new(key, i64::MAX)];
    let first = ledger
        .reserve_batch(&requests, Tick(1), Phase::TICK, key.cell(), 0)
        .unwrap();
    let expected = ledger.clone();
    assert_eq!(
        ledger.reserve_batch(&requests, Tick(1), Phase::TICK, key.cell(), 1),
        Err(ReservationError::CounterOverflow)
    );
    assert_eq!(ledger, expected);
    let last = ledger
        .reserve_batch(
            &[ReservationRequest::new(key, 0)],
            Tick(1),
            Phase::TICK,
            key.cell(),
            2,
        )
        .unwrap();
    assert_eq!(ledger.first_id(key), Some(u64::MAX - 2));
    assert_eq!(ledger.release_batch(&first), 1);
    assert_eq!(ledger.first_id(key), Some(u64::MAX - 1));
    assert_eq!(ledger.settle_batch(&last), 1);
    assert_eq!(ledger.first_id(key), None);
    assert!(ledger.by_key.is_empty());
}

#[test]
fn reservation_totals_do_not_retain_old_contact_pairs() {
    let mut ledger = ReservationLedger::new();
    let source = CellId(1);
    for target in (2..=1025).map(CellId) {
        let request = ReservationRequest::new(ReservationKey::ContactAttack { source, target }, 1);
        let ids = ledger
            .reserve_batch(&[request], Tick(1), Phase::TICK, source, 0)
            .unwrap();
        if target.raw().is_multiple_of(2) {
            ledger.settle(ids[0]).unwrap();
        } else {
            assert_eq!(ledger.release_involving_cell(target), 1);
        }
    }
    assert!(ledger.is_empty());
    assert_eq!(ledger.totals.len(), 0);
    assert!(ledger.by_key.is_empty());
    assert_eq!(ledger.settled_count(), 512);
    assert_eq!(ledger.released_count(), 512);
}
