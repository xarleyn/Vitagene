//! GPUI rendering and desktop wiring for Genome Lab (VIT-70).
//!
//! Rendering follows the v0 design tokens from `main.rs` / docs/06 §6.6:
//! flat panels, cyan focus/accent, glyph + text statuses (never color-only)
//! and a modal card with an explicit close button. All mutations are routed
//! through the pure state machine in [`crate::genome_lab`].

#[allow(unused_imports)]
use super::*;

use vitagene_genome::Opcode;
use vitagene_genome_lab::{ConstantDiffKind, GeneDiffKind, InstructionChangeKind};
use vitagene_protocol::sim::SimErrorCode;
use vitagene_protocol::sim_v2::{
    ActorId, SelectionOriginV1, SimV2ErrorCode, SimV2ExtensionCode, SimV2ReplyBodyV1,
    SimV2ReplyResultV1, SimV2RequestPayloadV1,
};

use crate::genome_lab::{
    ApplyBlock, ApplyTargetChoice, ApplyWorldContext, ApprovalUiStatus, CompareSource,
    GenomeLabTab, SandboxFaultView, SandboxFixture, SelectedCellContext, ValidationView,
};
use crate::interventions::LOCAL_ACTOR_ID;
use crate::sim_bridge::{V2BridgeError, V2BridgeResult, V2Reply};

mod actions;
mod apply_ui;
mod compare;
mod documents;
mod documents_ui;
mod editor;
mod editor_surface;
mod explorer;
mod helpers;
mod navigation;
mod overlay;
mod sandbox;
mod status;
mod workspace;
#[allow(unused_imports)]
use actions::*;
#[allow(unused_imports)]
use apply_ui::*;
#[allow(unused_imports)]
use compare::*;
#[allow(unused_imports)]
use documents::*;
#[allow(unused_imports)]
pub(crate) use documents_ui::LabPopup;
#[allow(unused_imports)]
use editor::*;
#[cfg(test)]
pub(crate) use editor_surface::LAB_EDITOR_VIEWPORT_HEIGHT_PX;
#[allow(unused_imports)]
use editor_surface::*;
#[allow(unused_imports)]
pub(crate) use editor_surface::{LabEditorState, LabFocusTarget, LabInputEvent, LabInputId};
#[allow(unused_imports)]
use explorer::*;
#[allow(unused_imports)]
use helpers::*;
#[allow(unused_imports)]
pub(crate) use helpers::{apply_block_from_v2_error, lab_button_style};
#[allow(unused_imports)]
use navigation::*;
#[allow(unused_imports)]
pub(crate) use navigation::{
    MAX_LAB_OPCODE_ROWS, OpcodePaletteModel, opcode_category_label, opcode_tooltip,
};
#[allow(unused_imports)]
use overlay::*;
#[allow(unused_imports)]
use sandbox::*;
#[allow(unused_imports)]
use workspace::*;
#[allow(unused_imports)]
pub(crate) use workspace::{
    LAB_WORKSPACE_DRAWER_MAX_HEIGHT_PX, LAB_WORKSPACE_INSPECTOR_WIDTH_PX,
    LAB_WORKSPACE_NARROW_WIDTH_PX, LAB_WORKSPACE_NAV_WIDTH_PX, LAB_WORKSPACE_STATUS_SLOT_HEIGHT_PX,
    LabWorkspaceDrawer, LabWorkspaceLayout, lab_detached_available_width,
    lab_overlay_available_width,
};
