#[allow(unused_imports)]
use super::*;

/// Collapsible/resizable panels owned by the UI layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PanelId {
    Inspector,
    Timeline,
    GenomeViewer,
    LiveDebugger,
    VisualEncoding,
    Onboarding,
}

impl PanelId {
    pub const COUNT: usize = 6;

    pub const ALL: [PanelId; Self::COUNT] = [
        PanelId::Inspector,
        PanelId::Timeline,
        PanelId::GenomeViewer,
        PanelId::LiveDebugger,
        PanelId::VisualEncoding,
        PanelId::Onboarding,
    ];

    pub const fn index(self) -> usize {
        match self {
            PanelId::Inspector => 0,
            PanelId::Timeline => 1,
            PanelId::GenomeViewer => 2,
            PanelId::LiveDebugger => 3,
            PanelId::VisualEncoding => 4,
            PanelId::Onboarding => 5,
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            PanelId::Inspector => "inspector",
            PanelId::Timeline => "timeline",
            PanelId::GenomeViewer => "genome_viewer",
            PanelId::LiveDebugger => "live_debugger",
            PanelId::VisualEncoding => "visual_encoding",
            PanelId::Onboarding => "onboarding",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            PanelId::Inspector => "panel.inspector",
            PanelId::Timeline => "panel.timeline",
            PanelId::GenomeViewer => "panel.genome_viewer",
            PanelId::LiveDebugger => "panel.live_debugger",
            PanelId::VisualEncoding => "panel.visual_encoding",
            PanelId::Onboarding => "panel.onboarding",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|panel| panel.id() == id)
    }
}

/// Collapsible section groups inside the right inspector panel.
///
/// Kept separate from [`PanelId`]: a panel can be hidden entirely via the
/// layout model while each inspector section still preserves its own
/// expand/collapse state independently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InspectorSection {
    Selection,
    GetCell,
    SimFrame,
    Camera,
    FrameSource,
    VisualEncoding,
    FieldOverlays,
    Bonds,
    GenomeViewer,
    LiveDebugger,
    Unavailable,
    Vm,
    Regulation,
    Energy,
    GasCycle,
}

impl InspectorSection {
    pub const COUNT: usize = 15;
    const PRE_GAS_COUNT: usize = 14;

    /// v1 layout mask length (before VIT-116 VM/Regulation/Energy sections).
    pub const LEGACY_COUNT: usize = 11;

    pub const ALL: [InspectorSection; Self::COUNT] = [
        InspectorSection::Selection,
        InspectorSection::GetCell,
        InspectorSection::SimFrame,
        InspectorSection::Camera,
        InspectorSection::FrameSource,
        InspectorSection::VisualEncoding,
        InspectorSection::FieldOverlays,
        InspectorSection::Bonds,
        InspectorSection::GenomeViewer,
        InspectorSection::LiveDebugger,
        InspectorSection::Unavailable,
        InspectorSection::Vm,
        InspectorSection::Regulation,
        InspectorSection::Energy,
        InspectorSection::GasCycle,
    ];

    // Display order is independent of the persistent collapse-bit indices.
    const DISPLAY: [Self; Self::COUNT] = [
        Self::GasCycle,
        Self::Selection,
        Self::GenomeViewer,
        Self::GetCell,
        Self::SimFrame,
        Self::Vm,
        Self::Regulation,
        Self::Energy,
        Self::LiveDebugger,
        Self::Unavailable,
        Self::VisualEncoding,
        Self::FieldOverlays,
        Self::Bonds,
        Self::Camera,
        Self::FrameSource,
    ];

    pub const fn index(self) -> usize {
        match self {
            InspectorSection::Selection => 0,
            InspectorSection::GetCell => 1,
            InspectorSection::SimFrame => 2,
            InspectorSection::Camera => 3,
            InspectorSection::FrameSource => 4,
            InspectorSection::VisualEncoding => 5,
            InspectorSection::FieldOverlays => 6,
            InspectorSection::Bonds => 7,
            InspectorSection::GenomeViewer => 8,
            InspectorSection::LiveDebugger => 9,
            InspectorSection::Unavailable => 10,
            InspectorSection::Vm => 11,
            InspectorSection::Regulation => 12,
            InspectorSection::Energy => 13,
            InspectorSection::GasCycle => 14,
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            InspectorSection::Selection => "selection",
            InspectorSection::GetCell => "getcell",
            InspectorSection::SimFrame => "simframe",
            InspectorSection::Camera => "camera",
            InspectorSection::FrameSource => "frame_source",
            InspectorSection::VisualEncoding => "visual_encoding",
            InspectorSection::FieldOverlays => "field_overlays",
            InspectorSection::Bonds => "bonds",
            InspectorSection::GenomeViewer => "genome_viewer",
            InspectorSection::LiveDebugger => "live_debugger",
            InspectorSection::Unavailable => "unavailable",
            InspectorSection::Vm => "vm",
            InspectorSection::Regulation => "regulation",
            InspectorSection::Energy => "energy",
            InspectorSection::GasCycle => "gas_cycle",
        }
    }

    pub const fn toggle_id(self) -> &'static str {
        match self {
            InspectorSection::Selection => "inspector-toggle-selection",
            InspectorSection::GetCell => "inspector-toggle-getcell",
            InspectorSection::SimFrame => "inspector-toggle-simframe",
            InspectorSection::Camera => "inspector-toggle-camera",
            InspectorSection::FrameSource => "inspector-toggle-frame-source",
            InspectorSection::VisualEncoding => "inspector-toggle-visual-encoding",
            InspectorSection::FieldOverlays => "inspector-toggle-field-overlays",
            InspectorSection::Bonds => "inspector-toggle-bonds",
            InspectorSection::GenomeViewer => "inspector-toggle-genome-viewer",
            InspectorSection::LiveDebugger => "inspector-toggle-live-debugger",
            InspectorSection::Unavailable => "inspector-toggle-unavailable",
            InspectorSection::Vm => "inspector-toggle-vm",
            InspectorSection::Regulation => "inspector-toggle-regulation",
            InspectorSection::Energy => "inspector-toggle-energy",
            InspectorSection::GasCycle => "inspector-toggle-gas",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            InspectorSection::Selection => "inspector.section.selection",
            InspectorSection::GetCell => "inspector.section.getcell",
            InspectorSection::SimFrame => "inspector.section.simframe",
            InspectorSection::Camera => "inspector.section.camera",
            InspectorSection::FrameSource => "inspector.section.frame_source",
            InspectorSection::VisualEncoding => "inspector.section.visual_encoding",
            InspectorSection::FieldOverlays => "inspector.section.field_overlays",
            InspectorSection::Bonds => "inspector.section.bonds",
            InspectorSection::GenomeViewer => "inspector.section.genome_viewer",
            InspectorSection::LiveDebugger => "inspector.section.live_debugger",
            InspectorSection::Unavailable => "inspector.section.unavailable",
            InspectorSection::Vm => "inspector.section.vm",
            InspectorSection::Regulation => "inspector.section.regulation",
            InspectorSection::Energy => "inspector.section.energy",
            InspectorSection::GasCycle => "gas.title",
        }
    }

    /// Verbose Unavailable/host blocks start collapsed; primary selection
    /// details and existing viewer/debugger content start expanded.
    pub const fn default_collapsed(self) -> bool {
        matches!(
            self,
            InspectorSection::FrameSource
                | InspectorSection::FieldOverlays
                | InspectorSection::Bonds
                | InspectorSection::Unavailable
        )
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|section| section.id() == id)
    }
}

/// Per-section expand/collapse flags persisted with the UI session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectorSectionState {
    order: [InspectorSection; InspectorSection::COUNT],
    pub(super) collapsed: [bool; InspectorSection::COUNT],
    // Transient selection defaults must not overwrite the saved world layout.
    auto_folded: [bool; InspectorSection::COUNT],
}

impl Default for InspectorSectionState {
    fn default() -> Self {
        Self::new()
    }
}

impl InspectorSectionState {
    pub fn new() -> Self {
        Self {
            order: InspectorSection::DISPLAY,
            collapsed: std::array::from_fn(|index| {
                InspectorSection::ALL[index].default_collapsed()
            }),
            auto_folded: [false; InspectorSection::COUNT],
        }
    }

    pub fn is_collapsed(&self, section: InspectorSection) -> bool {
        self.collapsed[section.index()] || self.auto_folded[section.index()]
    }

    pub fn rank(&self, section: InspectorSection) -> usize {
        self.order
            .iter()
            .position(|&s| s == section)
            .expect("complete inspector order")
    }

    pub fn move_to(&mut self, source: InspectorSection, target: InspectorSection) {
        let from = self.rank(source);
        let to = self.rank(target);
        if from < to {
            self.order[from..=to].rotate_left(1);
        } else if from > to {
            self.order[to..=from].rotate_right(1);
        }
    }

    pub(super) fn order_ids(&self) -> String {
        self.order.map(InspectorSection::id).join(",")
    }

    pub(super) fn restore_order(&mut self, value: &str) {
        let mut next = 0;
        for section in value
            .split(',')
            .filter_map(InspectorSection::from_id)
            .chain(InspectorSection::DISPLAY)
        {
            if !self.order[..next].contains(&section) {
                self.order[next] = section;
                next += 1;
            }
        }
    }

    /// Called only on crossing the world/cell boundary. Switching between
    /// selected cells keeps user-opened sections and the keyboard cursor.
    pub fn set_cell_context(&mut self, selected: bool) {
        self.auto_folded.fill(false);
        if selected {
            for section in [
                InspectorSection::Camera,
                InspectorSection::VisualEncoding,
                InspectorSection::FieldOverlays,
                InspectorSection::Bonds,
                InspectorSection::FrameSource,
                InspectorSection::LiveDebugger,
            ] {
                self.auto_folded[section.index()] = true;
            }
        }
    }

    pub fn set_collapsed(&mut self, section: InspectorSection, collapsed: bool) {
        self.auto_folded[section.index()] = false;
        self.collapsed[section.index()] = collapsed;
    }

    /// Toggles one section; returns the new collapsed state.
    pub fn toggle(&mut self, section: InspectorSection) -> bool {
        let next = !self.is_collapsed(section);
        self.set_collapsed(section, next);
        next
    }

    pub fn expand_all(&mut self) {
        self.auto_folded.fill(false);
        self.collapsed = [false; InspectorSection::COUNT];
    }

    pub fn collapse_all(&mut self) {
        self.auto_folded.fill(false);
        self.collapsed = [true; InspectorSection::COUNT];
    }

    pub fn all_collapsed(&self) -> bool {
        InspectorSection::ALL
            .into_iter()
            .all(|section| self.is_collapsed(section))
    }

    pub fn all_expanded(&self) -> bool {
        InspectorSection::ALL
            .into_iter()
            .all(|section| !self.is_collapsed(section))
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Deterministic bitmask in [`InspectorSection::ALL`] order (`1` = collapsed).
    pub fn mask(&self) -> String {
        self.collapsed
            .iter()
            .map(|collapsed| if *collapsed { '1' } else { '0' })
            .collect()
    }

    /// Restores a mask produced by [`mask`]. Validates the full mask before
    /// mutating state so malformed snapshots leave the session unchanged.
    pub fn restore_mask(&mut self, value: &str) -> Result<(), String> {
        let chars: Vec<char> = value.chars().collect();
        if !matches!(
            chars.len(),
            InspectorSection::COUNT
                | InspectorSection::PRE_GAS_COUNT
                | InspectorSection::LEGACY_COUNT
        ) {
            return Err(format!("invalid inspector_sections mask: {value}"));
        }
        if let Some(ch) = chars.iter().find(|ch| !matches!(ch, '0' | '1')) {
            return Err(format!("invalid inspector_sections character: {ch}"));
        }
        // The 11- and 14-bit legacy masks omit newer sections.
        for (index, section) in InspectorSection::ALL.into_iter().enumerate() {
            let collapsed = chars
                .get(index)
                .map(|ch| *ch == '1')
                .unwrap_or_else(|| section.default_collapsed());
            self.set_collapsed(section, collapsed);
        }
        Ok(())
    }
}
