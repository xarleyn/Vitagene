use super::*;

/// `GetCapabilities` result: protocol/schema versions and explicit v1 limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapabilitiesV1 {
    pub protocol_major: u16,
    pub protocol_minor: u16,
    pub message_schema_version: u16,
    pub frame_schema_version: u16,
    pub event_schema_version: u16,
    pub max_step_count: u32,
    pub default_page_limit: u32,
    pub max_page_limit: u32,
    pub max_trace_cells: u16,
    pub default_trace_ring_capacity: u32,
    pub max_trace_ring_capacity: u32,
    pub max_frame_cells: u32,
    pub max_frame_bytes: u64,
    pub supports_delta_frames: bool,
    pub supports_intra_instruction_step: bool,
    pub supports_breakpoints: bool,
    pub supports_trace: bool,
}

impl CapabilitiesV1 {
    /// Capabilities matching this v1 codec's constants.
    pub const fn v1() -> Self {
        Self {
            protocol_major: SIM_PROTOCOL_MAJOR_V1,
            protocol_minor: SIM_PROTOCOL_MINOR_V1,
            message_schema_version: SIM_MESSAGE_SCHEMA_VERSION_V1,
            frame_schema_version: SIM_FRAME_SCHEMA_VERSION_V1,
            event_schema_version: SIM_EVENT_SCHEMA_VERSION_V1,
            max_step_count: SIM_MAX_STEP_COUNT,
            default_page_limit: SIM_DEFAULT_PAGE_LIMIT,
            max_page_limit: SIM_MAX_PAGE_LIMIT,
            max_trace_cells: SIM_MAX_TRACE_CELLS as u16,
            default_trace_ring_capacity: SIM_DEFAULT_TRACE_RING_CAPACITY,
            max_trace_ring_capacity: SIM_MAX_TRACE_RING_CAPACITY,
            max_frame_cells: SIM_MAX_FRAME_CELLS as u32,
            max_frame_bytes: SIM_MAX_FRAME_BYTES as u64,
            supports_delta_frames: false,
            supports_intra_instruction_step: false,
            supports_breakpoints: true,
            supports_trace: true,
        }
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.protocol_major != SIM_PROTOCOL_MAJOR_V1
            || self.protocol_minor != SIM_PROTOCOL_MINOR_V1
            || self.message_schema_version != SIM_MESSAGE_SCHEMA_VERSION_V1
            || self.frame_schema_version != SIM_FRAME_SCHEMA_VERSION_V1
            || self.event_schema_version != SIM_EVENT_SCHEMA_VERSION_V1
        {
            return Err(ProtocolError::InvalidPayload(
                "capabilities must declare the v1 protocol/schema versions".to_owned(),
            ));
        }
        if self.max_step_count == 0
            || self.default_page_limit == 0
            || self.max_page_limit == 0
            || self.default_page_limit > self.max_page_limit
            || self.max_page_limit > SIM_MAX_PAGE_LIMIT
            || self.max_trace_cells == 0
            || u32::from(self.max_trace_cells) > SIM_MAX_TRACE_CELLS as u32
            || self.default_trace_ring_capacity == 0
            || self.max_trace_ring_capacity < self.default_trace_ring_capacity
            || self.max_trace_ring_capacity > SIM_MAX_TRACE_RING_CAPACITY
            || self.max_frame_cells == 0
            || self.max_frame_cells > SIM_MAX_FRAME_CELLS as u32
            || self.max_frame_bytes == 0
            || self.max_frame_bytes > SIM_MAX_FRAME_BYTES as u64
        {
            return Err(ProtocolError::InvalidPayload(
                "capabilities limits are inconsistent".to_owned(),
            ));
        }
        if self.supports_delta_frames || self.supports_intra_instruction_step {
            return Err(ProtocolError::InvalidPayload(
                "v1 does not support delta frames or intra-instruction stepping".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) fn encode_into(&self, enc: &mut Encoder) -> Result<(), ProtocolError> {
        self.validate()?;
        enc.write_u16(self.protocol_major);
        enc.write_u16(self.protocol_minor);
        enc.write_u16(self.message_schema_version);
        enc.write_u16(self.frame_schema_version);
        enc.write_u16(self.event_schema_version);
        enc.write_u32(self.max_step_count);
        enc.write_u32(self.default_page_limit);
        enc.write_u32(self.max_page_limit);
        enc.write_u16(self.max_trace_cells);
        enc.write_u32(self.default_trace_ring_capacity);
        enc.write_u32(self.max_trace_ring_capacity);
        enc.write_u32(self.max_frame_cells);
        enc.write_u64(self.max_frame_bytes);
        enc.write_bool(self.supports_delta_frames);
        enc.write_bool(self.supports_intra_instruction_step);
        enc.write_bool(self.supports_breakpoints);
        enc.write_bool(self.supports_trace);
        Ok(())
    }

    pub(crate) fn decode_from(dec: &mut Decoder<'_>) -> Result<Self, ProtocolError> {
        let value = Self {
            protocol_major: dec.read_u16()?,
            protocol_minor: dec.read_u16()?,
            message_schema_version: dec.read_u16()?,
            frame_schema_version: dec.read_u16()?,
            event_schema_version: dec.read_u16()?,
            max_step_count: dec.read_u32()?,
            default_page_limit: dec.read_u32()?,
            max_page_limit: dec.read_u32()?,
            max_trace_cells: dec.read_u16()?,
            default_trace_ring_capacity: dec.read_u32()?,
            max_trace_ring_capacity: dec.read_u32()?,
            max_frame_cells: dec.read_u32()?,
            max_frame_bytes: dec.read_u64()?,
            supports_delta_frames: dec.read_bool()?,
            supports_intra_instruction_step: dec.read_bool()?,
            supports_breakpoints: dec.read_bool()?,
            supports_trace: dec.read_bool()?,
        };
        value.validate()?;
        Ok(value)
    }
}
