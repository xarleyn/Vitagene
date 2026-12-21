//! ADR-0033. Physical pages of a single canonical snapshot section.
//! Never vary placement with local repository limits or compression.

use super::*;
use crate::{DEFAULT_MAX_RAW_OBJECT_BYTES, PAGED_SECTION_SCHEMA, supports_v2_section};
use std::collections::BTreeMap;

pub const PAGE_DATA_BYTES: usize = 4 * 1024 * 1024;
const HEADER_BYTES: usize = 2 + 8 + 4;
pub const MAX_PAGE_RAW_BYTES: u64 = (PAGE_DATA_BYTES + HEADER_BYTES) as u64;
pub const MAX_PAGED_SECTION_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_INSTRUCTION_HISTORY: usize = 8 * 1024 * 1024;
const MAX_PAGES: usize = MAX_PAGED_SECTION_BYTES as usize / PAGE_DATA_BYTES;
// Little-endian page keys must also sort numerically as byte strings.
const _: () = assert!(MAX_PAGES <= 256);

pub fn check_instruction_history_count(count: usize) -> Result<(), ProtocolError> {
    if count > MAX_INSTRUCTION_HISTORY {
        return Err(ProtocolError::LengthLimitExceeded {
            field: "long_state.cell_instructions",
            actual: count as u64,
            limit: MAX_INSTRUCTION_HISTORY as u64,
        });
    }
    Ok(())
}

/// Largest physical object for a field or organism section. Extended
/// instruction history additionally forces pages below the normal threshold.
pub fn largest_section_object(raw_bytes: u64) -> Result<u64, ProtocolError> {
    largest_stored_object(raw_bytes, false)
}

pub(super) fn largest_stored_object(
    raw_bytes: u64,
    force_pages: bool,
) -> Result<u64, ProtocolError> {
    if raw_bytes > MAX_PAGED_SECTION_BYTES {
        return Err(ProtocolError::LengthLimitExceeded {
            field: "paged section bytes",
            actual: raw_bytes,
            limit: MAX_PAGED_SECTION_BYTES,
        });
    }
    Ok(if force_pages || raw_bytes > DEFAULT_MAX_RAW_OBJECT_BYTES {
        raw_bytes.min(PAGE_DATA_BYTES as u64) + HEADER_BYTES as u64
    } else {
        raw_bytes
    })
}

fn invalid(detail: &str) -> ProtocolError {
    ProtocolError::InvalidPayload(format!("snapshot page: {detail}"))
}

pub(super) fn split(
    sections: &mut Vec<EncodedSection>,
    kind: ObjectKind,
    payload: &[u8],
) -> Result<(), ProtocolError> {
    let total = payload.len() as u64;
    largest_section_object(total)?;
    for (index, chunk) in payload.chunks(PAGE_DATA_BYTES).enumerate() {
        let index = index as u32;
        let mut enc = Encoder::with_capacity(HEADER_BYTES + chunk.len());
        enc.write_u16(PAGED_SECTION_SCHEMA);
        enc.write_u64(total);
        enc.write_u32(index);
        enc.write_raw(chunk);
        let bytes = enc.into_bytes();
        sections.push(EncodedSection {
            kind,
            schema_version: PAGED_SECTION_SCHEMA,
            logical_key: index.to_le_bytes().to_vec(),
            object_digest: compute_content_digest(kind, PAGED_SECTION_SCHEMA, &bytes),
            canonical_payload: bytes,
            required: true,
        });
    }
    Ok(())
}

/// Check shape before the repository materializes page payloads. A page
/// cannot be optional, mixed with a singleton or repeated under another key.
pub fn validate_page_descriptors(sections: &[SectionDescriptorV1]) -> Result<(), ProtocolError> {
    for kind in [
        ObjectKind::FieldTile,
        ObjectKind::EvolutionState,
        ObjectKind::SchedulerState,
    ] {
        let mut pages = 0usize;
        let mut singleton = false;
        for desc in sections.iter().filter(|s| s.kind == kind.as_u16()) {
            if desc.schema_version == V2_SCHEMA_VERSION {
                singleton = true;
            } else if desc.schema_version == PAGED_SECTION_SCHEMA {
                if !desc.required
                    || pages >= MAX_PAGES
                    || desc.logical_key != (pages as u32).to_le_bytes()
                {
                    return Err(invalid("noncanonical descriptor sequence"));
                }
                pages += 1;
            }
        }
        if pages > 0 && singleton {
            return Err(invalid("mixed page and singleton schemas"));
        }
    }
    Ok(())
}

/// The caller checks the inner section schema, canonical ordering, dimensions
/// and counter limits. Check every fragment before reserving the joined buffer.
pub(super) fn join(
    kind: ObjectKind,
    group: &[SectionDescriptorV1],
    payloads: &BTreeMap<(u16, Vec<u8>), Vec<u8>>,
) -> Result<Vec<u8>, ProtocolError> {
    if !supports_v2_section(kind, PAGED_SECTION_SCHEMA)
        || group.is_empty()
        || group.len() > MAX_PAGES
    {
        return Err(invalid("unsupported kind or page count"));
    }
    let mut parts = Vec::with_capacity(group.len());
    let mut total = 0;
    for (index, desc) in group.iter().enumerate() {
        let bytes = payloads.get(&(desc.kind, desc.logical_key.clone())).ok_or(
            ProtocolError::MissingSectionPayload {
                kind: desc.kind,
                key_len: desc.logical_key.len(),
            },
        )?;
        if bytes.len() as u64 > MAX_PAGE_RAW_BYTES {
            return Err(invalid("oversized object"));
        }
        let actual = compute_content_digest(kind, PAGED_SECTION_SCHEMA, bytes);
        if actual != desc.object_digest {
            return Err(ProtocolError::DigestMismatch {
                expected: desc.object_digest,
                actual,
            });
        }
        let mut dec = Decoder::new(bytes);
        if dec.read_u16()? != PAGED_SECTION_SCHEMA {
            return Err(invalid("schema mismatch"));
        }
        let length = dec.read_u64()?;
        largest_section_object(length)?;
        let length = length as usize;
        if index == 0 {
            total = length;
            if group.len() != total.div_ceil(PAGE_DATA_BYTES) {
                return Err(invalid("missing or excess fragment"));
            }
        }
        if length != total || dec.read_u32()? != index as u32 {
            return Err(invalid("inconsistent length or page number"));
        }
        let expected = (total - index * PAGE_DATA_BYTES).min(PAGE_DATA_BYTES);
        if dec.remaining() != expected {
            return Err(invalid("truncated or padded fragment"));
        }
        parts.push(dec.read_bytes(expected)?);
    }
    let mut joined = Vec::with_capacity(total);
    for part in parts {
        joined.extend_from_slice(part);
    }
    Ok(joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_and_registry_are_per_section() {
        let old_limit = DEFAULT_MAX_RAW_OBJECT_BYTES;
        assert_eq!(largest_section_object(old_limit).unwrap(), old_limit);
        assert_eq!(
            largest_section_object(old_limit + 1).unwrap(),
            MAX_PAGE_RAW_BYTES
        );
        assert_eq!(
            largest_section_object(MAX_PAGED_SECTION_BYTES).unwrap(),
            MAX_PAGE_RAW_BYTES
        );
        assert!(largest_section_object(MAX_PAGED_SECTION_BYTES + 1).is_err());
        for kind in ObjectKind::ALL {
            assert!(
                VersionRegistry::V1
                    .check(kind, PAGED_SECTION_SCHEMA)
                    .is_err()
            );
            assert_eq!(
                VersionRegistry::V2
                    .check(kind, PAGED_SECTION_SCHEMA)
                    .is_ok(),
                matches!(
                    kind,
                    ObjectKind::SchedulerState | ObjectKind::FieldTile | ObjectKind::EvolutionState
                )
            );
        }
    }

    #[test]
    fn descriptors_require_a_complete_ordered_sequence_of_mandatory_pages() {
        let mut sections = Vec::new();
        let kind = ObjectKind::FieldTile;
        let payload = vec![37; PAGE_DATA_BYTES + 5];
        split(&mut sections, kind, &payload).unwrap();
        let group: Vec<_> = sections.iter().map(EncodedSection::descriptor).collect();
        validate_page_descriptors(&group).unwrap();
        for (index, key) in [
            (0, vec![]),
            (0, vec![0]),
            (1, 0u32.to_le_bytes().to_vec()),
            (1, 2u32.to_le_bytes().to_vec()),
        ] {
            let mut bad = group.clone();
            bad[index].logical_key = key;
            assert!(validate_page_descriptors(&bad).is_err());
        }
        let mut bad = group.clone();
        bad.reverse();
        assert!(validate_page_descriptors(&bad).is_err());
        let mut bad = group.clone();
        bad[1].required = false;
        assert!(validate_page_descriptors(&bad).is_err());
        let mut bad = group.clone();
        bad[1].schema_version = V2_SCHEMA_VERSION;
        assert!(validate_page_descriptors(&bad).is_err());
        let mut payloads: BTreeMap<_, _> = sections
            .into_iter()
            .map(|s| ((s.kind.as_u16(), s.logical_key), s.canonical_payload))
            .collect();
        assert!(join(kind, &group, &payloads).unwrap() == payload);
        assert!(join(kind, &group[..1], &payloads).is_err());
        let key = (kind.as_u16(), group[1].logical_key.clone());
        let bytes = payloads.remove(&key).unwrap();
        assert!(matches!(
            join(kind, &group, &payloads),
            Err(ProtocolError::MissingSectionPayload { .. })
        ));
        for offset in [0, 2, 10, HEADER_BYTES, bytes.len()] {
            let mut bad = bytes.clone();
            if offset == bytes.len() {
                bad.push(0);
            } else {
                bad[offset] ^= 1;
            }
            let digest = compute_content_digest(kind, PAGED_SECTION_SCHEMA, &bad);
            payloads.insert(key.clone(), bad);
            assert!(matches!(
                join(kind, &group, &payloads),
                Err(ProtocolError::DigestMismatch { .. })
            ));
            if offset != HEADER_BYTES {
                let mut changed = group.clone();
                changed[1].object_digest = digest;
                assert!(join(kind, &changed, &payloads).is_err());
            }
        }
    }
}
