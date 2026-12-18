//! Canonical action envelopes and deterministic conflict ordering (ADR-0010).
//!
//! GeneVM emits typed [`ActionIntent`] values into a per-cell buffer. The
//! scheduler wraps each intent in an [`ActionEnvelope`] carrying stable
//! provenance independent of execution layout:
//! `(tick, phase, source_cell, source_gene_reference,
//! source_instruction_address, action_ordinal, intent, reservation_ref)`.
//!
//! Conflict policy v1: **action priority descending, then source `CellId`
//! ascending, then originating tick ascending, then `action_ordinal`
//! ascending**. The ordering is a total canonical order over emitted envelopes
//! (within one tick `action_ordinal` is unique per cell, and earlier ticks
//! precede later ones in the pending metabolic window), so resolving a
//! shuffled input produces the same outcome.
//!
//! `source_gene_reference`, `source_instruction_address` and `reservation_ref`
//! are optional metadata reserved for debugger/trace integration; the current
//! ISA v1 VM API does not expose per-intent origin, so the scheduler populates
//! them with `None`.

use vitagene_core::{CellId, Tick};
use vitagene_genevm::ActionIntent;
use vitagene_metabolism::{MetabolicError, ReactionCatalog, ResourceKind};
use vitagene_replay::Phase;

/// Priority of `ABSORB` intents (highest; acquisition is resolved first).
pub const PRIORITY_ABSORB: u8 = 90;
/// Priority of `SYNTHESIZE` intents.
pub const PRIORITY_SYNTHESIZE: u8 = 80;
/// Priority of `CONVERT` intents.
pub const PRIORITY_CONVERT: u8 = 70;
/// Priority of `REPAIR` intents.
pub const PRIORITY_REPAIR: u8 = 60;
/// Priority of `REPLICATE` intents.
pub const PRIORITY_REPLICATE: u8 = 50;
/// Priority of `DIVIDE` intents.
pub const PRIORITY_DIVIDE: u8 = 40;

/// Canonical envelope of one intent emitted by a cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionEnvelope {
    /// Tick in which the intent was emitted.
    pub tick: Tick,
    /// Phase within the tick (always [`Phase::TICK`] for VM intents in v1).
    pub phase: Phase,
    /// Source cell (`CellId` is the stable conflict tie-breaker).
    pub source_cell: CellId,
    /// Gene index that emitted the intent, when the VM exposes it.
    pub source_gene_reference: Option<u16>,
    /// Instruction address within the gene, when the VM exposes it.
    pub source_instruction_address: Option<u16>,
    /// Ordinal of the intent in the source cell's per-tick action buffer.
    pub action_ordinal: u16,
    /// Typed intent emitted by the VM.
    pub intent: ActionIntent,
    /// Optional reservation reference for future resource-reservation tracking.
    pub reservation_ref: Option<u64>,
}

impl ActionEnvelope {
    /// Creates a minimal envelope for a VM-emitted intent in `tick`.
    pub fn new(tick: Tick, source_cell: CellId, action_ordinal: u16, intent: ActionIntent) -> Self {
        Self {
            tick,
            phase: Phase::TICK,
            source_cell,
            source_gene_reference: None,
            source_instruction_address: None,
            action_ordinal,
            intent,
            reservation_ref: None,
        }
    }

    /// Conflict resolution priority (higher is resolved first).
    pub fn priority(&self) -> u8 {
        intent_priority(&self.intent)
    }
}

/// Returns the v1 conflict priority of an intent (higher resolved first).
pub const fn intent_priority(intent: &ActionIntent) -> u8 {
    match intent {
        ActionIntent::Absorb { .. } => PRIORITY_ABSORB,
        ActionIntent::Synthesize { .. } => PRIORITY_SYNTHESIZE,
        ActionIntent::Convert { .. } => PRIORITY_CONVERT,
        ActionIntent::Repair { .. } => PRIORITY_REPAIR,
        ActionIntent::Replicate => PRIORITY_REPLICATE,
        ActionIntent::Divide => PRIORITY_DIVIDE,
        _ => 0,
    }
}

/// Orders envelopes into the canonical deterministic resolution order.
///
/// Order: priority descending, `source_cell` ascending, emitted tick
/// ascending, `action_ordinal` ascending. The comparator is independent of
/// the input order except for envelopes with identical keys and identical
/// intent (which are indistinguishable).
pub fn order_action_envelopes(envelopes: &mut [ActionEnvelope]) {
    envelopes.sort_by(|a, b| {
        b.priority()
            .cmp(&a.priority())
            .then_with(|| a.source_cell.cmp(&b.source_cell))
            .then_with(|| a.tick.cmp(&b.tick))
            .then_with(|| a.action_ordinal.cmp(&b.action_ordinal))
    });
}

/// True for intents handled by the metabolism subsystem (`ABSORB`,
/// `SYNTHESIZE`, `CONVERT`).
pub const fn is_metabolic_intent(intent: &ActionIntent) -> bool {
    matches!(
        intent,
        ActionIntent::Absorb { .. }
            | ActionIntent::Synthesize { .. }
            | ActionIntent::Convert { .. }
    )
}

/// Per-metabolic-tick deduplication key: one absorption per resource channel
/// and one full `1q` quantum per reaction kind per cell and metabolic tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MetabolicKey {
    /// Absorption from `channel` (`N/F/D/X` resource id `0..=5`).
    Absorb(u8),
    /// Reaction id from the v1 reaction catalog (`0..=8`).
    Reaction(u8),
}

/// Resolves the canonical deduplication key of a metabolic intent.
///
/// Channel bytes are the `vitagene-metabolism` v1 resource namespace:
/// `0 = N`, `1 = F`, `2 = B`, `3 = M`, `4 = D`, `5 = X`. Other channel ids
/// (including genome `Channel::Biomass = 6`, which is not the metabolism
/// `Biomass = 2` channel) are rejected atomically with
/// [`MetabolicError::UnsupportedChannel`].
pub fn metabolic_key(
    catalog: &ReactionCatalog,
    intent: &ActionIntent,
) -> Result<MetabolicKey, MetabolicError> {
    match *intent {
        ActionIntent::Absorb { channel, .. } => {
            ResourceKind::from_channel(channel)
                .ok_or(MetabolicError::UnsupportedChannel(channel))?;
            Ok(MetabolicKey::Absorb(channel))
        }
        ActionIntent::Synthesize { product, .. } => {
            let resource = ResourceKind::from_channel(product)
                .ok_or(MetabolicError::UnsupportedChannel(product))?;
            Ok(MetabolicKey::Reaction(catalog.find_synthesis(resource)?))
        }
        ActionIntent::Convert { from, to, .. } => {
            let from_resource =
                ResourceKind::from_channel(from).ok_or(MetabolicError::UnsupportedChannel(from))?;
            let to_resource =
                ResourceKind::from_channel(to).ok_or(MetabolicError::UnsupportedChannel(to))?;
            Ok(MetabolicKey::Reaction(
                catalog.find_conversion(from_resource, to_resource)?,
            ))
        }
        ref other => Err(MetabolicError::UnsupportedIntent {
            action: other.name(),
        }),
    }
}

/// Appends a canonical, platform-independent encoding of one envelope to
/// `out` (used by the state hash for pending intents and in tests).
pub fn encode_envelope(envelope: &ActionEnvelope, out: &mut Vec<u8>) {
    out.extend_from_slice(&envelope.tick.get().to_le_bytes());
    out.push(envelope.phase.code());
    out.extend_from_slice(&envelope.source_cell.raw().to_le_bytes());
    match envelope.source_gene_reference {
        Some(v) => {
            out.push(1);
            out.extend_from_slice(&v.to_le_bytes());
        }
        None => out.push(0),
    }
    match envelope.source_instruction_address {
        Some(v) => {
            out.push(1);
            out.extend_from_slice(&v.to_le_bytes());
        }
        None => out.push(0),
    }
    out.extend_from_slice(&envelope.action_ordinal.to_le_bytes());
    encode_intent(&envelope.intent, out);
    match envelope.reservation_ref {
        Some(v) => {
            out.push(1);
            out.extend_from_slice(&v.to_le_bytes());
        }
        None => out.push(0),
    }
}

/// Appends a canonical encoding of an [`ActionIntent`] to `out`.
pub fn encode_intent(intent: &ActionIntent, out: &mut Vec<u8>) {
    match *intent {
        ActionIntent::Move { heading, distance } => {
            out.push(0);
            out.extend_from_slice(&heading.to_le_bytes());
            out.extend_from_slice(&distance.to_le_bytes());
        }
        ActionIntent::Rotate { delta } => {
            out.push(1);
            out.extend_from_slice(&delta.to_le_bytes());
        }
        ActionIntent::Thrust { force } => {
            out.push(2);
            out.extend_from_slice(&force.to_le_bytes());
        }
        ActionIntent::Absorb { channel, amount } => {
            out.push(3);
            out.push(channel);
            out.extend_from_slice(&amount.to_le_bytes());
        }
        ActionIntent::Synthesize { product, amount } => {
            out.push(4);
            out.push(product);
            out.extend_from_slice(&amount.to_le_bytes());
        }
        ActionIntent::Convert { from, to, amount } => {
            out.push(5);
            out.push(from);
            out.push(to);
            out.extend_from_slice(&amount.to_le_bytes());
        }
        ActionIntent::Emit { channel, strength } => {
            out.push(6);
            out.push(channel);
            out.extend_from_slice(&strength.to_le_bytes());
        }
        ActionIntent::Receive { slot } => {
            out.push(7);
            out.push(slot);
        }
        ActionIntent::Attach { target } => {
            out.push(8);
            out.extend_from_slice(&target.to_le_bytes());
        }
        ActionIntent::Detach { target } => {
            out.push(9);
            out.extend_from_slice(&target.to_le_bytes());
        }
        ActionIntent::Transfer {
            substance,
            amount,
            target,
        } => {
            out.push(10);
            out.push(substance);
            out.extend_from_slice(&amount.to_le_bytes());
            out.extend_from_slice(&target.to_le_bytes());
        }
        ActionIntent::Replicate => out.push(11),
        ActionIntent::Divide => out.push(12),
        ActionIntent::Express { gene } => {
            out.push(13);
            out.extend_from_slice(&gene.to_le_bytes());
        }
        ActionIntent::Silence { gene } => {
            out.push(14);
            out.extend_from_slice(&gene.to_le_bytes());
        }
        ActionIntent::Repair { amount } => {
            out.push(15);
            out.extend_from_slice(&amount.to_le_bytes());
        }
        ActionIntent::Reinforce { amount } => {
            out.push(16);
            out.extend_from_slice(&amount.to_le_bytes());
        }
        ActionIntent::Digest { target, amount } => {
            out.push(17);
            out.extend_from_slice(&target.to_le_bytes());
            out.extend_from_slice(&amount.to_le_bytes());
        }
        ActionIntent::Puncture { target } => {
            out.push(18);
            out.extend_from_slice(&target.to_le_bytes());
        }
        ActionIntent::Exchange { partner } => {
            out.push(19);
            out.extend_from_slice(&partner.to_le_bytes());
        }
        ActionIntent::Integrate { locus } => {
            out.push(20);
            out.extend_from_slice(&locus.to_le_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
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
}
