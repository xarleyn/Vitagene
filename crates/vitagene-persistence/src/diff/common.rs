use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;

use super::{
    CollectionDiff, DiffChangeKind, DiffCollection, DiffEntry, DiffKey, DiffOptions, FieldChange,
};

pub const DEFAULT_DIFF_LIMIT: usize = 100;
pub const MAX_DIFF_LIMIT: usize = 10_000;
const MAX_DEBUG_CHARS: usize = 256;

pub(crate) fn field_path(prefix: &str, field: &str) -> String {
    if prefix.is_empty() {
        field.to_owned()
    } else {
        format!("{prefix}.{field}")
    }
}

pub(crate) fn field_modified(
    field: impl Into<String>,
    before: impl Into<String>,
    after: impl Into<String>,
) -> FieldChange {
    FieldChange::modified(field, before, after)
}

/// Bounded deterministic Debug summary. Large values keep a prefix plus a
/// content hash so two different large values never collapse to equal text.
pub fn summarize_value<T: Debug>(value: &T) -> String {
    let text = format!("{value:?}");
    if text.chars().count() <= MAX_DEBUG_CHARS {
        return text;
    }
    let prefix: String = text.chars().take(MAX_DEBUG_CHARS).collect();
    let hash = blake3::hash(text.as_bytes());
    format!(
        "{prefix}... (chars={}; blake3={})",
        text.chars().count(),
        hash.to_hex()
    )
}

fn summarize_bytes(bytes: &[u8]) -> String {
    let hash = blake3::hash(bytes);
    let prefix: String = bytes
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("");
    format!(
        "len={}; blake3={}; prefix={prefix}",
        bytes.len(),
        hash.to_hex()
    )
}

pub fn bytes_pair(a: &[u8], b: &[u8]) -> (String, String) {
    (summarize_bytes(a), summarize_bytes(b))
}

/// Pairs of deterministic summaries for unequal slices, including the first
/// differing index and the number of differing positions. Empty if equal.
pub fn slice_pair<T: PartialEq + Debug>(a: &[T], b: &[T]) -> (String, String) {
    if a == b {
        return (String::new(), String::new());
    }
    let max_len = a.len().max(b.len());
    let mut first_diff = None;
    let mut changed = 0usize;
    for index in 0..max_len {
        match (a.get(index), b.get(index)) {
            (Some(left), Some(right)) if left == right => {}
            (None, None) => {}
            _ => {
                changed += 1;
                if first_diff.is_none() {
                    first_diff = Some(index);
                }
            }
        }
    }
    let side = |slice: &[T]| {
        let Some(index) = first_diff else {
            return format!("len={}", slice.len());
        };
        let value = match slice.get(index) {
            Some(value) => summarize_value(value),
            None => "<missing>".to_owned(),
        };
        format!(
            "len={}; first_diff_index={index}; changed={changed}; value={value}",
            slice.len()
        )
    };
    (side(a), side(b))
}

pub(crate) fn push_generic_field<T: PartialEq + Debug>(
    out: &mut Vec<FieldChange>,
    field: impl Into<String>,
    left: &T,
    right: &T,
) {
    if left != right {
        out.push(field_modified(
            field,
            summarize_value(left),
            summarize_value(right),
        ));
    }
}

pub(crate) fn push_bytes_field(
    out: &mut Vec<FieldChange>,
    field: impl Into<String>,
    left: &[u8],
    right: &[u8],
) {
    if left != right {
        let (before, after) = bytes_pair(left, right);
        out.push(field_modified(field, before, after));
    }
}

pub(crate) fn push_slice_field<T: PartialEq + Debug>(
    out: &mut Vec<FieldChange>,
    field: impl Into<String>,
    left: &[T],
    right: &[T],
) {
    if left != right {
        let (before, after) = slice_pair(left, right);
        out.push(field_modified(field, before, after));
    }
}

/// Accumulates one collection diff with deterministic ordering and bounded
/// pagination. Summary counts always cover the full collection.
pub(crate) struct CollectionAccumulator {
    collection: DiffCollection,
    offset: usize,
    limit: usize,
    metadata: Vec<FieldChange>,
    added: usize,
    removed: usize,
    modified: usize,
    entries: Vec<DiffEntry>,
}

impl CollectionAccumulator {
    pub(crate) fn new(collection: DiffCollection, options: DiffOptions) -> Self {
        Self {
            collection,
            offset: options.offset,
            limit: options.effective_limit(),
            metadata: Vec::new(),
            added: 0,
            removed: 0,
            modified: 0,
            entries: Vec::new(),
        }
    }

    pub(crate) fn total_entries(&self) -> usize {
        self.added + self.removed + self.modified
    }

    pub(crate) fn push_entry(
        &mut self,
        key: DiffKey,
        change: DiffChangeKind,
        fields: Vec<FieldChange>,
    ) {
        let index = self.total_entries();
        match change {
            DiffChangeKind::Added => self.added += 1,
            DiffChangeKind::Removed => self.removed += 1,
            DiffChangeKind::Modified => self.modified += 1,
        }
        if index >= self.offset && self.entries.len() < self.limit {
            self.entries.push(DiffEntry {
                key,
                change,
                fields,
            });
        }
    }

    pub(crate) fn push_added(&mut self, key: DiffKey) {
        self.push_entry(key, DiffChangeKind::Added, Vec::new());
    }

    pub(crate) fn push_removed(&mut self, key: DiffKey) {
        self.push_entry(key, DiffChangeKind::Removed, Vec::new());
    }

    pub(crate) fn push_modified(&mut self, key: DiffKey, fields: Vec<FieldChange>) {
        if !fields.is_empty() {
            self.push_entry(key, DiffChangeKind::Modified, fields);
        }
    }

    pub(crate) fn metadata_field(
        &mut self,
        field: impl Into<String>,
        before: impl Into<String>,
        after: impl Into<String>,
    ) {
        self.metadata
            .push(FieldChange::modified(field, before, after));
    }

    /// Safety net against false equality: if a section/item is unequal but no
    /// explicit field diff was recorded, record a bounded fallback change.
    pub(crate) fn ensure_changed(
        &mut self,
        equal: bool,
        before: impl FnOnce() -> String,
        after: impl FnOnce() -> String,
    ) {
        if !equal && self.total_entries() == 0 && self.metadata.is_empty() {
            self.push_entry(
                DiffKey::Section,
                DiffChangeKind::Modified,
                vec![field_modified("unlisted_change", before(), after())],
            );
        }
    }

    pub(crate) fn finish(self) -> CollectionDiff {
        let total_entries = self.added + self.removed + self.modified;
        let has_more = self.offset.saturating_add(self.entries.len()) < total_entries;
        let changed = total_entries > 0 || !self.metadata.is_empty();
        CollectionDiff {
            collection: self.collection,
            changed,
            metadata: self.metadata,
            added: self.added,
            removed: self.removed,
            modified: self.modified,
            total_entries,
            entries: self.entries,
            offset: self.offset,
            limit: self.limit,
            has_more,
        }
    }
}

/// Deterministically diff two maps keyed by stable [`DiffKey`] values.
pub(crate) fn diff_keyed_maps<'a, T: PartialEq + Debug>(
    acc: &mut CollectionAccumulator,
    left: &BTreeMap<DiffKey, &'a T>,
    right: &BTreeMap<DiffKey, &'a T>,
    diff_fields: impl Fn(&T, &T) -> Vec<FieldChange>,
) {
    let keys: BTreeSet<&DiffKey> = left.keys().chain(right.keys()).collect();
    for key in keys {
        match (left.get(key), right.get(key)) {
            (Some(left_value), Some(right_value)) => {
                if *left_value != *right_value {
                    let mut fields = diff_fields(left_value, right_value);
                    if fields.is_empty() {
                        fields.push(field_modified(
                            "unlisted_change",
                            summarize_value(*left_value),
                            summarize_value(*right_value),
                        ));
                    }
                    acc.push_modified(key.clone(), fields);
                }
            }
            (Some(_), None) => acc.push_removed(key.clone()),
            (None, Some(_)) => acc.push_added(key.clone()),
            (None, None) => {}
        }
    }
}

macro_rules! diff_scalar_fields {
    ($left:expr, $right:expr, $prefix:expr, $out:expr, [$($field:ident),* $(,)?]) => {{
        $(
            if $left.$field != $right.$field {
                $out.push($crate::diff::common::field_modified(
                    $crate::diff::common::field_path($prefix, stringify!($field)),
                    $crate::diff::common::summarize_value(&$left.$field),
                    $crate::diff::common::summarize_value(&$right.$field),
                ));
            }
        )*
    }};
}

pub(crate) use diff_scalar_fields;
