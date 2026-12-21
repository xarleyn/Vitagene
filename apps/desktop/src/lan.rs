//! One LAN session follows the active simulation across world switches.
use std::sync::{Arc, OnceLock};
use vitagene_scheduler::SimHost;

pub(crate) use vitagene_lan::{LanAction, LanMode, LanNode, LanServer, LanSnapshot};

#[derive(Clone, Copy, Default)]
pub(crate) struct Lan;

fn client() -> &'static Arc<vitagene_lan::Client> {
    static INSTANCE: OnceLock<Arc<vitagene_lan::Client>> = OnceLock::new();
    INSTANCE.get_or_init(|| Arc::new(vitagene_lan::Client::default()))
}

pub(crate) fn attach(host: &SimHost) {
    host.set_region_source(Some(client().clone()));
}

impl Lan {
    pub(crate) fn dispatch(&self, action: LanAction) {
        client().dispatch(action);
    }

    pub(crate) fn snapshot(&self) -> LanSnapshot {
        client().snapshot()
    }
}
