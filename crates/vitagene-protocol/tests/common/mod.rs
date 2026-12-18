//! Shared deterministic fixture builders for Simulation Gateway protocol tests.

use vitagene_protocol::dto::GenomeV1;
use vitagene_protocol::manifest::CheckpointReason;
use vitagene_protocol::sim::*;
use vitagene_protocol::{BranchId, CheckpointId, Digest, WorldId};

pub const FIXTURE_REQUEST_ID: u128 = 0x0011_2233_4455_6677_8899_aabb_ccdd_eeff;
pub const FIXTURE_SESSION_ID: u128 = 0x0102_0304_0506_0708_090a_0b0c_0d0e_0f10;

pub fn world_id() -> WorldId {
    WorldId::from_bytes([0x11; 16])
}

pub fn branch_id() -> BranchId {
    BranchId::from_bytes([0x22; 16])
}

pub fn checkpoint_id(byte: u8) -> CheckpointId {
    CheckpointId::from_bytes([byte; 32])
}

pub fn digest(byte: u8) -> Digest {
    Digest::from_bytes([byte; 32])
}

pub fn genome() -> GenomeV1 {
    GenomeV1::new(1, vec![0xaa, 0xbb, 0xcc, 0xdd, 0x01, 0x02])
}

pub fn genome_ref() -> GenomeRefV1 {
    GenomeRefV1::from_genome(&genome())
}

pub fn snapshot_ref() -> SnapshotRefV1 {
    SnapshotRefV1 {
        world_epoch: 2,
        branch_id: branch_id(),
        tick: 100,
        revision: 7,
        snapshot_token: Some(vec![0xca, 0xfe, 0x01]),
    }
}

pub fn golden_request() -> SimRequestV1 {
    let mut request = SimRequestV1::command(
        FIXTURE_REQUEST_ID,
        FIXTURE_SESSION_ID,
        world_id(),
        branch_id(),
        2,
        7,
        SimCommandV1::Step(StepCommandV1 { count: 42 }),
    );
    request.expected_tick = Some(100);
    request.expected_revision = Some(7);
    request
}

pub fn golden_reply() -> SimReplyV1 {
    SimReplyV1 {
        request_id: FIXTURE_REQUEST_ID,
        message_type: CommandId::Restore.as_u16(),
        world_epoch: 3,
        branch_id: branch_id(),
        revision: 8,
        status: SimStatus::Completed,
        accepted_at_tick: Some(99),
        applied_at_tick: Some(100),
        effective_from_tick: Some(100),
        body: SimReplyBodyV1::Result(SimReplyResultV1::Restore(RestoreResultV1 {
            checkpoint_id: checkpoint_id(0xa5),
            branch_id: branch_id(),
            world_epoch: 3,
            tick: 100,
            revision: 8,
        })),
    }
}

pub fn golden_frame() -> SimFrameV1 {
    let cells = vec![
        FrameCellV1 {
            cell_id: 1,
            render_id: 101,
            x_q16_16: 65_536,
            y_q16_16: -65_536,
            vx_q16_16: 256,
            vy_q16_16: -256,
            radius_q16_16: 32_768,
            energy_q16_16: 51_200,
            kind: 1,
            visual_flags: 0x0003,
            phenotype_color_index: 2,
        },
        FrameCellV1 {
            cell_id: 2,
            render_id: 102,
            x_q16_16: 131_072,
            y_q16_16: 65_536,
            vx_q16_16: 0,
            vy_q16_16: 128,
            radius_q16_16: 24_576,
            energy_q16_16: 40_960,
            kind: 1,
            visual_flags: 0x0001,
            phenotype_color_index: 5,
        },
    ];
    let bonds = vec![FrameBondV1 {
        bond_id: 5,
        cell_a_id: 1,
        cell_b_id: 2,
        rest_length_q16_16: 65_536,
        strain_q16_16: -128,
        kind: 1,
        visual_flags: 0x0002,
    }];
    SimFrameV1 {
        schema_version: SIM_FRAME_SCHEMA_VERSION_V1,
        frame_id: 1,
        frame_kind: FrameKindV1::Full,
        base_frame_id: None,
        world_id: world_id(),
        branch_id: branch_id(),
        world_epoch: 2,
        revision: 7,
        tick: 100,
        summary: FrameSummaryV1 {
            cell_count: 2,
            bond_count: 1,
            field_tile_count: 0,
            state: SimState::Paused,
            speed_numerator: 1,
            speed_denominator: 1,
            sim_time_q32_32: 7_158_279_000,
            median_birth_depth_q16_16: Some(3 * 65_536),
            max_birth_depth: 5,
        },
        cells,
        bonds,
        field_tiles: Vec::new(),
    }
}

/// Convenience: a `CheckpointSummaryV1` with valid canonical fields.
pub fn checkpoint_summary(byte: u8, tick: u64) -> CheckpointSummaryV1 {
    CheckpointSummaryV1 {
        checkpoint_id: checkpoint_id(byte),
        world_id: world_id(),
        branch_id: branch_id(),
        tick,
        sim_time_q32_32: 1_000_000_000,
        reasons: vec![CheckpointReason::Manual],
        parent_checkpoint_id: None,
        engine_build_id: "vitagene-test-build".to_owned(),
        ruleset_hash: digest(0x44),
        isa_version: 1,
        snapshot_schema_version: 1,
        determinism_profile: "cpu-reference".to_owned(),
        state_hash: digest(0x55),
        section_count: 9,
        label: Some("golden".to_owned()),
        pinned: true,
    }
}
