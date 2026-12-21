use super::*;

// ---------------------------------------------------------------------------
// Errors: reuse core codes, version extension codes
// ---------------------------------------------------------------------------

/// Error code in v2 replies: either an existing v1 [`SimErrorCode`] or a
/// v2-only [`SimV2ExtensionCode`]. There is no parallel 23-code taxonomy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SimV2ErrorCode {
    Core(SimErrorCode),
    Extension(SimV2ExtensionCode),
}

impl SimV2ErrorCode {
    pub const fn core(code: SimErrorCode) -> Self {
        Self::Core(code)
    }

    pub const fn extension(code: SimV2ExtensionCode) -> Self {
        Self::Extension(code)
    }

    pub const fn core_code(self) -> Option<SimErrorCode> {
        match self {
            Self::Core(code) => Some(code),
            Self::Extension(_) => None,
        }
    }

    pub const fn extension_code(self) -> Option<SimV2ExtensionCode> {
        match self {
            Self::Core(_) => None,
            Self::Extension(code) => Some(code),
        }
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) {
        match self {
            Self::Core(code) => {
                enc.write_u8(0);
                enc.write_u16(code.as_u16());
            }
            Self::Extension(code) => {
                enc.write_u8(1);
                enc.write_u16(code.as_u16());
            }
        }
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let space = dec.read_u8()?;
        match space {
            0 => Ok(Self::Core(SimErrorCode::from_u16(dec.read_u16()?)?)),
            1 => Ok(Self::Extension(SimV2ExtensionCode::from_u16(
                dec.read_u16()?,
            )?)),
            other => Err(ProtocolError::InvalidEnumValue {
                name: "SimV2ErrorCodeSpace",
                value: other as u64,
            }),
        }
    }
}

impl fmt::Display for SimV2ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Core(code) => write!(f, "core:{code}"),
            Self::Extension(code) => write!(f, "extension:{code}"),
        }
    }
}

/// Domain/gateway error carried by v2 replies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimV2ErrorV1 {
    pub code: SimV2ErrorCode,
    pub retryable: bool,
    pub detail: String,
}

impl SimV2ErrorV1 {
    pub fn core(code: SimErrorCode, retryable: bool, detail: impl Into<String>) -> Self {
        Self {
            code: SimV2ErrorCode::Core(code),
            retryable,
            detail: detail.into(),
        }
    }

    pub fn extension(code: SimV2ExtensionCode, retryable: bool, detail: impl Into<String>) -> Self {
        Self {
            code: SimV2ErrorCode::Extension(code),
            retryable,
            detail: detail.into(),
        }
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.detail.len() > SIM_MAX_DETAIL_BYTES {
            return Err(ProtocolError::LengthLimitExceeded {
                field: "error.detail",
                actual: self.detail.len() as u64,
                limit: SIM_MAX_DETAIL_BYTES as u64,
            });
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        self.code.encode_into(enc);
        enc.write_bool(self.retryable);
        enc.write_str_u32(&self.detail, SIM_MAX_DETAIL_BYTES, "error.detail")
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let code = SimV2ErrorCode::decode_from(dec)?;
        let retryable = dec.read_bool()?;
        let detail = dec.read_string_u32(SIM_MAX_DETAIL_BYTES, "error.detail")?;
        let value = Self {
            code,
            retryable,
            detail,
        };
        value.validate()?;
        Ok(value)
    }
}
