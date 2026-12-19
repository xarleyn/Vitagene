//! UI-local session state: language, adaptive panel layout, visual
//! preferences, onboarding, wizard, overlays, command palette and focus model.
//!
//! Nothing in this module talks to the simulation. Layout/session state can be
//! exercised headlessly and serialized to a deterministic local key=value
//! string for the current app session; it is never stored in the world,
//! checkpoint or `state_hash` (`docs/06` §6.4 invariant 9).

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use vitagene_protocol::CheckpointReason;
use vitagene_render::CellColorMode;

use crate::accessibility::{FOCUS_RING, MIN_HIT_AREA_PX};
use crate::ai_activity::{ActivityKindFilter, AiActivityFocus, AiActivityTab, TickWindow};
use crate::command_palette::CommandPaletteState;
use crate::game_modes::{GameMode, ScenarioId, SessionIntent, WizardBlock, WorldWizard};
use crate::i18n::Language;
use crate::onboarding::OnboardingState;
use crate::timeline::{TimelineTab, ValueMode};

mod layout;
mod metrics;
mod panels;
mod session;
mod transport;
#[allow(unused_imports)]
pub(crate) use layout::COMPACT_WORKSPACE_HEIGHT;
#[allow(unused_imports)]
pub(crate) use layout::COMPACT_WORKSPACE_WIDTH;
#[allow(unused_imports)]
pub(crate) use layout::DEFAULT_INSPECTOR_WIDTH;
#[allow(unused_imports)]
pub(crate) use layout::DEFAULT_TIMELINE_HEIGHT;
#[allow(unused_imports)]
pub(crate) use layout::EffectiveLayout;
#[allow(unused_imports)]
pub(crate) use layout::MAX_INSPECTOR_WIDTH;
#[allow(unused_imports)]
pub(crate) use layout::MAX_TIMELINE_HEIGHT;
#[allow(unused_imports)]
pub(crate) use layout::MAX_UI_SCALE_PERCENT;
#[allow(unused_imports)]
pub(crate) use layout::MIN_INSPECTOR_WIDTH;
#[allow(unused_imports)]
pub(crate) use layout::MIN_INSPECTOR_WORKSPACE_WIDTH;
#[allow(unused_imports)]
pub(crate) use layout::MIN_TIMELINE_HEIGHT;
#[allow(unused_imports)]
pub(crate) use layout::MIN_TIMELINE_WORKSPACE_HEIGHT;
#[allow(unused_imports)]
pub(crate) use layout::MIN_UI_SCALE_PERCENT;
#[allow(unused_imports)]
pub(crate) use layout::PanelLayout;
#[allow(unused_imports)]
pub(crate) use layout::VisualPrefs;
#[allow(unused_imports)]
use layout::*;
#[allow(unused_imports)]
pub(crate) use metrics::BASE_DRAG_HANDLE_PX;
#[allow(unused_imports)]
pub(crate) use metrics::BASE_ENERGY_BAR_PX;
#[allow(unused_imports)]
pub(crate) use metrics::BASE_FONT_BASE_PX;
#[allow(unused_imports)]
pub(crate) use metrics::BASE_FONT_LG_PX;
#[allow(unused_imports)]
pub(crate) use metrics::BASE_FONT_SM_PX;
#[allow(unused_imports)]
pub(crate) use metrics::BASE_FONT_XS_PX;
#[allow(unused_imports)]
pub(crate) use metrics::BASE_LEFT_RAIL_WIDTH_PX;
#[allow(unused_imports)]
pub(crate) use metrics::BASE_LINE_HEIGHT_XS_PX;
#[allow(unused_imports)]
pub(crate) use metrics::BASE_METRIC_ROW_PADDING_Y_PX;
#[allow(unused_imports)]
pub(crate) use metrics::BASE_RAIL_BUTTON_SIZE_PX;
#[allow(unused_imports)]
pub(crate) use metrics::BASE_REM_PX;
#[allow(unused_imports)]
pub(crate) use metrics::BASE_STATE_DOT_PX;
#[allow(unused_imports)]
pub(crate) use metrics::BASE_STATUS_BAR_HEIGHT_PX;
#[allow(unused_imports)]
pub(crate) use metrics::BASE_SWATCH_PX;
#[allow(unused_imports)]
pub(crate) use metrics::BASE_TOP_BAR_HEIGHT_PX;
#[allow(unused_imports)]
pub(crate) use metrics::BASE_VIEWPORT_INSET_PX;
#[allow(unused_imports)]
pub(crate) use metrics::MIN_DRAG_HANDLE_PX;
#[allow(unused_imports)]
pub(crate) use metrics::RESIZE_STEP_LOGICAL_PX;
#[allow(unused_imports)]
pub(crate) use metrics::UiMetrics;
#[allow(unused_imports)]
use metrics::*;
#[allow(unused_imports)]
pub(crate) use panels::InspectorSection;
#[allow(unused_imports)]
pub(crate) use panels::InspectorSectionState;
#[allow(unused_imports)]
pub(crate) use panels::PanelId;
#[allow(unused_imports)]
use panels::*;
#[allow(unused_imports)]
pub(crate) use session::FocusIndicator;
#[allow(unused_imports)]
pub(crate) use session::FocusModel;
#[allow(unused_imports)]
pub(crate) use session::FocusRegion;
#[allow(unused_imports)]
pub(crate) use session::GENOME_EDITOR_DEFAULT_HEIGHT_PX;
#[allow(unused_imports)]
pub(crate) use session::GENOME_EDITOR_DEFAULT_WIDTH_PX;
#[allow(unused_imports)]
pub(crate) use session::GENOME_EDITOR_MAX_HEIGHT_PX;
#[allow(unused_imports)]
pub(crate) use session::GENOME_EDITOR_MAX_WIDTH_PX;
#[allow(unused_imports)]
pub(crate) use session::GENOME_EDITOR_MIN_HEIGHT_PX;
#[allow(unused_imports)]
pub(crate) use session::GENOME_EDITOR_MIN_WIDTH_PX;
#[allow(unused_imports)]
pub(crate) use session::GenomeEditorBounds;
#[allow(unused_imports)]
pub(crate) use session::GenomeEditorWindowState;
#[allow(unused_imports)]
pub(crate) use session::Overlay;
#[allow(unused_imports)]
pub(crate) use session::UiSession;
#[allow(unused_imports)]
use session::*;
#[allow(unused_imports)]
pub(crate) use transport::SessionLoadError;
#[allow(unused_imports)]
pub(crate) use transport::default_session_path;
#[allow(unused_imports)]
pub(crate) use transport::load_session_file;
#[allow(unused_imports)]
pub(crate) use transport::save_session_file;
#[allow(unused_imports)]
pub(crate) use transport::session_path_for;
#[allow(unused_imports)]
use transport::*;
