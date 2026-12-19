//! Counter syncs, resets, restores and backups between the pad and SQLite.

mod common;
use common::*;

// 2. PLAYING → COOLDOWN → PLAYING (no sync, no writes)
#[tokio::test]
async fn test_playing_cooldown_playing_no_sync() {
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

    // 1. Enter playing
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

    // 2. Map ends -> enters cooldown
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
        now + Duration::from_secs(1),
    );
    assert_eq!(controller.state.mode, RuntimeMode::Cooldown);
    assert!(actions.contains(&RuntimeAction::SetStorageWritesAllowed(false)));
    assert!(!actions.contains(&RuntimeAction::TriggerSync));

    // 3. User restarts or starts another map at 2 seconds into cooldown (< 5s deadline)
    let actions = controller.on_event(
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
        now + Duration::from_secs(3),
    );
    assert_eq!(controller.state.mode, RuntimeMode::Playing);
    assert_eq!(controller.cooldown_deadline, None);
    assert!(!actions.contains(&RuntimeAction::TriggerSync));
}

// 3. PLAYING → COOLDOWN → SYNC → IDLE (exactly one sync)
#[tokio::test]
async fn test_playing_cooldown_sync_idle_exactly_one_sync() {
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

    // 1. Playing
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
        now,
    );

    // 2. Left playing -> Cooldown
    let t_cooldown = now + Duration::from_secs(1);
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
        t_cooldown,
    );
    assert_eq!(controller.state.mode, RuntimeMode::Cooldown);

    // 3. Tick before deadline: no sync
    let actions = controller.on_event(
        RuntimeEvent::Tick(t_cooldown + Duration::from_secs(4)),
        t_cooldown + Duration::from_secs(4),
    );
    assert!(!actions.contains(&RuntimeAction::TriggerSync));
    assert_eq!(controller.state.mode, RuntimeMode::Cooldown);

    // 4. Tick after COOLDOWN_DURATION: enters Sync and triggers sync
    let t_expired = t_cooldown + COOLDOWN_DURATION + Duration::from_millis(10);
    let actions = controller.on_event(RuntimeEvent::Tick(t_expired), t_expired);
    assert_eq!(controller.state.mode, RuntimeMode::Sync);
    assert!(actions.contains(&RuntimeAction::TriggerSync));

    // 5. Subsequent ticks during Sync do NOT trigger another sync
    let actions2 = controller.on_event(
        RuntimeEvent::Tick(t_expired + Duration::from_millis(50)),
        t_expired + Duration::from_millis(50),
    );
    assert!(!actions2.contains(&RuntimeAction::TriggerSync));

    // 6. Sync completes -> transitions to Idle
    let synced = CounterState {
        device_id: "OPAD-01".to_string(),
        counter_generation: 1,
        lifetime_key1: 100,
        lifetime_key2: 200,
        map_key1: 0,
        map_key2: 0,
    };
    let actions = controller.on_event(
        RuntimeEvent::SyncCompleted(Ok((synced.clone(), "2026-09-13T00:00:00Z".to_string()))),
        t_expired + Duration::from_millis(100),
    );
    assert_eq!(controller.state.mode, RuntimeMode::Idle);
    assert!(actions.contains(&RuntimeAction::SetStorageWritesAllowed(true)));
    assert_eq!(controller.state.counters.lifetime_key1, 100);
}

// 6. device rejects sync → retry and error surfaced (P1-1)
#[tokio::test]
async fn test_device_rejects_sync_retries_and_surfaces_error() {
    let storage = Storage::open_in_memory().unwrap();
    let dev_info = DeviceInfo {
        key_count: 2,
        input_module: Default::default(),
        device_id: "OPAD-RETRY".to_string(),
        board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
        firmware_version: "1.0.0".to_string(),
        protocol_version: 1,
        running_partition: None,

        he_input: false,

        he_calibration: false,
    };
    let initial_counters = CounterState {
        device_id: "OPAD-RETRY".to_string(),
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
    // Configure device to reject sync with error message
    *device.sync_response.lock() = Some(Err("flash write failure".to_string()));

    let daemon_state = Arc::new(Mutex::new(DaemonState {
        mode: RuntimeMode::Idle,
        device_connected: true,
        device_info: Some(dev_info),
        counters: initial_counters,
        counters_source: CounterSource::Device,
        pc_counters: None,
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
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));

    let res = perform_sync(&daemon_state, &storage, &device, &pending_ops).await;
    assert!(res.is_err());
    // Verify all 3 retry attempts took place
    assert_eq!(device.sent_syncs.lock().len(), 3);
    // Verify error is surfaced in daemon state
    let st = daemon_state.lock();
    assert!(st
        .last_sync_error
        .as_ref()
        .unwrap()
        .contains("flash write failure"));
}

// 6b. The pad counted presses after the snapshot: the retry must carry them
#[tokio::test]
async fn a_non_monotonic_rejection_is_retried_with_the_pads_current_counters() {
    let storage = Storage::open_in_memory().unwrap();
    let dev_info = DeviceInfo {
        key_count: 2,
        input_module: Default::default(),
        device_id: "OPAD-RACE".to_string(),
        board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
        firmware_version: "1.0.0".to_string(),
        protocol_version: 1,
        running_partition: None,

        he_input: false,

        he_calibration: false,
    };
    let snapshot = CounterState {
        device_id: "OPAD-RACE".to_string(),
        counter_generation: 1,
        lifetime_key1: 10,
        lifetime_key2: 20,
        map_key1: 0,
        map_key2: 0,
    };
    storage.save_device_state(&dev_info, &snapshot).unwrap();
    let storage = Arc::new(Mutex::new(Some(storage)));

    let device = MockDeviceLink::new(true);
    // Five and seven presses landed on the pad since the snapshot
    *device.device_counters.lock() = Some(CounterState {
        lifetime_key1: 15,
        lifetime_key2: 27,
        ..snapshot.clone()
    });

    let daemon_state = Arc::new(Mutex::new(DaemonState {
        mode: RuntimeMode::Idle,
        device_connected: true,
        device_info: Some(dev_info),
        counters: snapshot,
        counters_source: CounterSource::Device,
        pc_counters: None,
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
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));

    let synced = perform_sync(&daemon_state, &storage, &device, &pending_ops)
        .await
        .expect("the second attempt carries the refreshed counters");
    let sent = device.sent_syncs.lock();
    assert_eq!(sent.len(), 2, "one rejection, then success");
    assert_eq!((sent[1].0.lifetime_key1, sent[1].0.lifetime_key2), (15, 27));
    assert_eq!((synced.lifetime_key1, synced.lifetime_key2), (15, 27));
}

// 7. JSON validation rules and preview/confirm (P1-5)
#[tokio::test]
async fn test_json_validation_preview_and_confirm() {
    let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
    let device = MockDeviceLink::new(true);
    let log_hub = LogHub::new();
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));

    let dev_info = DeviceInfo {
        key_count: 2,
        input_module: Default::default(),
        device_id: "OPAD-JSON".to_string(),
        board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
        firmware_version: "1.0.0".to_string(),
        protocol_version: 1,
        running_partition: None,

        he_input: false,

        he_calibration: false,
    };
    let current_counters = CounterState {
        device_id: "OPAD-JSON".to_string(),
        counter_generation: 2,
        lifetime_key1: 1000,
        lifetime_key2: 2000,
        map_key1: 0,
        map_key2: 0,
    };
    let daemon_state = Arc::new(Mutex::new(DaemonState {
        mode: RuntimeMode::Idle,
        device_connected: true,
        device_info: Some(dev_info.clone()),
        counters: current_counters.clone(),
        counters_source: CounterSource::Device,
        pc_counters: Some(current_counters.clone()),
        esp_counters: Some(current_counters.clone()),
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

    // 1. Preview with counter rollback & generation bump warnings
    let mut rollback_backup =
        JsonBackup::new(&dev_info, &current_counters, &DeviceConfig::default());
    rollback_backup.stats.lifetime_key1 = 500; // lower than 1000
    rollback_backup.device.counter_generation = 1; // lower than current 2

    let resp = handle_ipc_request(
        IpcRequest::PreviewImport(rollback_backup.clone()),
        &daemon_state,
        &storage,
        &device,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;

    match resp {
        IpcResponse::ImportPreview {
            device_id_matches,
            is_counter_rollback,
            warnings,
            ..
        } => {
            assert!(device_id_matches);
            assert!(is_counter_rollback);
            assert!(warnings.iter().any(|w| w.contains("rollback")));
            assert!(warnings.iter().any(|w| w.contains("bumped")));
        }
        other => panic!("Expected ImportPreview, got {:?}", other),
    }

    // 2. Import rejected without confirm
    let resp = handle_ipc_request(
        IpcRequest::ImportBackup {
            backup: rollback_backup.clone(),
            confirm: false,
        },
        &daemon_state,
        &storage,
        &device,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;
    assert!(matches!(resp, IpcResponse::OperationRejected { .. }));

    // 3. Import accepted with confirm: generation bumped to max(current, incoming) + 1 = 3
    let resp = handle_ipc_request(
        IpcRequest::ImportBackup {
            backup: rollback_backup,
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
    match resp {
        IpcResponse::BackupImported {
            success, counters, ..
        } => {
            assert!(success);
            assert_eq!(counters.counter_generation, 3);
            assert_eq!(counters.lifetime_key1, 500);
        }
        other => panic!("Expected BackupImported, got {:?}", other),
    }
}

// 7b. A three-key pad's backup restores key 3 and the game keys; an older
// backup leaves them as they are
#[tokio::test]
async fn test_json_import_restores_key3_and_game_keys() {
    let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
    let device = MockDeviceLink::new(true);
    let log_hub = LogHub::new();
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));

    let dev_info = DeviceInfo {
        key_count: 3,
        input_module: Default::default(),
        device_id: "OPAD-K3".to_string(),
        board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
        firmware_version: "1.0.0".to_string(),
        protocol_version: 1,
        running_partition: None,
        he_input: true,
        he_calibration: true,
    };
    let counters = CounterState {
        device_id: "OPAD-K3".to_string(),
        counter_generation: 2,
        lifetime_key1: 1000,
        lifetime_key2: 2000,
        map_key1: 0,
        map_key2: 0,
    };
    let daemon_state = Arc::new(Mutex::new(DaemonState {
        mode: RuntimeMode::Idle,
        device_connected: true,
        device_info: Some(dev_info.clone()),
        counters: counters.clone(),
        counters_source: CounterSource::Device,
        pc_counters: Some(counters.clone()),
        esp_counters: Some(counters.clone()),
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
        key3: Some(opad_model::Key3Counters {
            lifetime: 80,
            map: 0,
        }),
        pad_activity: Default::default(),
        flash: None,
    }));

    let backup_config = DeviceConfig {
        key3_hid_usage: 0x07, // D
        game_keys: 0b101,
        ..DeviceConfig::default()
    };
    let backup = JsonBackup::new(&dev_info, &counters, &backup_config).with_key3_lifetime(Some(70));
    assert_eq!(backup.config.key3.as_deref(), Some("D"));

    // Key 3's count going down is a rollback too
    let resp = handle_ipc_request(
        IpcRequest::PreviewImport(backup.clone()),
        &daemon_state,
        &storage,
        &device,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;
    match resp {
        IpcResponse::ImportPreview {
            current,
            is_counter_rollback,
            ..
        } => {
            assert!(is_counter_rollback);
            assert_eq!(current.unwrap().lifetime_key3, Some(80));
        }
        other => panic!("Expected ImportPreview, got {:?}", other),
    }

    let resp = handle_ipc_request(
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
    match resp {
        IpcResponse::BackupImported { config, .. } => {
            assert_eq!((config.key3_hid_usage, config.game_keys), (0x07, 0b101));
        }
        other => panic!("Expected BackupImported, got {:?}", other),
    }
    assert_eq!(*device.restored_key3.lock(), vec![Some(70)]);

    // An older backup (no key 3) keeps key 3, the game keys and key 3's count
    let mut older = JsonBackup::new(&dev_info, &counters, &DeviceConfig::default());
    older.config.key3 = None;
    older.config.game_keys = None;
    let resp = handle_ipc_request(
        IpcRequest::ImportBackup {
            backup: older,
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
    match resp {
        IpcResponse::BackupImported { config, .. } => {
            assert_eq!((config.key3_hid_usage, config.game_keys), (0x07, 0b101));
        }
        other => panic!("Expected BackupImported, got {:?}", other),
    }
    assert_eq!(*device.restored_key3.lock(), vec![Some(70), None]);
}

// R4/R6: syncs finish in the background. A result arriving after a map started must not pull
// the mode out of PLAYING or re-enable storage writes.
#[tokio::test]
async fn test_late_sync_result_does_not_leave_playing() {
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
        now,
    );

    for success in [true, false] {
        let actions = controller.on_event(
            RuntimeEvent::SyncCompleted(if success {
                Ok((
                    controller.state.counters.clone(),
                    "2026-01-01T00:00:00Z".to_string(),
                ))
            } else {
                Err("not idle".to_string())
            }),
            now,
        );
        assert_eq!(controller.state.mode, RuntimeMode::Playing);
        assert!(!actions.contains(&RuntimeAction::SetStorageWritesAllowed(true)));
    }
}

// A failed post-cooldown sync must return to IDLE with writes allowed (no stuck SYNC mode).
#[tokio::test]
async fn test_failed_sync_returns_to_idle() {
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
    controller.state.mode = RuntimeMode::Sync;
    let actions = controller.on_event(
        RuntimeEvent::SyncCompleted(Err("Device not in IDLE state within 3s timeout".to_string())),
        now,
    );
    assert_eq!(controller.state.mode, RuntimeMode::Idle);
    assert!(actions.contains(&RuntimeAction::SetStorageWritesAllowed(true)));
    assert!(controller.state.last_sync_error.is_some());
}

// perform_sync must not lift the storage write guard: if a map started while it ran, writes
// stay blocked until the runtime allows them again.
#[tokio::test]
async fn test_perform_sync_leaves_write_guard_to_runtime() {
    let dev = pad_info("OPAD-GUARD");
    let storage = Storage::open_in_memory().unwrap();
    storage
        .save_device_state(&dev, &counters("OPAD-GUARD", 1, 10, 10))
        .unwrap();
    let guard = storage.writes_allowed_handle();
    storage.set_writes_allowed(false);
    let storage = Arc::new(Mutex::new(Some(storage)));

    let mut state = RuntimeController::new(
        DeviceConfig::default(),
        Some(dev),
        counters("OPAD-GUARD", 1, 20, 20),
        HashMap::new(),
        None,
        vec!["OPAD-GUARD".to_string()],
        Instant::now(),
    )
    .state;
    state.device_connected = true;
    state.mode = RuntimeMode::Playing;
    let daemon_state = Arc::new(Mutex::new(state));
    let device = MockDeviceLink::new(true);
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));

    let _ = perform_sync(&daemon_state, &storage, &device, &pending_ops).await;

    assert!(!guard.load(Ordering::SeqCst));
    assert_eq!(daemon_state.lock().mode, RuntimeMode::Playing);
}

#[test]
fn test_key3_sync_target() {
    // A reset zeroes key 3 whatever either side holds
    assert_eq!(key3_sync_target(true, false, Some(70), Some(80)), Some(0));
    // An erased pad gets this PC's count back, never a lower one
    assert_eq!(key3_sync_target(false, true, Some(70), Some(0)), Some(70));
    assert_eq!(key3_sync_target(false, true, Some(70), None), Some(70));
    assert_eq!(key3_sync_target(false, true, Some(70), Some(90)), None);
    assert_eq!(key3_sync_target(false, true, None, Some(0)), None);
    // Otherwise the pad's count stands
    assert_eq!(key3_sync_target(false, false, Some(70), Some(0)), None);
}

// Key 3's count comes back to a pad whose NVS was erased, ordinary syncs
// record the pad's, and a counter reset zeroes it on both sides
#[tokio::test]
async fn test_key3_count_survives_an_erased_nvs_and_follows_a_reset() {
    let id = "OPAD-K3SYNC";
    let dev = pad_info(id);
    let storage = Storage::open_in_memory().unwrap();
    storage
        .save_device_state(&dev, &counters(id, 3, 500, 600))
        .unwrap();
    storage.save_key3_lifetime(id, 70).unwrap();
    let storage = Arc::new(Mutex::new(Some(storage)));

    let mut state = RuntimeController::new(
        DeviceConfig::default(),
        Some(dev),
        counters(id, 1, 0, 0),
        HashMap::new(),
        None,
        vec![id.to_string()],
        Instant::now(),
    )
    .state;
    state.device_connected = true;
    state.nvs_restore_pending = true;
    state.key3 = Some(opad_model::Key3Counters {
        lifetime: 0,
        map: 0,
    });
    let daemon_state = Arc::new(Mutex::new(state));
    let device = MockDeviceLink::new(true);
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    let log_hub = LogHub::new();
    let stored = |storage: &Arc<Mutex<Option<Storage>>>| {
        storage
            .lock()
            .as_ref()
            .unwrap()
            .load_key3_lifetime(id)
            .unwrap()
    };

    perform_sync(&daemon_state, &storage, &device, &pending_ops)
        .await
        .expect("the erased pad is restored");
    assert_eq!(*device.restored_key3.lock(), vec![Some(70)]);
    assert_eq!(stored(&storage), Some(70));

    // The pad counted on: an ordinary sync sends no key 3 and records the pad's
    {
        let mut st = daemon_state.lock();
        st.nvs_restore_pending = false;
        st.key3 = Some(opad_model::Key3Counters {
            lifetime: 75,
            map: 0,
        });
    }
    perform_sync(&daemon_state, &storage, &device, &pending_ops)
        .await
        .expect("ordinary sync");
    assert_eq!(device.restored_key3.lock().last(), Some(&None));
    assert_eq!(stored(&storage), Some(75));

    let resp = handle_ipc_request(
        IpcRequest::ResetCounters { confirm: true },
        &daemon_state,
        &storage,
        &device,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;
    assert!(
        matches!(resp, IpcResponse::CountersReset { .. }),
        "{resp:?}"
    );
    assert_eq!(device.restored_key3.lock().last(), Some(&Some(0)));
    assert_eq!(stored(&storage), Some(0));
}

#[tokio::test]
async fn the_periodic_idle_sync_does_not_arm_a_backup() {
    // Only a play session's sync arms one. Otherwise an idle machine would
    // rotate the whole directory away every 50 minutes and lose the real ones.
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
        RuntimeEvent::SyncCompleted(Ok((
            CounterState::default(),
            "2026-01-01T00:00:00Z".to_string(),
        ))),
        start,
    );
    assert_eq!(controller.backup_deadline, None);

    let due = start + Duration::from_secs(60);
    let actions = controller.on_event(RuntimeEvent::Tick(due), due);
    assert!(!actions.contains(&RuntimeAction::WriteAutoBackup));
}

#[tokio::test]
async fn a_failed_post_play_sync_still_gets_a_backup() {
    // The sync failing is precisely when the counters in memory are the only
    // record, so this is the case the feature exists for.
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
    let ended = start + Duration::from_secs(60);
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
    let synced = ended + COOLDOWN_DURATION;
    let _ = controller.on_event(RuntimeEvent::Tick(synced), synced);
    let _ = controller.on_event(
        RuntimeEvent::SyncCompleted(Err("the pad went away".to_string())),
        synced,
    );
    let due = synced + Duration::from_secs(20);
    let actions = controller.on_event(RuntimeEvent::Tick(due), due);
    assert!(actions.contains(&RuntimeAction::WriteAutoBackup));
}

// A known pad whose NVS was erased reports generation 1 and zero counters.
// Its default config must not replace ours, and the flag asks for a restore.
#[tokio::test]
async fn a_known_pad_with_erased_nvs_is_restored_not_adopted() {
    let now = Instant::now();
    let ours = DeviceConfig {
        key1_hid_usage: 0x04, // 'a', not the firmware default
        ..Default::default()
    };
    let mut controller = RuntimeController::new(
        ours.clone(),
        Some(pad_info("OPAD-WIPED")),
        counters("OPAD-WIPED", 1, 5000, 4000),
        HashMap::new(),
        None,
        vec!["OPAD-WIPED".to_string()],
        now,
    );
    let _ = controller.on_event(
        RuntimeEvent::DeviceCounters(counters("OPAD-WIPED", 1, 0, 0)),
        now,
    );
    let actions = controller.on_event(
        RuntimeEvent::DeviceConnected(pad_info("OPAD-WIPED"), Some(DeviceConfig::default())),
        now,
    );

    assert!(controller.state.nvs_restore_pending);
    assert_eq!(controller.state.config.key1_hid_usage, 0x04);
    assert!(actions
        .iter()
        .any(|a| matches!(a, RuntimeAction::SendConfig(c) if c.key1_hid_usage == 0x04)));
    assert!(!actions
        .iter()
        .any(|a| matches!(a, RuntimeAction::SaveDeviceConfig(_))));
    assert!(actions.contains(&RuntimeAction::TriggerSync));
}

// The same pad with its counters intact adopts the pad's config as before
#[tokio::test]
async fn a_known_pad_with_its_counters_is_not_flagged() {
    let now = Instant::now();
    let mut controller = RuntimeController::new(
        DeviceConfig::default(),
        Some(pad_info("OPAD-FINE")),
        counters("OPAD-FINE", 1, 5000, 4000),
        HashMap::new(),
        None,
        vec!["OPAD-FINE".to_string()],
        now,
    );
    let _ = controller.on_event(
        RuntimeEvent::DeviceCounters(counters("OPAD-FINE", 1, 5001, 4000)),
        now,
    );
    let _ = controller.on_event(
        RuntimeEvent::DeviceConnected(pad_info("OPAD-FINE"), Some(DeviceConfig::default())),
        now,
    );
    assert!(!controller.state.nvs_restore_pending);
}

// ---------------------------------------------------------------------------
// Prompts only when this PC would lose presses
// ---------------------------------------------------------------------------

/// The same pad once it is ours again syncs after the map as before.
#[test]
fn a_map_played_on_our_pad_still_ends_in_a_sync() {
    let (mut controller, _) = left_alone_foreign_pad();
    controller.state.foreign_pad = false;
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
    let after = now + COOLDOWN_DURATION + Duration::from_millis(1);
    let actions = controller.on_event(RuntimeEvent::Tick(after), after);
    assert!(actions.contains(&RuntimeAction::TriggerSync));
    assert_eq!(controller.state.mode, RuntimeMode::Sync);
}

/// DA#5: counters the pad rejected are not presented as the pad's
#[tokio::test]
async fn a_failed_sync_leaves_the_pads_counters_in_memory() {
    let info = pad_info("OPAD-REJECT");
    let pc = counters("OPAD-REJECT", 1, 100, 200);
    let on_pad = counters("OPAD-REJECT", 1, 10, 20);
    let storage = Storage::open_in_memory().unwrap();
    storage.save_device_state(&info, &pc).unwrap();
    let storage = Arc::new(Mutex::new(Some(storage)));

    let now = Instant::now();
    let mut controller = RuntimeController::new(
        DeviceConfig::default(),
        Some(info.clone()),
        pc.clone(),
        HashMap::new(),
        None,
        vec![info.device_id.clone()],
        now,
    );
    controller.state.device_connected = true;
    controller.state.counters = on_pad.clone();
    controller.state.esp_counters = Some(on_pad.clone());
    controller.state.counters_source = CounterSource::Device;
    let daemon_state = Arc::new(Mutex::new(controller.state.clone()));

    let device = MockDeviceLink::new(true);
    *device.sync_response.lock() = Some(Err("rejected".to_string()));
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    let res = perform_sync(&daemon_state, &storage, &device, &pending_ops).await;
    assert!(res.is_err());
    let (sent, _) = device.sent_syncs.lock()[0].clone();
    assert_eq!((sent.lifetime_key1, sent.lifetime_key2), (100, 200));

    {
        let st = daemon_state.lock();
        assert_eq!(st.counters, on_pad, "not the reconciled values");
        assert_eq!(st.esp_counters.as_ref(), Some(&on_pad));
        assert!(st.last_sync_error.is_some());
    }
    let stored = storage
        .lock()
        .as_ref()
        .unwrap()
        .load_device_state(&info.device_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        (stored.lifetime_key1, stored.lifetime_key2),
        (100, 200),
        "SQLite keeps the reconciled row"
    );

    // The failure event carries no counters: the shared ones stay
    opad_daemon::runtime::apply_event(
        &mut controller,
        &daemon_state,
        &pending_ops,
        RuntimeEvent::SyncCompleted(Err("rejected".into())),
        now,
    );
    assert_eq!(daemon_state.lock().counters, on_pad);
}

/// DA#8: a ResetCounters made while no pad is connected is pushed, forced, by
/// the next sync, even though the pad reported its old counters on connect.
#[tokio::test]
async fn a_counter_reset_while_disconnected_survives_the_next_connect() {
    for known_pad in [false, true] {
        let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
        let device = MockDeviceLink::new(false);
        let log_hub = LogHub::new();
        let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
        let info = DeviceInfo {
            key_count: 2,
            input_module: Default::default(),
            device_id: "OPAD-RESET".to_string(),
            board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
            firmware_version: "1.0.0".to_string(),
            protocol_version: 1,
            running_partition: None,

            he_input: false,

            he_calibration: false,
        };
        let pad_counters = CounterState {
            device_id: info.device_id.clone(),
            counter_generation: 3,
            lifetime_key1: 1000,
            lifetime_key2: 2000,
            map_key1: 0,
            map_key2: 0,
        };
        let daemon_state = Arc::new(Mutex::new(idle_state(
            false,
            known_pad.then(|| info.clone()),
            if known_pad {
                pad_counters.clone()
            } else {
                CounterState::default()
            },
        )));

        let resp = handle_ipc_request(
            IpcRequest::ResetCounters { confirm: true },
            &daemon_state,
            &storage,
            &device,
            &log_hub,
            &pending_ops,
            None,
        )
        .await;
        assert!(
            matches!(resp, IpcResponse::CountersReset { .. }),
            "{resp:?}"
        );
        assert!(device.sent_syncs.lock().is_empty());
        assert!(pending_ops.lock().pending_device_push.is_some());

        // The pad connects and reports its old counters
        {
            let mut st = daemon_state.lock();
            st.device_connected = true;
            st.device_info = Some(info.clone());
            st.counters = pad_counters.clone();
        }
        device.connected.store(true, Ordering::SeqCst);
        *device.device_counters.lock() = Some(pad_counters.clone());

        let synced = perform_sync(&daemon_state, &storage, &device, &pending_ops)
            .await
            .expect("sync");
        assert_eq!(
            (synced.lifetime_key1, synced.lifetime_key2),
            (0, 0),
            "known_pad={known_pad}"
        );
        assert!(synced.counter_generation > pad_counters.counter_generation);
        let sent = device.sent_syncs.lock().clone();
        assert!(sent.iter().all(|(_, force)| *force), "the reset is forced");
        assert_eq!(
            device
                .device_counters
                .lock()
                .as_ref()
                .map(|c| c.lifetime_key1),
            Some(0)
        );
        assert!(pending_ops.lock().pending_device_push.is_none());

        // Delivered once: the next sync is an ordinary one
        let _ = perform_sync(&daemon_state, &storage, &device, &pending_ops).await;
        assert!(!device.sent_syncs.lock().last().unwrap().1);
    }
}

/// A reset queued for one pad is not applied to a different pad.
#[tokio::test]
async fn a_queued_counter_reset_is_kept_for_its_own_pad() {
    let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
    let device = MockDeviceLink::new(true);
    let other = CounterState {
        device_id: "OPAD-OTHER".to_string(),
        counter_generation: 1,
        lifetime_key1: 50,
        lifetime_key2: 60,
        map_key1: 0,
        map_key2: 0,
    };
    *device.device_counters.lock() = Some(other.clone());
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    pending_ops.lock().pending_device_push = Some(opad_daemon::runtime::PendingCounterReset {
        device_id: Some("OPAD-RESET".to_string()),
    });
    let daemon_state = Arc::new(Mutex::new(idle_state(
        true,
        Some(DeviceInfo {
            key_count: 2,
            input_module: Default::default(),
            device_id: other.device_id.clone(),
            board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
            firmware_version: "1.0.0".to_string(),
            protocol_version: 1,
            running_partition: None,

            he_input: false,

            he_calibration: false,
        }),
        other.clone(),
    )));

    let synced = perform_sync(&daemon_state, &storage, &device, &pending_ops)
        .await
        .expect("sync");
    assert_eq!((synced.lifetime_key1, synced.lifetime_key2), (50, 60));
    assert!(!device.sent_syncs.lock()[0].1);
    assert!(pending_ops.lock().pending_device_push.is_some());
}

// A sync reads the counters, waits on the pad and writes them back. A reset
// answered while it waited was undone by that write.
#[tokio::test]
async fn a_reset_during_a_sync_is_not_undone_by_it() {
    let dev = pad_info("OPAD-RACE");
    let storage = Storage::open_in_memory().unwrap();
    storage
        .save_device_state(&dev, &counters("OPAD-RACE", 1, 10, 20))
        .unwrap();
    let storage = Arc::new(Mutex::new(Some(storage)));
    let mut state = RuntimeController::new(
        DeviceConfig::default(),
        Some(dev.clone()),
        counters("OPAD-RACE", 1, 10, 20),
        HashMap::new(),
        None,
        vec!["OPAD-RACE".to_string()],
        Instant::now(),
    )
    .state;
    state.device_connected = true;
    let daemon_state = Arc::new(Mutex::new(state));
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    let log_hub = Arc::new(LogHub::new());
    // The pad answers the sync only when the test says so
    let device = MockDeviceLink::new(true);
    *device.sync_response.lock() = None;
    let device = Arc::new(device);

    let sync = {
        let (st, stg, dev, po) = (
            daemon_state.clone(),
            storage.clone(),
            device.clone(),
            pending_ops.clone(),
        );
        tokio::spawn(async move { perform_sync(&st, &stg, &*dev, &po).await })
    };
    // The sync has read the counters and is waiting for the pad
    let deadline = Instant::now() + Duration::from_secs(5);
    while device.sent_syncs.lock().is_empty() {
        assert!(Instant::now() < deadline, "the sync never reached the pad");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let reset = handle_ipc_request(
        IpcRequest::ResetCounters { confirm: true },
        &daemon_state,
        &storage,
        &*device,
        &log_hub,
        &pending_ops,
        None,
    );
    let mut reset = std::pin::pin!(reset);
    // Polled once, the reset runs up to the counters lock the sync holds and
    // queues on it: the race this test is about, with no sleep to hope it
    let first = std::future::poll_fn(|cx| {
        std::task::Poll::Ready(std::future::Future::poll(reset.as_mut(), cx))
    })
    .await;
    assert!(first.is_pending(), "the reset did not wait for the sync");
    // From here on the pad answers: the reset waits for its own ack (D2-02)
    *device.sync_response.lock() = Some(Ok(()));
    let _ = device.event_tx.send(DeviceEvent::CounterSyncResult {
        seq: 1,
        success: true,
        message: String::new(),
        state: None,
    });

    assert!(sync.await.unwrap().is_ok());
    assert!(matches!(reset.await, IpcResponse::CountersReset { .. }));
    let now = daemon_state.lock().counters.clone();
    assert_eq!((now.lifetime_key1, now.lifetime_key2), (0, 0));
    let saved = storage
        .lock()
        .as_ref()
        .unwrap()
        .load_device_state("OPAD-RACE")
        .unwrap()
        .unwrap();
    assert_eq!((saved.lifetime_key1, saved.lifetime_key2), (0, 0));
}

// D2-02: a counter reset the pad did not take is not reported as done, and
// nothing is changed, Key 3 included (it does not heal at the next sync).
#[tokio::test]
async fn a_counter_reset_the_pad_did_not_take_changes_nothing() {
    let id = "OPAD-NOACK";
    let (state, storage) = idle_pad_state(id, true);
    let device = MockDeviceLink::new(true);
    *device.sync_response.lock() = Some(Err("busy".to_string()));

    let resp = ipc(
        IpcRequest::ResetCounters { confirm: true },
        &state,
        &storage,
        &device,
    )
    .await;
    assert!(
        !matches!(resp, IpcResponse::CountersReset { .. }),
        "{resp:?}"
    );
    assert_eq!(state.lock().counters.lifetime_key1, 500);
    let s = storage.lock();
    let s = s.as_ref().unwrap();
    assert_eq!(s.load_key3_lifetime(id).unwrap(), Some(70));
    assert_eq!(s.load_device_state(id).unwrap().unwrap().lifetime_key1, 500);
}

// D2-06: a burst of sync triggers runs the sync at most twice: the one
// running, and one more for everything that arrived meanwhile.
#[test]
fn a_burst_of_sync_triggers_runs_at_most_one_more_sync() {
    let gate = opad_daemon::sync::SyncGate::default();
    assert!(gate.request());
    for _ in 0..20 {
        assert!(!gate.request());
    }
    assert!(gate.finished(), "the triggers meanwhile run it once more");
    assert!(!gate.finished());
    assert!(gate.request(), "idle again: the next trigger starts a sync");
}
