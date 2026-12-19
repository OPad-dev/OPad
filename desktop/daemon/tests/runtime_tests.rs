//! The runtime state machine: connection, gameplay, cooldown, automatic backups, calibration and result animations.

mod common;
use common::*;

// 1. daemon with no ESP; daemon with ESP but no tosu; tosu reconnect
#[tokio::test]
async fn test_daemon_connection_states_and_reconnect() {
    let now = Instant::now();
    let mut controller = RuntimeController::new(
        DeviceConfig::default(),
        None,
        CounterState::default(),
        HashMap::new(),
        None,
        Vec::new(),
        now,
    );

    // Initial state: no ESP, no tosu
    assert_eq!(controller.state.mode, RuntimeMode::Idle);
    assert!(!controller.state.device_connected);
    assert_eq!(controller.state.counters_source, CounterSource::Pc);
    assert!(!controller.state.tosu_connected);

    // ESP connects
    let dev_info = DeviceInfo {
        key_count: 2,
        input_module: Default::default(),
        device_id: "OPAD-TEST01".to_string(),
        board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
        firmware_version: "1.0.0".to_string(),
        protocol_version: 1,
        running_partition: None,

        he_input: false,

        he_calibration: false,
    };
    let actions = controller.on_event(RuntimeEvent::DeviceConnected(dev_info.clone(), None), now);
    assert!(controller.state.device_connected);
    assert_eq!(controller.state.counters_source, CounterSource::Device);
    assert!(actions.contains(&RuntimeAction::SendTimeSync));
    assert!(actions.contains(&RuntimeAction::SendConfig(controller.state.config.clone())));
    assert!(actions.contains(&RuntimeAction::SendHostStatus {
        tosu_connected: false,
        is_playing: false,
        play_id: controller.play_id,
        osu_active: false,
    }));

    // tosu connects
    let actions = controller.on_event(RuntimeEvent::TosuConnectionChanged(true), now);
    assert!(controller.state.tosu_connected);
    assert!(actions.contains(&RuntimeAction::SendHostStatus {
        tosu_connected: true,
        is_playing: false,
        play_id: controller.play_id,
        osu_active: false,
    }));

    // tosu disconnects and reconnects
    let actions = controller.on_event(RuntimeEvent::TosuConnectionChanged(false), now);
    assert!(!controller.state.tosu_connected);
    assert!(actions.contains(&RuntimeAction::SendHostStatus {
        tosu_connected: false,
        is_playing: false,
        play_id: controller.play_id,
        osu_active: false,
    }));

    let actions = controller.on_event(RuntimeEvent::TosuConnectionChanged(true), now);
    assert!(controller.state.tosu_connected);
    assert!(actions.contains(&RuntimeAction::SendHostStatus {
        tosu_connected: true,
        is_playing: false,
        play_id: controller.play_id,
        osu_active: false,
    }));

    // osu! comes to the front: the pad hears at once, and every later
    // HostStatus carries it
    let actions = controller.on_event(RuntimeEvent::OsuActiveChanged(true), now);
    assert!(controller.state.osu_active);
    assert!(actions.contains(&RuntimeAction::SendHostStatus {
        tosu_connected: true,
        is_playing: false,
        play_id: controller.play_id,
        osu_active: true,
    }));
    let actions = controller.on_event(RuntimeEvent::TosuConnectionChanged(true), now);
    assert!(actions.contains(&RuntimeAction::SendHostStatus {
        tosu_connected: true,
        is_playing: false,
        play_id: controller.play_id,
        osu_active: true,
    }));
}

// 4. zero Storage writes during PLAYING/COOLDOWN for every IPC operation (P1-3 guard)
#[tokio::test]
async fn test_zero_storage_writes_during_gameplay_and_cooldown() {
    let storage = Storage::open_in_memory().unwrap();
    let dev_info = DeviceInfo {
        key_count: 2,
        input_module: Default::default(),
        device_id: "OPAD-SAFE".to_string(),
        board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
        firmware_version: "1.0.0".to_string(),
        protocol_version: 1,
        running_partition: None,

        he_input: false,

        he_calibration: false,
    };
    let initial_counters = CounterState {
        device_id: "OPAD-SAFE".to_string(),
        counter_generation: 1,
        lifetime_key1: 10,
        lifetime_key2: 20,
        map_key1: 0,
        map_key2: 0,
    };
    storage
        .save_device_state(&dev_info, &initial_counters)
        .unwrap();

    let storage = Arc::new(Mutex::new(Some(storage)));
    let device = MockDeviceLink::new(true);
    let log_hub = LogHub::new();
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));

    for test_mode in [RuntimeMode::Playing, RuntimeMode::Cooldown] {
        let daemon_state = Arc::new(Mutex::new(DaemonState {
            mode: test_mode,
            device_connected: true,
            device_info: Some(dev_info.clone()),
            counters: initial_counters.clone(),
            counters_source: CounterSource::Device,
            pc_counters: Some(initial_counters.clone()),
            esp_counters: Some(initial_counters.clone()),
            config: DeviceConfig::default(),
            last_sync_time: None,
            last_sync_error: None,
            storage_error: None,
            tosu_connected: true,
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

        // Set storage writes blocked guard
        storage.lock().as_mut().unwrap().set_writes_allowed(false);

        // 1. ForceSync rejected
        let r = handle_ipc_request(
            IpcRequest::ForceSync,
            &daemon_state,
            &storage,
            &device,
            &log_hub,
            &pending_ops,
            None,
        )
        .await;
        assert!(matches!(r, IpcResponse::OperationRejected { .. }));

        // 2. ResetCounters rejected
        let r = handle_ipc_request(
            IpcRequest::ResetCounters { confirm: true },
            &daemon_state,
            &storage,
            &device,
            &log_hub,
            &pending_ops,
            None,
        )
        .await;
        assert!(matches!(r, IpcResponse::OperationRejected { .. }));

        // 3. RestoreDeviceFromPc rejected
        let r = handle_ipc_request(
            IpcRequest::RestoreDeviceFromPc { confirm: true },
            &daemon_state,
            &storage,
            &device,
            &log_hub,
            &pending_ops,
            None,
        )
        .await;
        assert!(matches!(r, IpcResponse::OperationRejected { .. }));

        // 4. ImportPcFromDevice rejected
        let r = handle_ipc_request(
            IpcRequest::ImportPcFromDevice { confirm: true },
            &daemon_state,
            &storage,
            &device,
            &log_hub,
            &pending_ops,
            None,
        )
        .await;
        assert!(matches!(r, IpcResponse::OperationRejected { .. }));

        // 5. ResolveReplacement rejected
        let r = handle_ipc_request(
            IpcRequest::ResolveReplacement { restore: true },
            &daemon_state,
            &storage,
            &device,
            &log_hub,
            &pending_ops,
            None,
        )
        .await;
        assert!(matches!(r, IpcResponse::OperationRejected { .. }));

        // 6. ImportBackup rejected
        let backup = JsonBackup::new(&dev_info, &initial_counters, &DeviceConfig::default());
        let r = handle_ipc_request(
            IpcRequest::ImportBackup {
                backup,
                confirm: true,
            },
            &daemon_state,
            &storage,
            &device,
            &log_hub,
            &pending_ops,
            None,
        )
        .await;
        assert!(matches!(r, IpcResponse::OperationRejected { .. }));

        // 7. PrepareFlash rejected
        let r = handle_ipc_request(
            IpcRequest::PrepareFlash,
            &daemon_state,
            &storage,
            &device,
            &log_hub,
            &pending_ops,
            None,
        )
        .await;
        assert!(matches!(r, IpcResponse::OperationRejected { .. }));

        // 8. UpdateConfig with key change is deferred (no storage write)
        let new_cfg = DeviceConfig {
            debounce_us: 6000,
            ..Default::default()
        };
        let r = handle_ipc_request(
            IpcRequest::UpdateConfig(new_cfg),
            &daemon_state,
            &storage,
            &device,
            &log_hub,
            &pending_ops,
            None,
        )
        .await;
        assert!(matches!(r, IpcResponse::OperationDeferred { .. }));

        // 9. SetLayout is deferred (no storage write)
        let r = handle_ipc_request(
            IpcRequest::SetLayout {
                screen: Screen::Idle,
                layout: Layout {
                    background: 0,
                    widgets: Vec::new(),
                },
            },
            &daemon_state,
            &storage,
            &device,
            &log_hub,
            &pending_ops,
            None,
        )
        .await;
        assert!(matches!(r, IpcResponse::LayoutApplied { .. }));

        // 10. ResetLayout is deferred (no storage write)
        let r = handle_ipc_request(
            IpcRequest::ResetLayout {
                screen: Screen::Idle,
            },
            &daemon_state,
            &storage,
            &device,
            &log_hub,
            &pending_ops,
            None,
        )
        .await;
        assert!(matches!(r, IpcResponse::LayoutApplied { .. }));

        // Verify storage counters did NOT change
        let loaded = storage
            .lock()
            .as_ref()
            .unwrap()
            .load_device_state("OPAD-SAFE")
            .unwrap()
            .unwrap();
        assert_eq!(loaded.lifetime_key1, 10);
        assert_eq!(loaded.lifetime_key2, 20);
    }
}

// R10: IPC handlers write the shared state. The main loop must not overwrite those writes with
// the controller's older copy, or the next connect pushes the old config/layouts to the pad.
#[tokio::test]
async fn test_apply_event_keeps_ipc_changes() {
    let now = Instant::now();
    let mut controller = RuntimeController::new(
        DeviceConfig::default(),
        None,
        // The previous pad's counters, so the replacement prompt below has
        // something to offer
        counters("OPAD-OLD", 1, 5_000, 4_000),
        HashMap::new(),
        None,
        vec!["OPAD-OLD".to_string()],
        now,
    );
    let shared = Arc::new(Mutex::new(controller.state.clone()));
    let pending = Arc::new(Mutex::new(PendingOperations::default()));

    // UpdateConfig over IPC
    shared.lock().config.brightness = 42;
    let _ = opad_daemon::runtime::apply_event(
        &mut controller,
        &shared,
        &pending,
        RuntimeEvent::Tick(now),
        now,
    );
    assert_eq!(shared.lock().config.brightness, 42);

    let actions = opad_daemon::runtime::apply_event(
        &mut controller,
        &shared,
        &pending,
        RuntimeEvent::DeviceConnected(pad_info("OPAD-OLD"), None),
        now,
    );
    assert!(actions
        .iter()
        .any(|a| matches!(a, RuntimeAction::SendConfig(c) if c.brightness == 42)));

    // Replacement prompt answered over IPC: the pad is remembered and not asked about again
    let _ = opad_daemon::runtime::apply_event(
        &mut controller,
        &shared,
        &pending,
        RuntimeEvent::DeviceCounters(counters("OPAD-NEW", 1, 0, 0)),
        now,
    );
    let _ = opad_daemon::runtime::apply_event(
        &mut controller,
        &shared,
        &pending,
        RuntimeEvent::DeviceConnected(pad_info("OPAD-NEW"), None),
        now,
    );
    assert!(shared.lock().pending_replacement.is_some());
    shared.lock().pending_replacement = None;
    let _ = opad_daemon::runtime::apply_event(
        &mut controller,
        &shared,
        &pending,
        RuntimeEvent::Tick(now),
        now,
    );
    assert!(controller.known_devices.contains("OPAD-NEW"));
}

/// §W1-2 / P1-8: a cable that drops and comes back mid-map must not wedge the
/// state machine or open a storage-write window. Windows detects hotplug by
/// the reconnect poll rather than udev, so a flaky cable produces *more* of
/// these cycles there, not fewer.
#[tokio::test]
async fn test_replug_during_play_keeps_the_state_machine_and_write_guard() {
    let now = Instant::now();
    let dev_info = DeviceInfo {
        key_count: 2,
        input_module: Default::default(),
        device_id: "OPAD-HOTPLUG".to_string(),
        board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
        firmware_version: "1.0.0".to_string(),
        protocol_version: 1,
        running_partition: None,

        he_input: false,

        he_calibration: false,
    };
    let mut controller = RuntimeController::new(
        DeviceConfig::default(),
        Some(dev_info.clone()),
        CounterState::default(),
        HashMap::new(),
        None,
        vec![dev_info.device_id.clone()],
        now,
    );

    controller.on_event(RuntimeEvent::DeviceConnected(dev_info.clone(), None), now);
    let actions = controller.on_event(
        RuntimeEvent::TosuTelemetry {
            beatmap: Default::default(),
            failed: false,
            clock: None,
            other_player: false,
            results_grade: None,
            is_playing: true,
            live_time_ms: 1000.0,
            values: Vec::new(),
        },
        now,
    );
    assert_eq!(controller.state.mode, RuntimeMode::Playing);
    assert!(actions.contains(&RuntimeAction::SetStorageWritesAllowed(false)));

    // Three unplug/replug cycles inside the same map
    for cycle in 0..3 {
        let actions = controller.on_event(RuntimeEvent::DeviceDisconnected, now);
        assert!(!controller.state.device_connected, "cycle {cycle}");
        assert_eq!(
            controller.state.mode,
            RuntimeMode::Playing,
            "an unplug must not move the mode (cycle {cycle})"
        );
        assert!(
            !actions.contains(&RuntimeAction::SetStorageWritesAllowed(true)),
            "an unplug must not reopen the write guard mid-map (cycle {cycle})"
        );

        let actions =
            controller.on_event(RuntimeEvent::DeviceConnected(dev_info.clone(), None), now);
        assert!(controller.state.device_connected, "cycle {cycle}");
        assert_eq!(
            controller.state.mode,
            RuntimeMode::Playing,
            "a replug must not move the mode (cycle {cycle})"
        );
        assert!(
            !actions.contains(&RuntimeAction::SetStorageWritesAllowed(true)),
            "a replug must not reopen the write guard mid-map (cycle {cycle})"
        );
        assert!(
            !actions.contains(&RuntimeAction::TriggerSync),
            "a replug must not sync mid-map (cycle {cycle})"
        );
        // The same pad coming back is not a replacement
        assert!(
            controller.state.pending_replacement.is_none(),
            "cycle {cycle}"
        );
    }

    // The map ends normally afterwards: cooldown, then sync, then idle
    let actions = controller.on_event(
        RuntimeEvent::TosuTelemetry {
            beatmap: Default::default(),
            failed: false,
            clock: None,
            other_player: false,
            results_grade: None,
            is_playing: false,
            live_time_ms: 0.0,
            values: Vec::new(),
        },
        now,
    );
    assert_eq!(controller.state.mode, RuntimeMode::Cooldown);
    assert!(!actions.contains(&RuntimeAction::SetStorageWritesAllowed(true)));
}

// ---------------------------------------------------------------------------
// §W3-3: pad ownership. All four rows of the table, plus the R3 ordering trap.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn backup_fires_twenty_seconds_after_cooldown_settles_into_idle() {
    let start = Instant::now();
    let (mut controller, synced) = play_a_session(start);

    // 19 s: still waiting
    let early = synced + Duration::from_secs(19);
    let actions = controller.on_event(RuntimeEvent::Tick(early), early);
    assert!(
        !actions.contains(&RuntimeAction::WriteAutoBackup),
        "the delay must not be shortened"
    );

    // 20 s: written
    let due = synced + Duration::from_secs(20);
    let actions = controller.on_event(RuntimeEvent::Tick(due), due);
    assert!(actions.contains(&RuntimeAction::WriteAutoBackup));
    assert_eq!(controller.state.mode, RuntimeMode::Idle);

    // …exactly once. A backup per tick would be a rotation shredder.
    let later = due + Duration::from_secs(60);
    let actions = controller.on_event(RuntimeEvent::Tick(later), later);
    assert!(!actions.contains(&RuntimeAction::WriteAutoBackup));
}

#[tokio::test]
async fn backup_never_fires_during_a_map_or_a_cooldown() {
    let start = Instant::now();
    let mut controller = RuntimeController::new(
        DeviceConfig::default(),
        None,
        CounterState::default(),
        HashMap::new(),
        None,
        Vec::new(),
        start,
    );

    let _ = controller.on_event(
        RuntimeEvent::TosuTelemetry {
            beatmap: Default::default(),
            failed: false,
            clock: None,
            other_player: false,
            results_grade: None,
            is_playing: true,
            live_time_ms: 1000.0,
            values: Vec::new(),
        },
        start,
    );

    // Five minutes of ticks mid-map: not one backup, and no storage write of
    // any kind is enabled.
    for i in 1..=300 {
        let t = start + Duration::from_secs(i);
        let actions = controller.on_event(RuntimeEvent::Tick(t), t);
        assert!(
            !actions.contains(&RuntimeAction::WriteAutoBackup),
            "a backup during PLAYING violates P1-3 (t = {i}s)"
        );
        assert!(!actions.contains(&RuntimeAction::SetStorageWritesAllowed(true)));
    }

    // And across the cooldown, before the sync re-enables writes
    let ended = start + Duration::from_secs(301);
    let _ = controller.on_event(
        RuntimeEvent::TosuTelemetry {
            beatmap: Default::default(),
            failed: false,
            clock: None,
            other_player: false,
            results_grade: None,
            is_playing: false,
            live_time_ms: 0.0,
            values: Vec::new(),
        },
        ended,
    );
    for i in 1..5 {
        let t = ended + Duration::from_secs(i);
        let actions = controller.on_event(RuntimeEvent::Tick(t), t);
        assert_eq!(controller.state.mode, RuntimeMode::Cooldown);
        assert!(
            !actions.contains(&RuntimeAction::WriteAutoBackup),
            "a backup during COOLDOWN violates P1-3 (t = {i}s)"
        );
    }
}

#[tokio::test]
async fn a_map_starting_inside_the_window_cancels_the_pending_backup() {
    let start = Instant::now();
    let (mut controller, synced) = play_a_session(start);

    // 10 s into the 20 s window the next map starts
    let next_map = synced + Duration::from_secs(10);
    let _ = controller.on_event(
        RuntimeEvent::TosuTelemetry {
            beatmap: Default::default(),
            failed: false,
            clock: None,
            other_player: false,
            results_grade: None,
            is_playing: true,
            live_time_ms: 500.0,
            values: Vec::new(),
        },
        next_map,
    );
    assert_eq!(controller.state.mode, RuntimeMode::Playing);
    assert_eq!(controller.backup_deadline, None, "cancelled, not deferred");

    // Past the original deadline, mid-map: nothing is written
    for i in 11..40 {
        let t = synced + Duration::from_secs(i);
        let actions = controller.on_event(RuntimeEvent::Tick(t), t);
        assert!(!actions.contains(&RuntimeAction::WriteAutoBackup));
    }

    // The new session gets its own backup when *it* settles
    let ended = next_map + Duration::from_secs(60);
    let _ = controller.on_event(
        RuntimeEvent::TosuTelemetry {
            beatmap: Default::default(),
            failed: false,
            clock: None,
            other_player: false,
            results_grade: None,
            is_playing: false,
            live_time_ms: 0.0,
            values: Vec::new(),
        },
        ended,
    );
    let synced2 = ended + COOLDOWN_DURATION;
    let _ = controller.on_event(RuntimeEvent::Tick(synced2), synced2);
    let _ = controller.on_event(
        RuntimeEvent::SyncCompleted(Ok((
            CounterState::default(),
            "2026-01-01T00:00:00Z".to_string(),
        ))),
        synced2,
    );
    let due = synced2 + Duration::from_secs(20);
    let actions = controller.on_event(RuntimeEvent::Tick(due), due);
    assert!(actions.contains(&RuntimeAction::WriteAutoBackup));
}

#[tokio::test]
async fn test_device_connected_with_config_adopts_device_config() {
    let dev_info = DeviceInfo {
        key_count: 2,
        input_module: Default::default(),
        device_id: "OPAD-CONFIG-TEST".to_string(),
        board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
        firmware_version: "1.0.0".to_string(),
        protocol_version: 1,
        running_partition: None,

        he_input: false,

        he_calibration: false,
    };
    let dev_cfg = DeviceConfig {
        key1_hid_usage: 0x1D,
        key2_hid_usage: 0x1B,
        debounce_us: 4000,
        brightness: 80,
        display_sleep_seconds: 300,
        gameplay_display_hz: 30,
        tosu_endpoint: "ws://127.0.0.1:24050/websocket/v2".to_string(),
        key1_gpio: 14,
        key2_gpio: 9,
        ..DeviceConfig::default()
    };
    let now = Instant::now();
    let mut controller = RuntimeController::new(
        DeviceConfig::default(),
        None,
        CounterState::default(),
        HashMap::new(),
        None,
        vec![dev_info.device_id.clone()],
        now,
    );

    let actions = controller.on_event(
        RuntimeEvent::DeviceConnected(dev_info.clone(), Some(dev_cfg.clone())),
        now,
    );
    assert!(controller.state.device_connected);
    assert_eq!(controller.state.config, dev_cfg);
    assert!(actions.contains(&RuntimeAction::SaveDeviceConfig(dev_cfg)));
    assert!(!actions
        .iter()
        .any(|a| matches!(a, RuntimeAction::SendConfig(_))));
}

/// DA#3: a pad speaking another protocol is not adopted in any way
#[test]
fn an_incompatible_pad_is_not_adopted() {
    let now = Instant::now();
    let ours = counters("OPAD-OURS", 3, 500, 600);
    let mut controller = RuntimeController::new(
        DeviceConfig::default(),
        Some(pad_info("OPAD-OURS")),
        ours.clone(),
        HashMap::new(),
        None,
        vec!["OPAD-OURS".to_string()],
        now,
    );
    let config_before = controller.state.config.clone();
    let mut v2 = pad_info("OPAD-V2");
    v2.protocol_version = 2;
    let v2_config = DeviceConfig {
        brightness: config_before.brightness.saturating_sub(10).max(1),
        ..DeviceConfig::default()
    };

    let mut actions = Vec::new();
    actions.extend(controller.on_event(RuntimeEvent::DeviceOwnership(Vec::new()), now));
    actions.extend(controller.on_event(
        RuntimeEvent::DeviceCounters(counters("OPAD-V2", 1, 7, 8)),
        now,
    ));
    actions.extend(controller.on_event(RuntimeEvent::DeviceConnected(v2, Some(v2_config)), now));
    assert!(actions.is_empty(), "nothing is sent or saved: {actions:?}");

    let st = &controller.state;
    assert!(!st.device_connected);
    assert_eq!(st.counters_source, CounterSource::Pc);
    assert_eq!(st.config, config_before, "its config is not adopted");
    assert_eq!(st.counters, ours, "its counters leave no trace");
    assert!(st.esp_counters.is_none());
    assert_eq!(
        st.device_info.as_ref().map(|i| i.device_id.as_str()),
        Some("OPAD-OURS")
    );
    assert_eq!(
        st.incompatible.as_ref().map(|i| i.protocol_version),
        Some(2)
    );

    // Neither polled, heartbeated nor synced, however long it stays plugged in
    for secs in [1, 2, 301, 601] {
        let t = now + Duration::from_secs(secs);
        let actions = controller.on_event(RuntimeEvent::Tick(t), t);
        assert!(
            !actions.iter().any(|a| matches!(
                a,
                RuntimeAction::RequestDeviceStatus
                    | RuntimeAction::SendHostStatus { .. }
                    | RuntimeAction::TriggerSync
                    | RuntimeAction::SendTimeSync
            )),
            "{secs}s: {actions:?}"
        );
    }
    let actions = controller.on_event(RuntimeEvent::TosuConnectionChanged(true), now);
    assert!(actions.is_empty(), "{actions:?}");

    controller.on_event(RuntimeEvent::DeviceDisconnected, now);
    assert!(controller.state.incompatible.is_none());
}

#[test]
fn the_players_results_screen_plays_the_grades_animation_once() {
    use opad_model::result_anim::{Trigger, DROP};
    let (mut controller, _) = left_alone_foreign_pad();
    controller.state.foreign_pad = false;
    controller
        .state
        .config
        .result_animations
        .set(Trigger::S, DROP);
    let now = Instant::now();

    controller.on_event(screen(true, None, false), now);
    let actions = controller.on_event(screen(false, Some("SH"), false), now);
    assert_eq!(animations(&actions), vec![(DROP, "SH".to_string())]);
    // The play ends in the same frame: the pad must hear that first, or it
    // drops the animation as one sent during a map
    let stopped = actions.iter().position(|a| {
        matches!(
            a,
            RuntimeAction::SendHostStatus {
                is_playing: false,
                ..
            }
        )
    });
    let animation = actions
        .iter()
        .position(|a| matches!(a, RuntimeAction::PlayAnimation { .. }));
    assert!(stopped.is_some() && stopped < animation, "{actions:?}");

    // Later frames of the same results screen play nothing more
    let actions = controller.on_event(screen(false, Some("SH"), false), now);
    assert!(animations(&actions).is_empty());
}

#[test]
fn results_without_the_players_own_play_play_nothing() {
    use opad_model::result_anim::{Trigger, NONE};
    let (mut controller, _) = left_alone_foreign_pad();
    controller.state.foreign_pad = false;
    let now = Instant::now();

    // A replay
    controller.on_event(screen(true, None, true), now);
    let actions = controller.on_event(screen(false, Some("A"), false), now);
    assert!(animations(&actions).is_empty(), "{actions:?}");

    // Results opened from song select after a play
    controller.on_event(screen(true, None, false), now);
    controller.on_event(screen(false, None, false), now);
    let actions = controller.on_event(screen(false, Some("A"), false), now);
    assert!(animations(&actions).is_empty(), "{actions:?}");

    // A grade set to no animation
    controller
        .state
        .config
        .result_animations
        .set(Trigger::A, NONE);
    controller.on_event(screen(true, None, false), now);
    let actions = controller.on_event(screen(false, Some("A"), false), now);
    assert!(animations(&actions).is_empty(), "{actions:?}");
}

#[test]
fn uncalibrated_he_pad_launches_gui_calibration_once() {
    let (mut controller, _) = left_alone_foreign_pad();
    controller.state.foreign_pad = false;
    controller
        .state
        .device_info
        .as_mut()
        .unwrap()
        .he_calibration = true;
    let now = Instant::now();

    // 1. Status with locked calibration triggers LaunchGuiCalibration
    let actions = controller.on_event(
        RuntimeEvent::DeviceStatus {
            display_asleep: false,
            key3: opad_model::Key3Counters::default(),
            latency: opad_model::LatencyStats::default(),
            he_calibration: Some(opad_model::HeCalibrationStatus {
                key1_calibrated: false,
                key2_calibrated: false,
                is_locked: true,
                is_calibrating: false,
                ..Default::default()
            }),
        },
        now,
    );
    assert!(actions.contains(&RuntimeAction::LaunchGuiCalibration));

    // 2. Subsequent status does not trigger LaunchGuiCalibration again
    let actions2 = controller.on_event(
        RuntimeEvent::DeviceStatus {
            display_asleep: false,
            key3: opad_model::Key3Counters::default(),
            latency: opad_model::LatencyStats::default(),
            he_calibration: Some(opad_model::HeCalibrationStatus {
                key1_calibrated: false,
                key2_calibrated: false,
                is_locked: true,
                is_calibrating: false,
                ..Default::default()
            }),
        },
        now,
    );
    assert!(!actions2.contains(&RuntimeAction::LaunchGuiCalibration));

    // 3. Disconnect forgets the calibration state...
    controller.on_event(RuntimeEvent::DeviceDisconnected, now);
    assert!(controller.state.he_calibration.is_none());

    // ...but the same pad plugged in again, still uncalibrated, does not open
    // the app again: once per pad per daemon run (D2-13)
    let locked = || RuntimeEvent::DeviceStatus {
        display_asleep: false,
        key3: opad_model::Key3Counters::default(),
        latency: opad_model::LatencyStats::default(),
        he_calibration: Some(opad_model::HeCalibrationStatus {
            is_locked: true,
            ..Default::default()
        }),
    };
    controller.state.device_connected = true;
    let actions3 = controller.on_event(locked(), now);
    assert!(!actions3.contains(&RuntimeAction::LaunchGuiCalibration));

    // Another uncalibrated pad does
    controller.state.device_info.as_mut().unwrap().device_id = "OPAD-OTHER".into();
    let actions4 = controller.on_event(locked(), now);
    assert!(actions4.contains(&RuntimeAction::LaunchGuiCalibration));
}

#[test]
fn calibrated_he_and_mx_pads_do_not_launch_gui_calibration() {
    let (mut controller, _) = left_alone_foreign_pad();
    controller.state.foreign_pad = false;
    controller
        .state
        .device_info
        .as_mut()
        .unwrap()
        .he_calibration = true;
    let now = Instant::now();

    let actions = controller.on_event(
        RuntimeEvent::DeviceStatus {
            display_asleep: false,
            key3: opad_model::Key3Counters::default(),
            latency: opad_model::LatencyStats::default(),
            he_calibration: Some(opad_model::HeCalibrationStatus {
                key1_calibrated: true,
                key2_calibrated: true,
                is_locked: false,
                is_calibrating: false,
                ..Default::default()
            }),
        },
        now,
    );
    assert!(!actions.contains(&RuntimeAction::LaunchGuiCalibration));

    // MX pad (he_calibration: None in DeviceStatus) never launches calibration GUI
    controller
        .state
        .device_info
        .as_mut()
        .unwrap()
        .he_calibration = false;
    let actions_mx = controller.on_event(
        RuntimeEvent::DeviceStatus {
            display_asleep: false,
            key3: opad_model::Key3Counters::default(),
            latency: opad_model::LatencyStats::default(),
            he_calibration: None,
        },
        now,
    );
    assert!(!actions_mx.contains(&RuntimeAction::LaunchGuiCalibration));
}

#[test]
fn a_reconnect_does_not_launch_calibration_again_and_clears_progress() {
    let (mut controller, mut info) = left_alone_foreign_pad();
    info.he_calibration = true;
    let now = Instant::now();
    // The app opens once for this pad, not again when it is plugged back in
    // still uncalibrated (D2-13)
    for connection in 0..2 {
        controller.on_event(RuntimeEvent::DeviceConnected(info.clone(), None), now);
        for repeat in 0..3 {
            let actions = controller.on_event(
                RuntimeEvent::DeviceStatus {
                    display_asleep: false,
                    key3: opad_model::Key3Counters::default(),
                    latency: Default::default(),
                    he_calibration: Some(opad_model::HeCalibrationStatus {
                        is_locked: true,
                        ..Default::default()
                    }),
                },
                now,
            );
            assert_eq!(
                actions.contains(&RuntimeAction::LaunchGuiCalibration),
                connection == 0 && repeat == 0
            );
        }
        controller.on_event(
            RuntimeEvent::DeviceHeCalibrationProgress(opad_model::HeCalibrationProgress {
                stage: opad_model::HeCalStage::Rest,
                ..Default::default()
            }),
            now,
        );
        assert!(controller.state.latest_he_progress.is_some());
        controller.on_event(RuntimeEvent::DeviceDisconnected, now);
        assert!(controller.state.latest_he_progress.is_none());
    }
    // Late frames after disconnect and unsupported/MX HelloAck cannot leak progress.
    let progress = opad_model::HeCalibrationProgress {
        stage: opad_model::HeCalStage::Success,
        ..Default::default()
    };
    assert!(controller
        .on_event(
            RuntimeEvent::DeviceHeCalibrationProgress(progress.clone()),
            now
        )
        .is_empty());
    assert!(controller.state.latest_he_progress.is_none());
    info.he_calibration = false;
    controller.on_event(RuntimeEvent::DeviceConnected(info, None), now);
    assert!(controller
        .on_event(RuntimeEvent::DeviceHeCalibrationProgress(progress), now)
        .is_empty());
    assert!(controller.state.latest_he_progress.is_none());
}

/// F7: a pad that older firmware let use GPIO 8 (no longer a key pin) can
/// still change its other settings, but no key can be moved onto GPIO 8
#[tokio::test]
async fn a_pad_on_a_pin_no_longer_offered_keeps_it_but_cannot_choose_it() {
    let (mut controller, _) = left_alone_foreign_pad();
    controller.state.foreign_pad = false;
    controller.state.config.key1_gpio = 8;
    let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
    let device = MockDeviceLink::new(true);
    let log_hub = LogHub::new();
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    let daemon_state = Arc::new(Mutex::new(controller.state.clone()));
    let current = daemon_state.lock().config.clone();

    let mut brighter = current.clone();
    brighter.brightness = current.brightness.saturating_sub(1).max(1);
    let mut onto_gpio8 = current.clone();
    onto_gpio8.key1_gpio = 2;
    onto_gpio8.key2_gpio = 8;

    let ask = |cfg: DeviceConfig| {
        handle_ipc_request(
            IpcRequest::UpdateConfig(cfg),
            &daemon_state,
            &storage,
            &device,
            &log_hub,
            &pending_ops,
            None,
        )
    };
    match ask(brighter).await {
        IpcResponse::ConfigUpdated { config, .. } => assert_eq!(config.key1_gpio, 8),
        other => panic!("its other settings could not change: {other:?}"),
    }
    match ask(onto_gpio8).await {
        IpcResponse::OperationRejected { reason } => {
            assert!(reason.contains("Unsupported key 2 pin: GPIO8"), "{reason}")
        }
        other => panic!("moving a key onto GPIO 8 was accepted: {other:?}"),
    }
}

#[test]
fn a_screen_asleep_before_the_daemon_connected_is_known_from_the_status() {
    // The sleep log event went to an earlier daemon: only the status says it
    let (mut controller, _) = left_alone_foreign_pad();
    assert!(!controller.state.pad_activity.display_asleep);
    for asleep in [true, false] {
        controller.on_event(
            RuntimeEvent::DeviceStatus {
                display_asleep: asleep,
                key3: opad_model::Key3Counters::default(),
                latency: opad_model::LatencyStats::default(),
                he_calibration: None,
            },
            Instant::now(),
        );
        assert_eq!(controller.state.pad_activity.display_asleep, asleep);
    }
}

// D2-11: a pad reconnecting mid-map has its config saved once writes are
// allowed again, not dropped by the write guard.
#[tokio::test]
async fn a_config_adopted_mid_map_is_saved_after_the_map() {
    let now = Instant::now();
    let mut controller = RuntimeController::new(
        DeviceConfig::default(),
        Some(pad_info("OPAD-REPLUG")),
        counters("OPAD-REPLUG", 3, 10, 10),
        HashMap::new(),
        None,
        vec!["OPAD-REPLUG".to_string()],
        now,
    );
    controller.state.mode = RuntimeMode::Playing;
    let pad_cfg = DeviceConfig {
        debounce_us: DeviceConfig::default().debounce_us + 1000,
        ..DeviceConfig::default()
    };
    controller.on_event(
        RuntimeEvent::DeviceCounters(counters("OPAD-REPLUG", 3, 10, 10)),
        now,
    );
    let actions = controller.on_event(
        RuntimeEvent::DeviceConnected(pad_info("OPAD-REPLUG"), Some(pad_cfg.clone())),
        now,
    );
    assert!(!actions
        .iter()
        .any(|a| matches!(a, RuntimeAction::SaveDeviceConfig(_))));
    assert_eq!(controller.pending_ops.pending_saved_config, Some(pad_cfg));
}

#[test]
fn pre_calibration_firmware_status_does_not_launch_or_offer_calibration() {
    // Firmware from e23a43e..83c821d sends HeCalibrationStatus on every pad
    // (MX ones too) but HelloAck.he_calibration = false.
    let (mut controller, _) = left_alone_foreign_pad();
    controller.state.foreign_pad = false;
    assert!(
        !controller
            .state
            .device_info
            .as_ref()
            .unwrap()
            .he_calibration
    );
    let actions = controller.on_event(
        RuntimeEvent::DeviceStatus {
            display_asleep: false,
            key3: opad_model::Key3Counters::default(),
            latency: opad_model::LatencyStats::default(),
            he_calibration: Some(opad_model::HeCalibrationStatus {
                key1_calibrated: false,
                key2_calibrated: false,
                ..Default::default()
            }),
        },
        Instant::now(),
    );
    assert!(!actions.contains(&RuntimeAction::LaunchGuiCalibration));
    assert!(controller.state.he_calibration.is_none());
}
