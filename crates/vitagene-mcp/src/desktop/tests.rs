use super::*;
use vitagene_scheduler::default_genesis_simulation;

fn request(client: &Adapter, name: &str, args: Value) -> Value {
    client
        .call_tool(name, args.as_object())
        .unwrap()
        .structured_content
        .unwrap()
}

fn call(client: &Adapter, name: &str, args: Value) -> Value {
    let v = request(client, name, args);
    assert_eq!(v["ok"], true, "{name}: {v}");
    v["data"].clone()
}

#[test]
fn desktop_follows_the_real_host_preserves_ui_events_and_fences_old_commands() {
    let dir = std::env::temp_dir().join(format!("vg-route-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let client = || {
        let options = ControlOptions {
            enabled: true,
            data_dir: Some(dir.clone()),
            ..Default::default()
        };
        let world = crate::spawn_built_world(
            &Default::default(),
            99,
            0,
            dir.join(format!(
                "lab-{}",
                NEXT_SESSION.fetch_add(1, Ordering::Relaxed)
            )),
            true,
        )
        .unwrap();
        let mut adapter = Adapter::with_control_config(
            world.gateway,
            world.meta,
            GovernanceConfig::default(),
            options,
        )
        .unwrap();
        adapter.route = Some(Route::new(dir.clone()));
        adapter
    };
    let a = client();
    assert_eq!(
        call(&a, "get_world_summary", json!({}))["world_meta"]["seed"],
        99
    );
    call(&a, "step_world", json!({"ticks":7}));
    let host = Arc::new(SimHost::spawn(default_genesis_simulation().unwrap()).unwrap());
    let link = DesktopLink::bind(&host, &dir).unwrap();
    assert_eq!(
        request(&a, "step_world", json!({"ticks":15}))["error"]["code"],
        "StaleSnapshot"
    );
    let b = client();
    for client in [&a, &b] {
        let summary = call(client, "get_world_summary", json!({}));
        assert_eq!(summary["world_meta"]["source"], "desktop");
        assert_eq!(summary["tick"], 0);
        let caps = call(client, "get_capabilities", json!({}));
        let names = caps["adapter"]["tools"].as_array().unwrap();
        assert!(names.iter().any(|name| name == "play_world"));
        assert!(!names.iter().any(|name| name == "reset_world"));
        let sub = call(
            client,
            "subscribe_events",
            json!({"events":["division"],"notifications":true}),
        );
        assert_eq!(sub["subscription_id"], 1);
    }
    for op in [
        "reset_world",
        "edit_environment",
        "inject_genome",
        "restore_checkpoint",
        "fork_branch",
        "replace_genome_reset_vm",
    ] {
        assert_eq!(request(&a, op, json!({}))["error"]["code"], "PolicyDenied");
    }
    call(&a, "step_world", json!({"ticks":120}));
    let events = host.drain_events();
    assert!(!events.is_empty());
    link.broadcast(&events);
    let digest = host.state_hash().unwrap().to_hex();
    for client in [&a, &b] {
        assert_eq!(
            call(client, "get_state_hash", json!({}))["state_hash"],
            digest
        );
        let page = call(
            client,
            "wait_events",
            json!({"subscription_id":1,"timeout_ms":500}),
        );
        assert_eq!(page["events"][0]["kind"], "division");
        let push = client
            .route
            .as_ref()
            .unwrap()
            .notifications(false)
            .unwrap()
            .unwrap();
        assert_eq!(push[0]["event"], page["events"][0]);
    }
    let paused = call(&a, "get_world_summary", json!({}));
    assert_eq!(paused["tick"], 120);
    call(&b, "play_world", json!({}));
    for _ in 0..8 {
        let summary = call(&a, "get_world_summary", json!({}));
        assert_eq!(summary["world_meta"]["source"], "desktop");
        call(
            &a,
            "wait_events",
            json!({"subscription_id":1,"after_sequence":1,"timeout_ms":60}),
        );
        thread::sleep(Duration::from_millis(30));
    }
    call(&a, "pause_world", json!({}));
    assert!(
        call(&b, "get_world_summary", json!({}))["tick"]
            .as_u64()
            .unwrap()
            > 120
    );
    drop(link);
    assert_eq!(
        request(&a, "step_world", json!({"ticks":33}))["error"]["code"],
        "StaleSnapshot"
    );
    let back = call(&a, "get_world_summary", json!({}));
    assert_eq!(back["tick"], 7);
    assert_eq!(back["world_meta"]["seed"], 99);
}
