//! Activity readout derived once per committed frame. No simulation queries.
use super::*;
use std::collections::{BTreeMap, HashMap};
use vitagene_protocol::sim::{FrameCellV1 as Cell, SimFrameV1};
use vitagene_render::ObservedBehavior as Behavior;

pub fn behavior(flags: u16) -> Option<Behavior> {
    if flags & Cell::ACTIVITY_AVAILABLE == 0 {
        return None;
    }
    Some(if flags & Cell::ALARM != 0 {
        Behavior::Signaling
    } else if flags & Cell::REGROWN != 0 {
        Behavior::Newborn
    } else if flags & Cell::CONTACT_FEED != 0 {
        Behavior::Feeding
    } else if flags & Cell::STRIKE != 0 {
        Behavior::Striking
    } else if flags & Cell::TOXIN_RELEASE != 0 {
        Behavior::ReleasingToxin
    } else if flags & Cell::DETOXIFICATION != 0 {
        Behavior::Detoxifying
    } else if flags & Cell::TOXIN_UPTAKE != 0 {
        Behavior::TakingUpToxin
    } else if flags & Cell::REINFORCED != 0 {
        Behavior::Reinforcing
    } else if flags & Cell::NEWBORN != 0 {
        Behavior::Newborn
    } else if flags & Cell::RECYCLE != 0 {
        Behavior::Recycling
    } else if flags & Cell::LIGHT_CAPTURE != 0 {
        Behavior::Photosynthesis
    } else if flags & Cell::TRANSFER != 0 {
        Behavior::Transporting
    } else if flags & Cell::LINKED != 0 {
        Behavior::Bonded
    } else {
        Behavior::Quiescent
    })
}

#[derive(Default)]
pub struct EcologyOverlay {
    pub colors: HashMap<u64, u8>,
    pub marks: Vec<(u64, u16)>,
    light: usize,
    feeding: usize,
    reinforcing: usize,
    alarm: usize,
    gaps: usize,
    regrown: usize,
    releasing: usize,
    taking_up: usize,
    detoxifying: usize,
    recycling: usize,
    transferring: usize,
    single: usize,
    groups: usize,
    largest: usize,
    anchor: Option<u64>,
    depth: u32,
}

impl EcologyOverlay {
    pub fn from_frame(frame: &SimFrameV1) -> Self {
        let mut result = Self {
            depth: frame.summary.max_birth_depth,
            ..Self::default()
        };
        for cell in &frame.cells {
            let f = cell.visual_flags;
            let Some(action) = behavior(f) else { continue };
            result.colors.insert(cell.cell_id, action.palette_slot());
            result.light += usize::from(f & Cell::LIGHT_CAPTURE != 0);
            result.feeding += usize::from(f & Cell::CONTACT_FEED != 0);
            result.reinforcing += usize::from(f & Cell::REINFORCED != 0);
            result.alarm += usize::from(f & Cell::ALARM != 0);
            result.gaps += usize::from(f & Cell::OPEN_GAP != 0);
            result.regrown += usize::from(f & Cell::REGROWN != 0);
            result.releasing += usize::from(f & Cell::TOXIN_RELEASE != 0);
            result.taking_up += usize::from(f & Cell::TOXIN_UPTAKE != 0);
            result.detoxifying += usize::from(f & Cell::DETOXIFICATION != 0);
            result.recycling += usize::from(f & Cell::RECYCLE != 0);
            result.transferring += usize::from(f & Cell::TRANSFER != 0);
            result.single += usize::from(f & Cell::LINKED == 0);
            if f & (Cell::STRIKE
                | Cell::NEWBORN
                | Cell::DAMAGED
                | Cell::ALARM
                | Cell::OPEN_GAP
                | Cell::REGROWN)
                != 0
            {
                result.marks.push((cell.cell_id, f));
            }
        }
        if result.colors.is_empty() {
            return result;
        }

        // Only vertices on an edge participate. Removal doubles as the visited set.
        let mut edges = BTreeMap::<u64, Vec<u64>>::new();
        for edge in &frame.bonds {
            edges
                .entry(edge.cell_a_id)
                .or_default()
                .push(edge.cell_b_id);
            edges
                .entry(edge.cell_b_id)
                .or_default()
                .push(edge.cell_a_id);
        }
        let mut pending = Vec::new();
        while let Some((&start, _)) = edges.first_key_value() {
            pending.push(start);
            let mut size = 0;
            while let Some(id) = pending.pop() {
                if let Some(adjacent) = edges.remove(&id) {
                    size += 1;
                    pending.extend(adjacent);
                }
            }
            result.groups += 1;
            if size > result.largest {
                result.largest = size;
                result.anchor = Some(start);
            }
        }
        result
    }
}

impl DesktopRuntime {
    pub(super) fn ecology_panel(&self, cx: &mut Context<Self>) -> Div {
        let shared = self.shared.borrow();
        let overlay = &shared.ecology;
        let lang = self.ui.language;
        let mut panel = div().flex().flex_col().gap_1().text_xs();
        let mut actions = div().flex().flex_wrap().items_center().gap_1();
        for (id, key, count, action, flag) in [
            (
                "jump-light",
                "life.light",
                overlay.light,
                Behavior::Photosynthesis,
                Cell::LIGHT_CAPTURE,
            ),
            (
                "jump-feed",
                "life.feeding",
                overlay.feeding,
                Behavior::Feeding,
                Cell::CONTACT_FEED,
            ),
            (
                "jump-defense",
                "life.reinforcing",
                overlay.reinforcing,
                Behavior::Reinforcing,
                Cell::REINFORCED,
            ),
            (
                "jump-alarm",
                "life.alarm",
                overlay.alarm,
                Behavior::Signaling,
                Cell::ALARM,
            ),
            (
                "jump-gap",
                "life.gap",
                overlay.gaps,
                Behavior::Repairing,
                Cell::OPEN_GAP,
            ),
            (
                "jump-regrown",
                "life.regrown",
                overlay.regrown,
                Behavior::Newborn,
                Cell::REGROWN,
            ),
            (
                "jump-release",
                "life.toxin_release",
                overlay.releasing,
                Behavior::ReleasingToxin,
                Cell::TOXIN_RELEASE,
            ),
            (
                "jump-uptake",
                "life.toxin_uptake",
                overlay.taking_up,
                Behavior::TakingUpToxin,
                Cell::TOXIN_UPTAKE,
            ),
            (
                "jump-detox",
                "life.detox",
                overlay.detoxifying,
                Behavior::Detoxifying,
                Cell::DETOXIFICATION,
            ),
            (
                "jump-recycle",
                "life.recycling",
                overlay.recycling,
                Behavior::Recycling,
                Cell::RECYCLE,
            ),
            (
                "jump-transfer",
                "life.transfer",
                overlay.transferring,
                Behavior::Transporting,
                Cell::TRANSFER,
            ),
            (
                "jump-colony",
                "life.colony",
                overlay.largest,
                Behavior::Bonded,
                Cell::LINKED,
            ),
        ] {
            if count == 0 && matches!(flag, Cell::ALARM | Cell::OPEN_GAP | Cell::REGROWN) {
                continue;
            }
            let color = GLOW_PALETTE[usize::from(action.palette_slot())].to_rgb_hex();
            let label = format!("{} {} {count}", action.glyph(), tr(lang, key));
            let hint = match flag {
                Cell::TOXIN_UPTAKE => tr(lang, "life.toxin_uptake.hint"),
                Cell::DETOXIFICATION => tr(lang, "life.detox.hint"),
                Cell::ALARM => tr(lang, "life.alarm.hint"),
                Cell::OPEN_GAP => tr(lang, "life.gap.hint"),
                Cell::REGROWN => tr(lang, "life.regrown.hint"),
                _ => label.clone(),
            };
            actions = actions.child(
                Self::compact_button_with_hint(
                    id,
                    label,
                    hint,
                    count > 0,
                    color,
                    cx,
                    move |this, _, cx| this.focus_activity(flag, cx),
                )
                .debug_selector(move || id.into())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            );
        }
        actions = actions.child(
            Self::compact_button_with_hint(
                "toggle-membranes",
                tr(lang, "life.membranes"),
                tr(lang, "life.membranes.hint"),
                shared.show_membranes,
                0x8af6e0,
                cx,
                |this, _, cx| {
                    let mut shared = this.shared.borrow_mut();
                    shared.show_membranes = !shared.show_membranes;
                    cx.notify();
                },
            )
            .debug_selector(|| "toggle-membranes".into())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
        );
        panel = panel.child(actions);
        panel
            .child(div().text_color(rgb(TEXT)).child(format!(
                "{} {} · {} {} · {} {}",
                tr(lang, "life.single"),
                overlay.single,
                tr(lang, "life.groups"),
                overlay.groups,
                tr(lang, "life.depth"),
                overlay.depth,
            )))
            .child(div().text_color(rgb(AMBER)).child(tr(lang, "life.window")))
    }

    fn focus_activity(&mut self, flag: u16, cx: &mut Context<Self>) {
        let Some(frame) = self.frames.current_frame.as_deref() else {
            return;
        };
        let target = if flag == Cell::LINKED {
            self.shared.borrow().ecology.anchor
        } else {
            let after = self
                .shared
                .borrow()
                .selection
                .as_ref()
                .map(SelectionState::cell_id);
            let mut matches = frame
                .cells
                .iter()
                .filter(|c| c.visual_flags & flag != 0)
                .map(|c| c.cell_id);
            let first = matches.next();
            if let (Some(start), Some(after)) = (first, after)
                && start <= after
            {
                matches.find(|&id| id > after).or(first)
            } else {
                first
            }
        };
        if let Some(id) = target {
            self.select_cell(id);
            if self.shared.borrow().camera.zoom() < 16.0 {
                self.shared.borrow_mut().camera.set_zoom(16.0);
            }
            self.focus_selection(cx);
        }
    }
}
