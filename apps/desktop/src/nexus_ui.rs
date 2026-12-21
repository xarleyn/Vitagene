//! LAN control is opt-in. The dialog owns no simulation, socket or session key.

use std::net::{Ipv4Addr, SocketAddrV4};

use crate::lan::{Lan, LanAction, LanMode, LanServer, LanSnapshot};
use crate::*;

mod expansion;
mod view;
mod work;

#[cfg(test)]
#[path = "../tests/unit/nexus_tests.rs"]
mod tests;

const REFRESH: Duration = Duration::from_millis(250);
const CODE_DIGITS: usize = 8;
const MAX_ADDRESS: usize = "255.255.255.255:65535".len();
const ADDRESS: &str = "nexus-address";
const CODE: &str = "nexus-code";

#[derive(Default)]
pub(crate) struct Nexus {
    service: Lan,
    snapshot: LanSnapshot,
    refresh: Option<gpui::Task<()>>,
    form: JoinForm,
    focus: Option<&'static str>,
    confirm_side: Option<u8>,
    confirm_epoch: Option<u64>,
    inspected: usize,
}

#[derive(Default)]
struct JoinForm {
    address: String,
    code: String,
    selected: Option<LanServer>,
    select_all: Option<&'static str>,
    notice: Option<&'static str>,
}

impl JoinForm {
    fn select(&mut self, server: LanServer) {
        self.code.clear();
        self.selected = Some(server);
        self.notice = None;
        self.select_all = None;
    }

    fn is_selected(&self, server: &LanServer) -> bool {
        self.selected.as_ref().is_some_and(|selected| {
            selected.address == server.address && selected.name == server.name
        })
    }

    // Recheck both the address and the displayed fingerprint after discovery
    // updates. Never silently transfer a typed code to a different machine.
    fn reconcile(&mut self, servers: &[LanServer]) -> bool {
        if self.selected.is_none() || servers.iter().any(|server| self.is_selected(server)) {
            return false;
        }
        self.code.clear();
        self.selected = None;
        self.notice = Some("nexus.lost");
        true
    }

    fn probe(&mut self) -> Option<LanAction> {
        let address = self.address.parse::<SocketAddrV4>().ok().or_else(|| {
            let ip = self.address.parse::<Ipv4Addr>().ok()?;
            Some(SocketAddrV4::new(ip, vitagene_lan::DISCOVERY_PORT))
        });
        let Some(address) = address.filter(|addr| addr.port() != 0) else {
            self.notice = Some("nexus.manual_error");
            return None;
        };
        self.notice = None;
        self.selected = None;
        self.code.clear();
        Some(LanAction::Probe(address.to_string()))
    }

    fn join(&mut self, servers: &[LanServer]) -> Option<LanAction> {
        if self.reconcile(servers) {
            return None;
        }
        let selected = self.selected.as_ref()?;
        if self.code.len() != CODE_DIGITS || !self.code.bytes().all(|c| c.is_ascii_digit()) {
            self.notice = Some("nexus.code_error");
            return None;
        }
        self.notice = None;
        Some(LanAction::Join {
            server: selected.clone(),
            code: std::mem::take(&mut self.code),
        })
    }

    fn edit(&mut self, field: &'static str, key: &str, text: &str) {
        let address = field == ADDRESS;
        let buffer = if address {
            &mut self.address
        } else {
            &mut self.code
        };
        self.notice = None;
        let replace = self.select_all.take() == Some(field);
        match key {
            "delete" => buffer.clear(),
            "backspace" if replace => buffer.clear(),
            "backspace" => {
                buffer.pop();
            }
            _ => {
                let limit = if address { MAX_ADDRESS } else { CODE_DIGITS };
                let prefix = if replace || key == "paste" {
                    ""
                } else {
                    buffer.as_str()
                };
                let valid = !text.is_empty()
                    && prefix.len().saturating_add(text.len()) <= limit
                    && text
                        .bytes()
                        .all(|c| c.is_ascii_digit() || (address && matches!(c, b'.' | b':')));
                if valid {
                    *buffer = format!("{prefix}{text}");
                } else {
                    if replace || key == "paste" {
                        buffer.clear();
                    }
                    self.notice = Some(if address {
                        "nexus.manual_error"
                    } else {
                        "nexus.code_error"
                    });
                }
            }
        }
    }
}

impl Nexus {
    pub(crate) fn observe(&mut self, snapshot: LanSnapshot) {
        let changed =
            self.snapshot.mode != snapshot.mode || self.snapshot.grid_side != snapshot.grid_side;
        if changed
            || snapshot.expanding
            || self.snapshot.expansion_error != snapshot.expansion_error
        {
            self.confirm_side = None;
        }
        if changed {
            self.inspected = 0;
        }
        if self.snapshot.mode != snapshot.mode {
            self.form = JoinForm::default();
            self.focus = Some(a11y_ui::OVERLAY_ROOT_KEY);
        } else if changed
            || self.snapshot.expanding != snapshot.expanding
            || self.form.reconcile(&snapshot.servers)
        {
            self.focus = Some(a11y_ui::OVERLAY_ROOT_KEY);
        }
        self.snapshot = snapshot;
    }
}

impl DesktopRuntime {
    pub(crate) fn open_nexus(&mut self, cx: &mut Context<Self>) {
        if self.ui.overlay == Overlay::Nexus {
            self.close_overlay(cx);
            return;
        }
        self.ui.open_overlay(Overlay::Nexus);
        self.nexus.observe(self.nexus.service.snapshot());
        // Paused worlds have no animation pump. Poll only while viewing the panel.
        self.nexus.refresh = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH).await;
                let active = this.update(cx, |this, cx| {
                    if this.ui.overlay != Overlay::Nexus {
                        return false;
                    }
                    let next = this.nexus.service.snapshot();
                    if next != this.nexus.snapshot {
                        this.nexus.observe(next);
                        cx.notify();
                    }
                    true
                });
                if !matches!(active, Ok(true)) {
                    break;
                }
            }
        }));
        cx.notify();
    }

    pub(crate) fn sync_nexus_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ui.overlay != Overlay::Nexus {
            if self.last_rendered_overlay == Overlay::Nexus {
                self.nexus.form = JoinForm::default();
                self.nexus.confirm_side = None;
                self.nexus.inspected = 0;
                self.nexus.focus = None;
                self.nexus.refresh = None;
                self.nexus.snapshot = LanSnapshot::default();
            }
            return;
        }
        // The overlay manager captures the previous focus on first render.
        if self.last_rendered_overlay != Overlay::Nexus {
            self.nexus.focus = None;
            return;
        }
        if let Some(key) = self.nexus.focus.take() {
            a11y_ui::with_overlay_surface(|| {
                let kind = match key {
                    CODE => a11y_ui::ControlKind::TextInput,
                    expansion::OPEN | expansion::CANCEL => a11y_ui::ControlKind::Button,
                    _ => a11y_ui::ControlKind::Container,
                };
                let target = a11y_ui::a11y_focus_handle(cx, key, kind);
                window.focus(&target, cx);
            });
        }
    }

    fn network_command(&mut self, action: LanAction, cx: &mut Context<Self>) {
        self.nexus.service.dispatch(action);
        self.nexus.observe(self.nexus.service.snapshot());
        cx.notify();
    }

    fn submit_nexus(&mut self, field: &str, cx: &mut Context<Self>) {
        self.nexus.observe(self.nexus.service.snapshot());
        if self.nexus.snapshot.mode == LanMode::Searching {
            let action = if field == ADDRESS {
                self.nexus.form.probe()
            } else {
                self.nexus.form.join(&self.nexus.snapshot.servers)
            };
            if let Some(action) = action {
                self.network_command(action, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn nexus_input(
        &mut self,
        event: &KeyDownEvent,
        focused: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        if event.keystroke.key == "escape" && self.nexus.confirm_side.is_some() {
            self.nexus.cancel_expansion();
            cx.notify();
            return true;
        }
        let field = match focused {
            Some(ADDRESS) => ADDRESS,
            Some(CODE) if self.nexus.form.selected.is_some() => CODE,
            _ => return false,
        };
        let stroke = &event.keystroke;
        let key = stroke.key.as_str();
        let mods = stroke.modifiers;
        if key == "tab" || key == "escape" || mods.alt {
            self.nexus.form.select_all = None;
            return false;
        }
        if mods.control || mods.platform {
            if key.eq_ignore_ascii_case("v") {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.nexus.form.edit(field, "paste", text.trim());
                }
            } else if key.eq_ignore_ascii_case("a") {
                self.nexus.form.select_all = Some(field);
            } else {
                return false;
            }
        } else if key == "enter" {
            if !event.is_held {
                self.submit_nexus(field, cx);
            }
        } else {
            let text = stroke.key_char.as_deref().unwrap_or(key);
            if matches!(key, "backspace" | "delete") || text.chars().count() == 1 {
                self.nexus.form.edit(field, key, text);
            }
        }
        cx.notify();
        true
    }
}
