use super::*;
#[allow(unused_imports)]
use crate::*;

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{TestApp, TestAppWindow};
use vitagene_protocol::Digest;
use vitagene_protocol::sim::{
    BreakpointId, BreakpointResultV1, GenomeRefV1, GenomeResultV1, SimReplyResultV1,
    SubscriptionId, TraceSubscriptionV1,
};

use crate::demo_world::DemoWorld;

fn wait_for_playback(bridge: &SimBridge, expected: SimState) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let status = bridge.status();
        if status.state == expected && !status.pending_any() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "playback did not reach {expected:?}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn open_onboarding_desktop() -> (TestApp, TestAppWindow<VitageneDesktop>) {
    let mut app = TestApp::new();
    let mut window = app.open_window(|window, cx| {
        VitageneDesktop::new_for_test(window, cx, SimBridge::spawn_demo(4))
    });
    window.update(|view, _, _| {
        view.poll_requested = false;
        wait_for_playback(&view.bridge, SimState::Paused);
    });
    window.draw();
    (app, window)
}

fn close_onboarding_desktop(app: &mut TestApp, window: TestAppWindow<VitageneDesktop>) {
    drop(window);
    app.update(|cx| cx.shutdown());
}

#[test]
fn onboarding_blocked_show_me_is_ui_only_and_has_no_world_side_effects() {
    let (mut app, mut window) = open_onboarding_desktop();
    window.update(|view, _window, cx| {
        let before_status = view.bridge.status();
        let before_pending = before_status.pending_any();

        // Without a frame, selection-dependent and persistence steps are
        // explicitly Blocked with a reason instead of pretending to work.
        assert_eq!(
            view.onboarding_step_block(OnboardingStep::ControlExperiment),
            Some(OnboardingBlock::NoFrame)
        );
        assert_eq!(
            view.onboarding_step_block(OnboardingStep::TraceDebug),
            Some(OnboardingBlock::NoFrame)
        );
        assert_eq!(
            view.onboarding_step_block(OnboardingStep::CheckpointBranch),
            Some(OnboardingBlock::NoFrame)
        );
        assert_eq!(
            view.onboarding_step_block(OnboardingStep::EnvironmentExperiment),
            Some(OnboardingBlock::NoFrame)
        );
        assert_eq!(
            view.onboarding_step_block(OnboardingStep::LaunchObserve),
            None
        );
        let reason_en = view
            .onboarding_block_text(OnboardingStep::ControlExperiment)
            .expect("blocked reason");
        assert!(reason_en.contains("Unavailable") || reason_en.contains("Blocked"));
        assert!(!reason_en.contains("⟦missing:"));
        view.set_language(Language::Ru, cx);
        let reason_ru = view
            .onboarding_block_text(OnboardingStep::ControlExperiment)
            .expect("blocked reason ru");
        assert!(!reason_ru.contains("⟦missing:"));
        assert!(!reason_ru.contains("⟦EN fallback:"));
        assert_ne!(reason_en, reason_ru);
        view.set_language(Language::En, cx);

        // Show me opens/focuses the relevant UI target for every step; it
        // must not issue bridge commands or mutate world/hash state.
        view.show_onboarding_step(OnboardingStep::LaunchObserve, cx);
        assert_eq!(view.ui.overlay, Overlay::None);
        assert_eq!(view.ui.focus.focused(), FocusRegion::Viewport);

        view.show_onboarding_step(OnboardingStep::ControlExperiment, cx);
        assert_eq!(view.ui.overlay, Overlay::None);
        assert_eq!(view.ui.focus.focused(), FocusRegion::Inspector);
        assert_eq!(view.ui.inspector_section_focus, InspectorSection::GetCell);
        assert!(!view.ui.layout.is_collapsed(PanelId::Inspector));
        assert!(
            !view
                .ui
                .is_inspector_section_collapsed(InspectorSection::GetCell)
        );
        assert!(
            !view
                .ui
                .is_inspector_section_collapsed(InspectorSection::GenomeViewer)
        );

        view.show_onboarding_step(OnboardingStep::TraceDebug, cx);
        assert_eq!(view.ui.focus.focused(), FocusRegion::Inspector);
        assert_eq!(
            view.ui.inspector_section_focus,
            InspectorSection::LiveDebugger
        );
        assert!(
            !view
                .ui
                .is_inspector_section_collapsed(InspectorSection::LiveDebugger)
        );

        view.show_onboarding_step(OnboardingStep::CheckpointBranch, cx);
        assert_eq!(view.ui.overlay, Overlay::Checkpoints);
        assert_eq!(view.ui.focus.focused(), FocusRegion::Overlay);

        view.show_onboarding_step(OnboardingStep::GenomeLab, cx);
        assert_eq!(view.ui.overlay, Overlay::GenomeLab);
        assert_eq!(view.ui.focus.focused(), FocusRegion::Overlay);

        view.show_onboarding_step(OnboardingStep::EnvironmentExperiment, cx);
        assert_eq!(view.ui.overlay, Overlay::Interventions);
        assert_eq!(view.ui.focus.focused(), FocusRegion::Overlay);

        let after_status = view.bridge.status();
        assert_eq!(after_status.pending_any(), before_pending);
        assert_eq!(after_status.state, before_status.state);
        assert_eq!(after_status.tick, before_status.tick);
        assert_eq!(after_status.revision, before_status.revision);
        assert_eq!(after_status.world_id, before_status.world_id);
        assert_eq!(after_status.branch_id, before_status.branch_id);
        assert_eq!(after_status.world_epoch, before_status.world_epoch);
        assert!(!after_status.pending_any());
    });
    window.draw();
    close_onboarding_desktop(&mut app, window);
}

#[test]
fn onboarding_real_ui_events_complete_steps_and_update_blocked_state() {
    let (mut app, mut window) = open_onboarding_desktop();
    window.update(|view, _window, cx| {
        // Real Playback command completes step 1.
        assert_eq!(view.bridge.status().state, SimState::Paused);
        view.toggle_play_inner(cx);
        wait_for_playback(&view.bridge, SimState::Running);
        assert!(
            view.ui
                .onboarding
                .is_completed(OnboardingStep::LaunchObserve)
        );
        // The UI-only assertions below compare two complete bridge snapshots.
        view.toggle_play_inner(cx);
        wait_for_playback(&view.bridge, SimState::Paused);

        // Real GetGenome/Genome result completes step 2.
        view.apply_genome_result(GenomeResultV1 {
            genome: GenomeRefV1::new(1, Digest::from_bytes([0x42; 32])),
            genome_bytes: vec![0x56, 0x47, 0x45, 0x4e, 0x01, 0x00],
        });
        assert!(
            view.ui
                .onboarding
                .is_completed(OnboardingStep::ControlExperiment)
        );

        // Real debug replies complete trace + breakpoint (both required).
        let cell_id = 42;
        view.live_debugger.mode = TraceMode::Summary;
        view.live_debugger.subscription_cell = Some(cell_id);
        view.live_debugger.pending_debug.push((
            11,
            PendingDebugAction::SubscribeTrace {
                cell_id,
                mode: TraceMode::Summary,
            },
        ));
        view.handle_debug_reply(DebugReply {
            request_id: 11,
            result: Ok(Some(SimReplyResultV1::TraceSubscription(
                TraceSubscriptionV1 {
                    subscription_id: SubscriptionId(9),
                    capacity: 64,
                },
            ))),
        });
        assert!(!view.ui.onboarding.is_completed(OnboardingStep::TraceDebug));
        assert_eq!(
            view.ui
                .onboarding
                .requirement_progress(OnboardingStep::TraceDebug),
            (1, 2)
        );
        let spec = BreakpointSpecV1::Fault { cell_id };
        view.live_debugger.pending_debug.push((
            12,
            PendingDebugAction::AddBreakpoint {
                spec,
                enabled: true,
            },
        ));
        view.handle_debug_reply(DebugReply {
            request_id: 12,
            result: Ok(Some(SimReplyResultV1::Breakpoint(BreakpointResultV1 {
                breakpoint_id: BreakpointId(5),
            }))),
        });
        assert!(view.ui.onboarding.is_completed(OnboardingStep::TraceDebug));

        // Inject a frame and select a cell: the selection-dependent steps
        // become available instead of blocked.
        let world = DemoWorld::new(4);
        let frame = Arc::new(world.build_frame(1, 0, 0, SimState::Paused, 1, 1));
        view.accept_delivery(
            FrameDelivery {
                frame: Arc::clone(&frame),
                gap: None,
            },
            false,
            Instant::now(),
        );
        let id = frame.cells[0].cell_id;
        view.select_cell(id);
        assert_eq!(
            view.onboarding_step_block(OnboardingStep::ControlExperiment),
            None
        );
        assert_eq!(view.onboarding_step_block(OnboardingStep::TraceDebug), None);

        // Demo bridge has no checkpoint repository: step 4 is blocked honestly.
        assert_eq!(
            view.onboarding_step_block(OnboardingStep::CheckpointBranch),
            Some(OnboardingBlock::CheckpointUnavailable)
        );
        let reason = view
            .onboarding_block_text(OnboardingStep::CheckpointBranch)
            .expect("checkpoint reason");
        assert!(reason.contains("Unavailable"));
        // Synthetic fallback has no v2 host execution: step 6 is blocked honestly.
        assert_eq!(
            view.onboarding_step_block(OnboardingStep::EnvironmentExperiment),
            Some(OnboardingBlock::V2Unavailable)
        );

        // Show me for blocked steps still only changes UI focus/overlay.
        let before = view.bridge.status();
        view.show_onboarding_step(OnboardingStep::CheckpointBranch, cx);
        assert_eq!(view.ui.overlay, Overlay::Checkpoints);
        view.show_onboarding_step(OnboardingStep::EnvironmentExperiment, cx);
        assert_eq!(view.ui.overlay, Overlay::Interventions);
        assert_eq!(view.bridge.status(), before);
    });
    window.draw();
    close_onboarding_desktop(&mut app, window);
}
