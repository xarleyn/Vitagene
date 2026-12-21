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

pub(crate) fn finish_expansion(error: Option<String>) {
    client().finish_expansion(error);
}

impl crate::DesktopRuntime {
    pub(crate) fn expand_nexus_world(&mut self, cx: &mut gpui::Context<Self>) {
        use crate::sim_bridge::{BridgeCommand, CommandOutcome};
        let Some(side) = client().start_expansion() else {
            return;
        };
        let epoch = self.bridge.status().world_epoch;
        let result = epoch
            .ok_or("Подождите первого кадра мира".to_string())
            .and_then(|epoch| {
                match self
                    .bridge
                    .command(BridgeCommand::ExpandWorld { side, epoch })
                {
                    Ok(CommandOutcome::Queued) => Ok(()),
                    Ok(_) => Err("Дождитесь завершения предыдущей команды".into()),
                    Err(error) => Err(error.detail),
                }
            });
        if let Err(message) = result {
            finish_expansion(Some(message));
        }
        self.poll_requested = true;
        cx.notify();
    }
}
