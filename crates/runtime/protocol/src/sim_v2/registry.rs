use super::*;

// ---------------------------------------------------------------------------
// Permanent v2 registries
// ---------------------------------------------------------------------------

macro_rules! v2_u16_registry {
    (
        $(#[$enum_meta:meta])*
        pub enum $name:ident {
            $(
                $(#[$variant_meta:meta])*
                $variant:ident = $value:literal
            ),+ $(,)?
        }
    ) => {
        $(#[$enum_meta])*
        #[repr(u16)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name {
            $(
                $(#[$variant_meta])*
                $variant = $value,
            )+
        }

        impl $name {
            /// All defined values of this registry.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// Numeric wire/registry ID.
            pub const fn as_u16(self) -> u16 {
                self as u16
            }

            /// Permanent registry name for diagnostics/spec tables.
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => stringify!($variant),)+
                }
            }

            /// Resolve a numeric ID; unknown IDs are a typed decode error.
            pub fn from_u16(value: u16) -> Result<Self, ProtocolError> {
                match value {
                    $($value => Ok(Self::$variant),)+
                    other => Err(ProtocolError::InvalidEnumValue {
                        name: stringify!($name),
                        value: other as u64,
                    }),
                }
            }
        }

        impl TryFrom<u16> for $name {
            type Error = ProtocolError;

            fn try_from(value: u16) -> Result<Self, ProtocolError> {
                Self::from_u16(value)
            }
        }

        impl From<$name> for u16 {
            fn from(value: $name) -> Self {
                value.as_u16()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.name())
            }
        }
    };
}

v2_u16_registry! {
    /// Top-level framed message kinds for the v2 extension namespace.
    ///
    /// These values are permanent and disjoint from v1
    /// [`crate::sim::SimMessageKindV1`] (`1..=4`). v1 decoders reject them as
    /// `UnknownMessageKind`; v2 decoders reject v1 kinds.
    pub enum SimV2MessageKindV1 {
        Request = 0x0201,
        Reply = 0x0202,
    }
}

v2_u16_registry! {
    /// Request payload types in the v2 extension namespace
    /// (`0x3001..=0x3FFF`; `0x3004..=0x3FFF` reserved, never reused).
    pub enum SimV2RequestType {
        ProposeIntervention = 0x3001,
        ApproveProposal = 0x3002,
        ExecuteIntervention = 0x3003,
    }
}

v2_u16_registry! {
    /// Why an observed genome/cell state is attributed to selection.
    ///
    /// Always kept separate from [`ActorKindV1`] (who performed the action).
    /// External artificial interventions use `UserDirected`, `Mixed` or
    /// `ScenarioDirected` and are never `Evolved`.
    pub enum SelectionOriginV1 {
        Evolved = 1,
        UserDirected = 2,
        ScenarioDirected = 3,
        Mixed = 4,
        Unassessed = 5,
    }
}

v2_u16_registry! {
    /// Origin/kind of the client actor (who performed an intervention), kept
    /// separate from [`SelectionOriginV1`] and from selection statistics.
    pub enum ActorKindV1 {
        Human = 1,
        AiAgent = 2,
        Cli = 3,
        Scenario = 4,
        System = 5,
    }
}

v2_u16_registry! {
    /// Kind of sidecar provenance record. Artificial genome interventions are
    /// explicitly excluded from natural mutation statistics.
    pub enum ProvenanceKindV1 {
        ArtificialGenomeInjection = 1,
        ArtificialGenomeReplacement = 2,
        EnvironmentEdit = 3,
    }
}

v2_u16_registry! {
    /// Extension-specific domain error codes carried in [`SimV2ErrorV1`].
    ///
    /// Only failures without a v1 [`SimErrorCode`] equivalent live here;
    /// everything else reuses the v1 code via [`SimV2ErrorCode::Core`].
    pub enum SimV2ExtensionCode {
        TargetBusyWithPendingLifecycle = 1,
        GenomeIsaIncompatible = 2,
        ApprovalRequired = 3,
        ApprovalInvalid = 4,
        ApprovalExpired = 5,
        ApprovalAlreadyUsed = 6,
        IdempotencyConflict = 7,
        CheckpointBeforeNotDurable = 8,
        EnvironmentOperationUnsupported = 9,
        ProposalExpired = 10,
    }
}
