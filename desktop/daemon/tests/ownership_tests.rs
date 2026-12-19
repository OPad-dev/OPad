//! Which pad belongs to this PC: claiming, takeover prompts, replacements and foreign pads.

mod common;
use common::*;

// 5. reconcile PC→ESP, ESP→PC, stale generation, replacement prompt (P1-2)
#[tokio::test]
async fn test_reconcile_and_replacement_scenarios() {
    let dev_info = DeviceInfo {
        key_count: 2,
        input_module: Default::default(),
        device_id: "OPAD-RECON".to_string(),
        board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
        firmware_version: "1.0.0".to_string(),
        protocol_version: 1,
        running_partition: None,

        he_input: false,

        he_calibration: false,
    };

    // Case A: PC generation > ESP generation -> PC wins and is sent to ESP
    {
        let storage = Storage::open_in_memory().unwrap();
        let pc_state = CounterState {
            device_id: "OPAD-RECON".to_string(),
            counter_generation: 5,
            lifetime_key1: 500,
            lifetime_key2: 600,
            map_key1: 0,
            map_key2: 0,
        };
        storage.save_device_state(&dev_info, &pc_state).unwrap();
        let storage = Arc::new(Mutex::new(Some(storage)));
        let device = MockDeviceLink::new(true);
        let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));

        let esp_state = CounterState {
            device_id: "OPAD-RECON".to_string(),
            counter_generation: 4,
            lifetime_key1: 100,
            lifetime_key2: 200,
            map_key1: 0,
            map_key2: 0,
        };
        let daemon_state = Arc::new(Mutex::new(DaemonState {
            mode: RuntimeMode::Idle,
            device_connected: true,
            device_info: Some(dev_info.clone()),
            counters: esp_state,
            counters_source: CounterSource::Device,
            pc_counters: Some(pc_state.clone()),
            esp_counters: None,
            config: DeviceConfig::default(),
            last_sync_time: None,
            last_sync_error: None,
            storage_error: None,
            tosu_connected: false,
            tosu_offsets_missing: None,
            osu_active: false,
            latency: None,
            pending_replacement: None,
            install_id: None,
            pending_takeover: None,
            foreign_pad: false,
            nvs_restore_pending: false,
            tap: Default::default(),
            incompatible: None,
            ui_values: Vec::new(),
            custom_layouts: HashMap::new(),
            last_backup: None,

            he_calibration: None,
            latest_he_progress: None,
            key3: None,
            pad_activity: Default::default(),
            flash: None,
        }));

        let res = perform_sync(&daemon_state, &storage, &device, &pending_ops).await;
        assert!(res.is_ok());
        let synced = res.unwrap();
        assert_eq!(synced.counter_generation, 5);
        assert_eq!(synced.lifetime_key1, 500);
        assert_eq!(synced.lifetime_key2, 600);
    }

    // Case B: ESP generation > PC generation -> ESP wins and is saved to PC
    {
        let storage = Storage::open_in_memory().unwrap();
        let pc_state = CounterState {
            device_id: "OPAD-RECON".to_string(),
            counter_generation: 2,
            lifetime_key1: 10,
            lifetime_key2: 20,
            map_key1: 0,
            map_key2: 0,
        };
        storage.save_device_state(&dev_info, &pc_state).unwrap();
        let storage = Arc::new(Mutex::new(Some(storage)));
        let device = MockDeviceLink::new(true);
        let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));

        let esp_state = CounterState {
            device_id: "OPAD-RECON".to_string(),
            counter_generation: 3,
            lifetime_key1: 300,
            lifetime_key2: 400,
            map_key1: 0,
            map_key2: 0,
        };
        let daemon_state = Arc::new(Mutex::new(DaemonState {
            mode: RuntimeMode::Idle,
            device_connected: true,
            device_info: Some(dev_info.clone()),
            counters: esp_state,
            counters_source: CounterSource::Device,
            pc_counters: Some(pc_state),
            esp_counters: None,
            config: DeviceConfig::default(),
            last_sync_time: None,
            last_sync_error: None,
            storage_error: None,
            tosu_connected: false,
            tosu_offsets_missing: None,
            osu_active: false,
            latency: None,
            pending_replacement: None,
            install_id: None,
            pending_takeover: None,
            foreign_pad: false,
            nvs_restore_pending: false,
            tap: Default::default(),
            incompatible: None,
            ui_values: Vec::new(),
            custom_layouts: HashMap::new(),
            last_backup: None,

            he_calibration: None,
            latest_he_progress: None,
            key3: None,
            pad_activity: Default::default(),
            flash: None,
        }));

        let res = perform_sync(&daemon_state, &storage, &device, &pending_ops).await;
        assert!(res.is_ok());
        let saved = storage
            .lock()
            .as_ref()
            .unwrap()
            .load_device_state("OPAD-RECON")
            .unwrap()
            .unwrap();
        assert_eq!(saved.counter_generation, 3);
        assert_eq!(saved.lifetime_key1, 300);
        assert_eq!(saved.lifetime_key2, 400);
    }

    // Case C: Fresh replacement device prompt detection in RuntimeController
    {
        let now = Instant::now();
        let mut controller = RuntimeController::new(
            DeviceConfig::default(),
            None,
            // The previous pad's counters, which a restore would bring back
            counters("OPAD-OLD", 1, 5_000, 4_000),
            HashMap::new(),
            None,
            vec!["OPAD-OLD".to_string()],
            now,
        );

        let new_pad_info = DeviceInfo {
            key_count: 2,
            input_module: Default::default(),
            device_id: "OPAD-NEW".to_string(),
            board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
            firmware_version: "1.0.0".to_string(),
            protocol_version: 1,
            running_partition: None,

            he_input: false,

            he_calibration: false,
        };
        controller.state.counters.counter_generation = 1;
        controller.state.counters.lifetime_key1 = 5;
        controller.state.counters.lifetime_key2 = 8;

        let _ = controller.on_event(RuntimeEvent::DeviceConnected(new_pad_info, None), now);
        assert_eq!(
            controller.state.pending_replacement,
            Some("OPAD-OLD".to_string())
        );
    }
}

// R3: the device layer emits the pad's counters before Connected. A fresh pad connecting to a
// daemon that started with an older pad's counters must trigger the replacement prompt, and
// must not save the old pad's counters under the new id.
#[tokio::test]
async fn test_replacement_detected_with_real_event_order() {
    let now = Instant::now();
    let mut controller = RuntimeController::new(
        DeviceConfig::default(),
        Some(pad_info("OPAD-OLD")),
        counters("OPAD-OLD", 3, 50_000, 40_000),
        HashMap::new(),
        None,
        vec!["OPAD-OLD".to_string()],
        now,
    );

    let _ = controller.on_event(
        RuntimeEvent::DeviceCounters(counters("OPAD-NEW", 1, 3, 4)),
        now,
    );
    let actions = controller.on_event(
        RuntimeEvent::DeviceConnected(pad_info("OPAD-NEW"), None),
        now,
    );

    assert_eq!(
        controller.state.pending_replacement,
        Some("OPAD-OLD".to_string())
    );
    assert!(!actions
        .iter()
        .any(|a| matches!(a, RuntimeAction::SaveInitialDeviceState(..))));
    assert!(!actions.contains(&RuntimeAction::TriggerSync));
}

/// Row 2: an unclaimed pad is claimed silently. No prompt for the common case.
#[tokio::test]
async fn test_unclaimed_pad_is_claimed_without_a_prompt() {
    let id = uuid::Uuid::new_v4().to_string();
    let info = pad("OPAD-FRESH");
    let mut controller = ownership_controller(Some(&id), vec![info.device_id.clone()]);
    let now = Instant::now();

    controller.on_event(RuntimeEvent::DeviceOwnership(Vec::new()), now);
    let actions = controller.on_event(RuntimeEvent::DeviceConnected(info, None), now);

    assert!(controller.state.pending_takeover.is_none());
    assert!(!controller.state.foreign_pad);
    assert!(actions.contains(&RuntimeAction::ClaimOwnership));
    assert!(actions.contains(&RuntimeAction::TriggerSync));
}

/// Row 1: our own pad. Silent, and nothing is rewritten.
#[tokio::test]
async fn test_our_own_pad_connects_silently() {
    let id = uuid::Uuid::new_v4().to_string();
    let info = pad("OPAD-MINE");
    let mut controller = ownership_controller(Some(&id), vec![info.device_id.clone()]);
    let now = Instant::now();

    controller.on_event(RuntimeEvent::DeviceOwnership(owner_bytes(&id)), now);
    let actions = controller.on_event(RuntimeEvent::DeviceConnected(info, None), now);

    assert!(controller.state.pending_takeover.is_none());
    assert!(!controller.state.foreign_pad);
    assert!(
        !actions.contains(&RuntimeAction::ClaimOwnership),
        "a pad we already own must not be rewritten on every connect"
    );
    assert!(actions.contains(&RuntimeAction::TriggerSync));
}

/// Row 3: another install's pad. Prompt, and block counter sync until answered.
#[tokio::test]
async fn test_a_pad_owned_elsewhere_prompts_and_blocks_sync() {
    let id = uuid::Uuid::new_v4().to_string();
    let other = uuid::Uuid::new_v4().to_string();
    let info = pad("OPAD-THEIRS");
    let mut controller = ownership_controller(Some(&id), vec![info.device_id.clone()]);
    let now = Instant::now();

    controller.on_event(
        RuntimeEvent::DeviceCounters(CounterState {
            device_id: info.device_id.clone(),
            counter_generation: 4,
            lifetime_key1: 1_234_567,
            lifetime_key2: 7_654_321,
            map_key1: 0,
            map_key2: 0,
        }),
        now,
    );
    controller.on_event(RuntimeEvent::DeviceOwnership(owner_bytes(&other)), now);
    let actions = controller.on_event(RuntimeEvent::DeviceConnected(info.clone(), None), now);

    let pending = controller
        .state
        .pending_takeover
        .clone()
        .expect("a takeover prompt");
    assert_eq!(pending.device_id, info.device_id);
    // The prompt quotes the pad's counters, so the choice is an informed one
    assert_eq!(pending.device_key1, 1_234_567);
    assert_eq!(pending.device_key2, 7_654_321);

    assert!(controller.state.foreign_pad);
    assert!(
        !actions.contains(&RuntimeAction::TriggerSync),
        "no counter may be written while ownership is unresolved"
    );
    assert!(!actions.contains(&RuntimeAction::ClaimOwnership));
    assert!(
        !actions
            .iter()
            .any(|a| matches!(a, RuntimeAction::SendConfig(_))),
        "someone else's pad must not be reconfigured"
    );
}

/// "Leave it alone": still a keyboard, but nothing is pushed or synced.
#[tokio::test]
async fn test_leaving_a_foreign_pad_alone_writes_nothing() {
    let id = uuid::Uuid::new_v4().to_string();
    let other = uuid::Uuid::new_v4().to_string();
    let info = pad("OPAD-THEIRS");
    let mut controller = ownership_controller(Some(&id), vec![info.device_id.clone()]);
    let now = Instant::now();

    controller.on_event(RuntimeEvent::DeviceOwnership(owner_bytes(&other)), now);
    controller.on_event(RuntimeEvent::DeviceConnected(info.clone(), None), now);

    let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
    let device = MockDeviceLink::new(true);
    let log_hub = LogHub::new();
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    let daemon_state = Arc::new(Mutex::new(controller.state.clone()));

    let resp = handle_ipc_request(
        IpcRequest::ResolveTakeover {
            take_over: false,
            keep_device_counters: false,
        },
        &daemon_state,
        &storage,
        &device,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;
    assert!(
        matches!(resp, IpcResponse::OperationRejected { .. }),
        "{resp:?}"
    );

    assert!(
        device.claimed_owners.lock().is_empty(),
        "declining must not write an owner onto someone else's pad"
    );
    assert!(device.sent_syncs.lock().is_empty());
    assert!(device.sent_configs.lock().is_empty());

    let st = daemon_state.lock().clone();
    assert!(st.pending_takeover.is_none(), "the prompt is answered");
    assert!(st.foreign_pad, "the pad still belongs to someone else");

    // A later tick must not sneak telemetry or a sync onto it
    controller.state = st;
    let actions = controller.on_event(RuntimeEvent::Tick(now + Duration::from_secs(120)), now);
    assert!(!actions.contains(&RuntimeAction::TriggerSync));
    assert!(!actions
        .iter()
        .any(|a| matches!(a, RuntimeAction::SendDataUpdate(_))));
}

/// Taking over must write the new owner onto the pad. Without that write the
/// pad still names the other install and prompts again on the next connect,
/// which §W3-3 says must not happen.
#[tokio::test]
async fn test_taking_over_claims_the_pad_and_resumes() {
    let id = uuid::Uuid::new_v4().to_string();
    let other = uuid::Uuid::new_v4().to_string();
    let info = pad("OPAD-THEIRS");
    let mut controller = ownership_controller(Some(&id), vec![info.device_id.clone()]);
    let now = Instant::now();

    controller.on_event(
        RuntimeEvent::DeviceCounters(CounterState {
            device_id: info.device_id.clone(),
            counter_generation: 3,
            lifetime_key1: 999,
            lifetime_key2: 888,
            map_key1: 0,
            map_key2: 0,
        }),
        now,
    );
    controller.on_event(RuntimeEvent::DeviceOwnership(owner_bytes(&other)), now);
    controller.on_event(RuntimeEvent::DeviceConnected(info.clone(), None), now);

    let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
    let device = MockDeviceLink::new(true);
    let log_hub = LogHub::new();
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    let daemon_state = Arc::new(Mutex::new(controller.state.clone()));

    let resp = handle_ipc_request(
        IpcRequest::ResolveTakeover {
            take_over: true,
            keep_device_counters: true,
        },
        &daemon_state,
        &storage,
        &device,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;
    match resp {
        IpcResponse::CountersRestored { counters } => {
            assert_eq!(counters.lifetime_key1, 999, "the pad's counters were kept");
            assert_eq!(counters.lifetime_key2, 888);
        }
        other => panic!("expected CountersRestored, got {other:?}"),
    }

    assert_eq!(
        device.claimed_owners.lock().as_slice(),
        &[owner_bytes(&id)],
        "the pad must be told who owns it now"
    );
    assert!(!device.sent_configs.lock().is_empty(), "config resumes");

    let st = daemon_state.lock().clone();
    assert!(!st.foreign_pad);
    assert!(st.pending_takeover.is_none());

    // "prompts exactly once per takeover, and never again on that PC": the pad
    // now reports us as its owner, so the next connect is silent.
    controller.state = st;
    controller.on_event(RuntimeEvent::DeviceDisconnected, now);
    controller.on_event(RuntimeEvent::DeviceOwnership(owner_bytes(&id)), now);
    let actions = controller.on_event(RuntimeEvent::DeviceConnected(info, None), now);
    assert!(controller.state.pending_takeover.is_none());
    assert!(!actions.contains(&RuntimeAction::ClaimOwnership));
}

/// An install with no identity cannot take a pad over, and says so rather than
/// half-doing it: the pad would keep naming the other install.
#[tokio::test]
async fn test_takeover_without_an_identity_is_refused_and_stays_pending() {
    let other = uuid::Uuid::new_v4().to_string();
    let info = pad("OPAD-THEIRS");
    let mut controller = ownership_controller(
        Some(&uuid::Uuid::new_v4().to_string()),
        vec![info.device_id.clone()],
    );
    let now = Instant::now();
    controller.on_event(RuntimeEvent::DeviceOwnership(owner_bytes(&other)), now);
    controller.on_event(RuntimeEvent::DeviceConnected(info, None), now);

    // Storage went away after the prompt appeared
    let mut state_without_identity = controller.state.clone();
    state_without_identity.install_id = None;

    let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
    let device = MockDeviceLink::new(true);
    let log_hub = LogHub::new();
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    let daemon_state = Arc::new(Mutex::new(state_without_identity));

    let resp = handle_ipc_request(
        IpcRequest::ResolveTakeover {
            take_over: true,
            keep_device_counters: true,
        },
        &daemon_state,
        &storage,
        &device,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;
    assert!(
        matches!(resp, IpcResponse::OperationRejected { .. }),
        "{resp:?}"
    );
    assert!(device.claimed_owners.lock().is_empty());
    assert!(
        daemon_state.lock().pending_takeover.is_some(),
        "an unanswerable takeover must stay pending, not vanish"
    );
}

/// R3 applies directly here: a second pad's connect must never be judged
/// against the first pad's owner. This is the test §W3-3 asks for by name.
#[tokio::test]
async fn test_a_second_pad_is_never_judged_by_the_first_pads_owner() {
    let id = uuid::Uuid::new_v4().to_string();
    let other = uuid::Uuid::new_v4().to_string();
    let mut controller = ownership_controller(
        Some(&id),
        vec!["OPAD-ONE".to_string(), "OPAD-TWO".to_string()],
    );
    let now = Instant::now();

    // A pad owned by someone else connects and is left alone
    controller.on_event(RuntimeEvent::DeviceOwnership(owner_bytes(&other)), now);
    controller.on_event(RuntimeEvent::DeviceConnected(pad("OPAD-ONE"), None), now);
    assert!(controller.state.pending_takeover.is_some());
    controller.on_event(RuntimeEvent::DeviceDisconnected, now);

    // A different, unclaimed pad connects. If the first pad's owner were still
    // standing, this one would be wrongly prompted about — and worse, a pad we
    // do own could be wrongly claimed under someone else's id.
    controller.on_event(RuntimeEvent::DeviceOwnership(Vec::new()), now);
    let actions = controller.on_event(RuntimeEvent::DeviceConnected(pad("OPAD-TWO"), None), now);
    assert!(
        controller.state.pending_takeover.is_none(),
        "the previous pad's owner leaked into this connect"
    );
    assert!(actions.contains(&RuntimeAction::ClaimOwnership));
}

/// No install identity (degraded storage, §P2-12): claim nothing, prompt about
/// nothing, and behave exactly as before this feature existed.
#[tokio::test]
async fn test_an_install_with_no_identity_neither_claims_nor_prompts() {
    let other = uuid::Uuid::new_v4().to_string();
    let info = pad("OPAD-THEIRS");
    let mut controller = ownership_controller(None, vec![info.device_id.clone()]);
    let now = Instant::now();

    controller.on_event(RuntimeEvent::DeviceOwnership(owner_bytes(&other)), now);
    let actions = controller.on_event(RuntimeEvent::DeviceConnected(info, None), now);

    assert!(controller.state.pending_takeover.is_none());
    assert!(!controller.state.foreign_pad);
    assert!(!actions.contains(&RuntimeAction::ClaimOwnership));
    assert!(actions.contains(&RuntimeAction::TriggerSync));
}

// ---------------------------------------------------------------------------
// §U-3b: host-driven firmware flash
// ---------------------------------------------------------------------------

#[test]
fn the_pc_is_ahead_only_with_more_presses_on_a_key() {
    use opad_daemon::runtime::pc_is_ahead;
    let pad = counters("OPAD-X", 1, 100, 100);
    assert!(
        !pc_is_ahead(None, &pad),
        "a PC that never counted is not ahead"
    );
    assert!(!pc_is_ahead(Some(&counters("OPAD-X", 1, 100, 100)), &pad));
    assert!(!pc_is_ahead(Some(&counters("OPAD-X", 1, 50, 99)), &pad));
    assert!(pc_is_ahead(Some(&counters("OPAD-X", 1, 101, 0)), &pad));
    assert!(pc_is_ahead(Some(&counters("OPAD-X", 1, 0, 101)), &pad));
}

#[tokio::test]
async fn a_foreign_pad_with_more_presses_is_taken_over_without_asking() {
    let (resolved, st, device) = foreign_pad_with((5_000, 4_000), (4_000, 4_000)).await;
    assert!(resolved);
    assert!(st.pending_takeover.is_none(), "no prompt");
    assert!(!st.foreign_pad);
    assert_eq!(
        device.claimed_owners.lock().len(),
        1,
        "the pad now names this PC"
    );
    let synced = device.sent_syncs.lock();
    let (target, force) = synced.last().expect("the pad's counters are written back");
    assert!(*force);
    assert_eq!((target.lifetime_key1, target.lifetime_key2), (5_000, 4_000));
}

#[tokio::test]
async fn a_foreign_pad_behind_this_pc_still_asks() {
    let (resolved, st, device) = foreign_pad_with((5_000, 4_000), (5_000, 4_001)).await;
    assert!(!resolved);
    assert!(st.pending_takeover.is_some(), "the user decides");
    assert!(st.foreign_pad);
    assert!(device.claimed_owners.lock().is_empty());
    assert!(device.sent_syncs.lock().is_empty());
}

/// The replacement prompt ("restore counters from the previous pad?") follows
/// the same rule: nothing to restore, nothing to ask.
#[tokio::test]
async fn a_new_pad_ahead_of_the_previous_one_is_not_asked_about() {
    let now = Instant::now();
    let mut controller = RuntimeController::new(
        DeviceConfig::default(),
        Some(pad_info("OPAD-OLD")),
        counters("OPAD-OLD", 1, 10, 20),
        HashMap::new(),
        None,
        vec!["OPAD-OLD".to_string()],
        now,
    );
    let _ = controller.on_event(
        RuntimeEvent::DeviceCounters(counters("OPAD-NEW", 1, 30, 40)),
        now,
    );
    let actions = controller.on_event(
        RuntimeEvent::DeviceConnected(pad_info("OPAD-NEW"), None),
        now,
    );
    assert!(controller.state.pending_replacement.is_none());
    assert!(controller.known_devices.contains("OPAD-NEW"));
    assert!(actions.contains(&RuntimeAction::TriggerSync));
}

#[test]
fn only_a_pad_with_no_open_question_may_be_touched() {
    let (controller, _) = left_alone_foreign_pad();
    let mut st = controller.state.clone();
    assert!(!st.may_touch_pad(), "left alone");
    st.foreign_pad = false;
    assert!(st.may_touch_pad());
    st.pending_takeover = Some(opad_daemon::runtime::PendingTakeover {
        device_id: "OPAD-THEIRS".into(),
        device_key1: 0,
        device_key2: 0,
    });
    assert!(!st.may_touch_pad(), "takeover prompt open");
    st.pending_takeover = None;
    st.pending_replacement = Some("OPAD-OLD".into());
    assert!(!st.may_touch_pad(), "replacement prompt open");
}

/// DA#1: playing a map on a foreign pad must not end in a sync or a backup.
#[test]
fn a_map_played_on_a_foreign_pad_ends_without_a_sync() {
    let (mut controller, _) = left_alone_foreign_pad();
    let now = Instant::now();
    let play = |playing: bool| RuntimeEvent::TosuTelemetry {
        beatmap: Default::default(),
        failed: false,
        clock: None,
        other_player: false,
        results_grade: None,
        is_playing: playing,
        live_time_ms: 1000.0,
        values: Vec::new(),
    };
    controller.on_event(play(true), now);
    controller.on_event(play(false), now);
    assert_eq!(controller.state.mode, RuntimeMode::Cooldown);

    let after = now + COOLDOWN_DURATION + Duration::from_millis(1);
    let actions = controller.on_event(RuntimeEvent::Tick(after), after);
    assert!(
        !actions.contains(&RuntimeAction::TriggerSync),
        "{actions:?}"
    );
    assert!(actions.contains(&RuntimeAction::SetStorageWritesAllowed(true)));
    assert_eq!(
        controller.state.mode,
        RuntimeMode::Idle,
        "not stuck in SYNC"
    );
    assert!(
        controller.backup_deadline.is_none(),
        "no backup of its counters"
    );

    let later = after + Duration::from_secs(600);
    let actions = controller.on_event(RuntimeEvent::Tick(later), later);
    assert!(!actions.contains(&RuntimeAction::TriggerSync));
    assert!(!actions.contains(&RuntimeAction::WriteAutoBackup));
}

/// A sync already queued when the pad turns out to be foreign still refuses.
#[tokio::test]
async fn perform_sync_refuses_a_foreign_pad() {
    let (controller, info) = left_alone_foreign_pad();
    let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
    let device = MockDeviceLink::new(true);
    let daemon_state = Arc::new(Mutex::new(controller.state.clone()));
    let res = perform_sync(
        &daemon_state,
        &storage,
        &device,
        &Arc::new(Mutex::new(PendingOperations::default())),
    )
    .await;
    assert!(res.is_err());
    assert!(device.sent_syncs.lock().is_empty());
    assert!(storage
        .lock()
        .as_ref()
        .unwrap()
        .load_device_state(&info.device_id)
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn status_says_the_pad_is_foreign_after_the_prompt_is_answered() {
    let (controller, _) = left_alone_foreign_pad();
    let daemon_state = Arc::new(Mutex::new(controller.state.clone()));
    let resp = handle_ipc_request(
        IpcRequest::GetStatus,
        &daemon_state,
        &Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap()))),
        &MockDeviceLink::new(true),
        &LogHub::new(),
        &Arc::new(Mutex::new(PendingOperations::default())),
        None,
    )
    .await;
    match resp {
        IpcResponse::Status {
            foreign_pad,
            pending_takeover,
            ..
        } => {
            assert!(foreign_pad);
            assert!(pending_takeover.is_none());
        }
        other => panic!("expected Status, got {other:?}"),
    }
}

/// DA#6: the layouts held back on connect go out with the config on takeover.
#[tokio::test]
async fn taking_over_pushes_the_layouts_held_back_on_connect() {
    let id = uuid::Uuid::new_v4().to_string();
    let info = pad("OPAD-THEIRS");
    let mut controller = ownership_controller(Some(&id), vec![info.device_id.clone()]);
    let layout = Layout {
        background: 0,
        widgets: Vec::new(),
    };
    controller
        .state
        .custom_layouts
        .insert(Screen::Idle, layout.clone());
    controller
        .state
        .custom_layouts
        .insert(Screen::Playing, layout);
    let now = Instant::now();
    controller.on_event(
        RuntimeEvent::DeviceOwnership(owner_bytes(&uuid::Uuid::new_v4().to_string())),
        now,
    );
    let actions = controller.on_event(RuntimeEvent::DeviceConnected(info, None), now);
    assert!(!actions
        .iter()
        .any(|a| matches!(a, RuntimeAction::SendLayout(..))));

    let device = MockDeviceLink::new(true);
    let daemon_state = Arc::new(Mutex::new(controller.state.clone()));
    let resp = handle_ipc_request(
        IpcRequest::ResolveTakeover {
            take_over: true,
            keep_device_counters: true,
        },
        &daemon_state,
        &Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap()))),
        &device,
        &LogHub::new(),
        &Arc::new(Mutex::new(PendingOperations::default())),
        None,
    )
    .await;
    assert!(
        matches!(resp, IpcResponse::CountersRestored { .. }),
        "{resp:?}"
    );
    let mut sent = device.sent_layouts.lock().clone();
    sent.sort_by_key(|s| s.to_wire());
    assert_eq!(sent, vec![Screen::Idle, Screen::Playing]);
}

#[test]
fn a_foreign_pad_gets_no_result_animation() {
    let (mut controller, _) = left_alone_foreign_pad();
    let now = Instant::now();
    controller.on_event(screen(true, None, false), now);
    let actions = controller.on_event(screen(false, Some("S"), false), now);
    assert!(animations(&actions).is_empty(), "{actions:?}");
}

// D2-03: with several known pads, the replacement prompt names the pad whose
// counters it compared (the latest one), not whichever the set yields first.
#[tokio::test]
async fn the_replacement_prompt_names_the_pad_it_compared() {
    let now = Instant::now();
    let known: Vec<String> = ["OPAD-A", "OPAD-C", "OPAD-D", "OPAD-E", "OPAD-LATEST"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let mut controller = RuntimeController::new(
        DeviceConfig::default(),
        Some(pad_info("OPAD-LATEST")),
        counters("OPAD-LATEST", 3, 50_000, 40_000),
        HashMap::new(),
        None,
        known,
        now,
    );
    controller.on_event(
        RuntimeEvent::DeviceCounters(counters("OPAD-NEW", 1, 3, 4)),
        now,
    );
    controller.on_event(
        RuntimeEvent::DeviceConnected(pad_info("OPAD-NEW"), None),
        now,
    );
    assert_eq!(
        controller.state.pending_replacement.as_deref(),
        Some("OPAD-LATEST")
    );
}

// D2-10: a takeover deferred because a map was on is tried again once the
// pad is back in Idle, instead of leaving a prompt the design resolves silently.
#[tokio::test]
async fn a_takeover_deferred_by_a_map_runs_when_the_map_ends() {
    let id = uuid::Uuid::new_v4().to_string();
    let other = uuid::Uuid::new_v4().to_string();
    let info = pad("OPAD-SHARED");
    let mut controller = ownership_controller(Some(&id), vec![info.device_id.clone()]);
    let now = Instant::now();
    let telemetry = |is_playing: bool| RuntimeEvent::TosuTelemetry {
        beatmap: Default::default(),
        failed: false,
        clock: None,
        other_player: false,
        results_grade: None,
        is_playing,
        live_time_ms: 1000.0,
        values: Vec::new(),
    };
    controller.on_event(telemetry(true), now);
    controller.on_event(
        RuntimeEvent::DeviceCounters(counters(&info.device_id, 2, 10, 10)),
        now,
    );
    controller.on_event(RuntimeEvent::DeviceOwnership(owner_bytes(&other)), now);
    controller.on_event(RuntimeEvent::DeviceConnected(info, None), now);
    assert!(controller.state.pending_takeover.is_some());

    controller.on_event(telemetry(false), now);
    let later = now + Duration::from_secs(120);
    let actions = controller.on_event(RuntimeEvent::Tick(later), later);
    assert_eq!(controller.state.mode, RuntimeMode::Idle);
    assert!(actions.contains(&RuntimeAction::TakeOverIfPadIsAhead));
    // Once, not on every tick
    let actions = controller.on_event(RuntimeEvent::Tick(later), later);
    assert!(!actions.contains(&RuntimeAction::TakeOverIfPadIsAhead));
}

// D2-04: a restore that cannot be done keeps the prompt, so the user is asked
// again instead of the new pad silently counting as a fresh one.
#[tokio::test]
async fn a_failed_restore_keeps_the_replacement_prompt() {
    let (state, storage) = idle_pad_state("OPAD-NEW", true);
    state.lock().pending_replacement = Some("OPAD-NEVER-STORED".to_string());
    let device = MockDeviceLink::new(true);
    let resp = ipc(
        IpcRequest::ResolveReplacement { restore: true },
        &state,
        &storage,
        &device,
    )
    .await;
    assert!(
        !matches!(resp, IpcResponse::CountersReset { .. }),
        "{resp:?}"
    );
    assert_eq!(
        state.lock().pending_replacement.as_deref(),
        Some("OPAD-NEVER-STORED")
    );
}
