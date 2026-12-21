//! Golden vectors for `StateRootHash` v2 (SRH2-00..SRH2-08).
//!
//! The checked-in fixture pins roots, collection digests and the frozen v2
//! section descriptor hash. Changing expected values requires an explicit ADR
//! and root algorithm/domain version bump, never a silent re-baseline.

#[path = "common/srh2_vectors.rs"]
mod srh2_vectors;

use std::fs;
use std::path::PathBuf;

use serde_json::Value;
use vitagene_protocol::state_root_v2::{
    STATE_ROOT_V2_ALGORITHM_VERSION, STATE_ROOT_V2_COLLECTION_DOMAIN, STATE_ROOT_V2_DOMAIN,
    STATE_ROOT_V2_LEAF_DOMAIN,
};

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("state_root_v2_vectors.json")
}

#[test]
fn checked_in_state_root_v2_golden_vectors_match() {
    let text = fs::read_to_string(fixture_path()).expect("golden fixture present");
    let json: Value = serde_json::from_str(&text).expect("golden JSON valid");
    assert_eq!(json["schema"], "vitagene.state-root-v2.golden");
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["algorithm_version"], 2);
    assert_eq!(json["domains"]["root"], "vitagene-state-root-v2");
    assert_eq!(json["domains"]["leaf"], "vitagene-state-root-v2/leaf");
    assert_eq!(
        json["domains"]["collection"],
        "vitagene-state-root-v2/collection"
    );
    assert_eq!(
        json["domains"]["root"],
        std::str::from_utf8(STATE_ROOT_V2_DOMAIN).unwrap()
    );
    assert_eq!(
        json["domains"]["leaf"],
        std::str::from_utf8(STATE_ROOT_V2_LEAF_DOMAIN).unwrap()
    );
    assert_eq!(
        json["domains"]["collection"],
        std::str::from_utf8(STATE_ROOT_V2_COLLECTION_DOMAIN).unwrap()
    );
    assert_eq!(STATE_ROOT_V2_ALGORITHM_VERSION, 2);

    let expected_vectors = json["vectors"].as_array().expect("vectors array");
    let computed = srh2_vectors::computed_vectors();
    assert_eq!(expected_vectors.len(), computed.len());
    for (expected, actual) in expected_vectors.iter().zip(computed.iter()) {
        assert_eq!(expected["id"], actual.id);
        assert_eq!(expected["description"], actual.description);
        assert_eq!(expected["root"], actual.root);
        assert!(
            actual.root
                != expected["legacy_v2_section_state_hash"]
                    .as_str()
                    .unwrap_or(""),
            "root domain must differ from legacy VGSTATE1 section hash for {}",
            actual.id
        );
        if let Some(legacy) = &actual.legacy_v2_section_state_hash {
            assert_eq!(expected["legacy_v2_section_state_hash"], legacy.as_str());
        } else {
            assert!(expected["legacy_v2_section_state_hash"].is_null());
        }
        let expected_collections = expected["collections"].as_array().expect("collections");
        assert_eq!(expected_collections.len(), actual.collections.len());
        for (expected_collection, actual_collection) in
            expected_collections.iter().zip(actual.collections.iter())
        {
            assert_eq!(expected_collection["kind"], actual_collection.kind);
            assert_eq!(expected_collection["name"], actual_collection.name);
            assert_eq!(
                expected_collection["schema_version"],
                actual_collection.schema_version
            );
            assert_eq!(
                expected_collection["leaf_count"],
                actual_collection.leaf_count
            );
            assert_eq!(expected_collection["digest"], actual_collection.digest);
        }
    }

    // Layout vector SRH2-03 must equal the minimal logical root SRH2-00.
    let minimal = expected_vectors
        .iter()
        .find(|vector| vector["id"] == "SRH2-00")
        .unwrap();
    let chunked = expected_vectors
        .iter()
        .find(|vector| vector["id"] == "SRH2-03")
        .unwrap();
    assert_eq!(minimal["root"], chunked["root"]);
    assert_ne!(
        minimal["legacy_v2_section_state_hash"],
        chunked["legacy_v2_section_state_hash"]
    );
}
