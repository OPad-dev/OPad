//! The IPC handlers: handshake, subscriptions, flashing, firmware and app updates, and the requests that touch the pad.

mod common;
use common::*;

// 8. IPC handshake mismatch (P1-7); oversized frame (P2-6); second daemon refused (P2-6)
#[tokio::test]
async fn test_ipc_handshake_mismatch_and_protocol_version() {
    let storage = Arc::new(Mutex::new(None));
    let device = MockDeviceLink::new(false);
    let log_hub = LogHub::new();
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    let daemon_state = Arc::new(Mutex::new(DaemonState {
        mode: RuntimeMode::Idle,
        device_connected: false,
        device_info: None,
        counters: CounterState::default(),
        counters_source: CounterSource::Pc,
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

    // Protocol mismatch rejected
    let resp = handle_ipc_request(
        IpcRequest::Handshake {
            client_version: "0.9.0".to_string(),
            client_protocol: 999, // Mismatched protocol version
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
        IpcResponse::HandshakeRejected {
            daemon_protocol,
            reason,
            ..
        } => {
            assert_eq!(daemon_protocol, IPC_PROTOCOL_VERSION);
            assert!(reason.contains("mismatch"));
        }
        other => panic!("Expected HandshakeRejected, got {:?}", other),
    }

    // §U-2: a client from a different app version is rejected loudly. After an
    // in-place update the files on disk are new while this process is still
    // the old binary, and a new GUI must not talk to it.
    let resp = handle_ipc_request(
        IpcRequest::Handshake {
            client_version: "9.9.9".to_string(),
            client_protocol: IPC_PROTOCOL_VERSION,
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
        IpcResponse::HandshakeRejected {
            reason,
            daemon_version,
            ..
        } => {
            assert!(reason.contains("9.9.9"), "{reason}");
            assert!(
                reason.contains("restart"),
                "the message must say what to do: {reason}"
            );
            // The version, typed, for this release's clients...
            assert_eq!(daemon_version.as_deref(), Some(env!("CARGO_PKG_VERSION")));
            // ...and the sentence an app of the previous release parses to
            // restart whichever side is older. Pinned for one more release.
            assert!(
                reason.starts_with(&format!(
                    "Version mismatch: this client is 9.9.9 but the running daemon is {}.",
                    env!("CARGO_PKG_VERSION")
                )),
                "{reason}"
            );
        }
        other => panic!("Expected HandshakeRejected, got {:?}", other),
    }

    // Matching protocol and version accepted
    let resp = handle_ipc_request(
        IpcRequest::Handshake {
            client_version: env!("CARGO_PKG_VERSION").to_string(),
            client_protocol: IPC_PROTOCOL_VERSION,
        },
        &daemon_state,
        &storage,
        &device,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;

    assert!(matches!(resp, IpcResponse::HandshakeAck { .. }));
}

/// §U-2: an update must never be applied while a map is running, and asking
/// for one then must defer rather than fail.
#[tokio::test]
async fn test_install_update_is_refused_outside_idle() {
    let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
    let device = MockDeviceLink::new(false);
    let log_hub = LogHub::new();
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));

    for mode in [
        RuntimeMode::Playing,
        RuntimeMode::Cooldown,
        RuntimeMode::Sync,
    ] {
        let daemon_state = Arc::new(Mutex::new(DaemonState {
            mode,
            device_connected: false,
            device_info: None,
            counters: CounterState::default(),
            counters_source: CounterSource::Pc,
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

        let resp = handle_ipc_request(
            IpcRequest::InstallUpdate {
                component: opad_ipc::UpdateComponent::App,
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
            matches!(resp, IpcResponse::OperationDeferred { .. }),
            "{mode:?} must defer an install, got {resp:?}"
        );
    }
}

/// §U-3: automatic firmware updates are a setting like the others (on by
/// default); the firmware then installs itself only while the pad is unused
/// (firmware_update::auto_wait).
#[tokio::test]
async fn test_every_updater_is_a_setting() {
    let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
    let device = MockDeviceLink::new(false);
    let log_hub = LogHub::new();
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    let daemon_state = Arc::new(Mutex::new(DaemonState {
        mode: RuntimeMode::Idle,
        device_connected: false,
        device_info: None,
        counters: CounterState::default(),
        counters_source: CounterSource::Pc,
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

    for component in [
        opad_ipc::UpdateComponent::App,
        opad_ipc::UpdateComponent::Tosu,
        opad_ipc::UpdateComponent::Firmware,
    ] {
        let resp = handle_ipc_request(
            IpcRequest::SetUpdateEnabled {
                component,
                enabled: false,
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
            matches!(resp, IpcResponse::ConfigUpdated { .. }),
            "{resp:?}"
        );
    }
    let key = opad_daemon::updater::APP_ENABLED_KEY;
    assert_eq!(
        storage
            .lock()
            .as_ref()
            .unwrap()
            .get_app_state(key)
            .unwrap()
            .as_deref(),
        Some("0")
    );
}

// 9. LogHub since_seq paging (P2-2)
#[tokio::test]
async fn test_log_hub_since_seq_paging_and_ring() {
    let hub = LogHub::new();

    // Push 2100 entries into 2000-sized ring buffer
    for i in 1..=2100 {
        hub.push(
            LogSource::Host,
            LogLevel::Info,
            "test",
            format!("msg {}", i),
        );
    }

    // Paging with limit 50 from seq 0
    let (entries, latest) = hub.get_entries(Some(0), 50);
    assert_eq!(latest, 2100);
    assert_eq!(entries.len(), 50);
    // Oldest available entry in 2000-element buffer is 2100 - 2000 + 1 = 101
    assert_eq!(entries[0].seq, 101);
    assert_eq!(entries[49].seq, 150);

    // Page next 50 using since_seq = 150
    let (next_entries, _) = hub.get_entries(Some(150), 50);
    assert_eq!(next_entries.len(), 50);
    assert_eq!(next_entries[0].seq, 151);
    assert_eq!(next_entries[49].seq, 200);
}

// 10. queue does not block without a device (P1-8)
#[tokio::test]
async fn test_queue_does_not_block_without_device() {
    let (device_manager, _) = opad_device::DeviceManager::new_dummy();
    // Device is not connected
    assert!(!device_manager.is_connected());

    // Sending commands returns NotConnected immediately without blocking or hanging
    let res = device_manager.send_time_sync().await;
    assert!(matches!(res, Err(opad_device::DeviceError::NotConnected)));

    let res = device_manager.send_config(&DeviceConfig::default()).await;
    assert!(matches!(res, Err(opad_device::DeviceError::NotConnected)));

    let res = device_manager
        .send_host_status(false, false, 1, false)
        .await;
    assert!(matches!(res, Err(opad_device::DeviceError::NotConnected)));

    let res = device_manager
        .send_counter_sync(&CounterState::default(), false)
        .await;
    assert!(matches!(res, Err(opad_device::DeviceError::NotConnected)));
}

/// Its own answer, not a reused HandshakeAck the clients had to take for it
#[tokio::test]
async fn resetting_latency_stats_is_answered_as_such() {
    let (state, storage, device, log_hub, pending_ops) =
        firmware_update_fixture(RuntimeMode::Idle, true);
    let r = handle_ipc_request(
        IpcRequest::ResetLatencyStats,
        &state,
        &storage,
        &device,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;
    assert!(matches!(r, IpcResponse::LatencyStatsReset), "{r:?}");
}

#[tokio::test]
async fn test_firmware_offer_reports_the_pad_without_writing_anything() {
    let (state, storage, device, log_hub, pending_ops) =
        firmware_update_fixture(RuntimeMode::Idle, true);

    let r = handle_ipc_request(
        IpcRequest::GetFirmwareUpdate,
        &state,
        &storage,
        &device,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;

    let IpcResponse::FirmwareUpdateOffer(offer) = r else {
        panic!("expected an offer, got {r:?}");
    };
    assert_eq!(offer.installed.as_deref(), Some("1.0.0"));
    assert_eq!(offer.running_partition.as_deref(), Some("ota_0"));
    // No update worker in this test, so no verified manifest and nothing to
    // offer — but the question is still answerable and still writes nothing.
    assert!(offer.available.is_none());
    assert!(offer.consent_text.is_none());
    assert!(offer.blockers.is_empty(), "{:?}", offer.blockers);
    assert_eq!(device.sent_syncs.lock().len(), 0);
}

#[tokio::test]
async fn test_firmware_flash_without_consent_is_refused_before_anything_happens() {
    // §U-3b: "Explicit consent every time. Never automatic, never silent, not
    // even opt-in." confirm: false must not merely fail late — it must refuse.
    let (state, storage, device, log_hub, pending_ops) =
        firmware_update_fixture(RuntimeMode::Idle, true);

    let r = handle_ipc_request(
        IpcRequest::InstallFirmwareUpdate { confirm: false },
        &state,
        &storage,
        &device,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;

    match r {
        IpcResponse::OperationRejected { reason } => {
            assert!(reason.contains("confirmation"), "{reason}");
        }
        other => panic!("a flash without consent must be rejected, got {other:?}"),
    }
    // Nothing was synced, nothing was released, nothing was written
    assert_eq!(device.sent_syncs.lock().len(), 0);
    assert!(state.lock().device_connected);
}

#[tokio::test]
async fn test_firmware_flash_is_refused_during_gameplay_and_cooldown() {
    for mode in [RuntimeMode::Playing, RuntimeMode::Cooldown] {
        let (state, storage, device, log_hub, pending_ops) = firmware_update_fixture(mode, true);

        let r = handle_ipc_request(
            IpcRequest::InstallFirmwareUpdate { confirm: true },
            &state,
            &storage,
            &device,
            &log_hub,
            &pending_ops,
            None,
        )
        .await;

        match r {
            IpcResponse::OperationRejected { reason } => {
                assert!(reason.contains("busy"), "{mode:?}: {reason}");
            }
            other => panic!("{mode:?} must refuse a flash, got {other:?}"),
        }
        assert_eq!(device.sent_syncs.lock().len(), 0);
        assert!(state.lock().device_connected);
    }
}

#[tokio::test]
async fn test_firmware_flash_is_refused_with_no_pad_connected() {
    let (state, storage, device, log_hub, pending_ops) =
        firmware_update_fixture(RuntimeMode::Idle, false);

    let r = handle_ipc_request(
        IpcRequest::InstallFirmwareUpdate { confirm: true },
        &state,
        &storage,
        &device,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;

    match r {
        IpcResponse::OperationRejected { reason } => {
            assert!(reason.contains("not connected"), "{reason}");
        }
        other => panic!("expected a rejection, got {other:?}"),
    }
}

#[tokio::test]
async fn test_firmware_flash_is_refused_without_a_verified_manifest() {
    // Consent, IDLE and a connected pad are not enough: an image is only ever
    // taken from a manifest this daemon verified (§U-0.3).
    let (state, storage, device, log_hub, pending_ops) =
        firmware_update_fixture(RuntimeMode::Idle, true);

    let r = handle_ipc_request(
        IpcRequest::InstallFirmwareUpdate { confirm: true },
        &state,
        &storage,
        &device,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;

    match r {
        IpcResponse::Error(e) => assert!(e.contains("manifest"), "{e}"),
        other => panic!("expected a manifest error, got {other:?}"),
    }
    assert_eq!(device.sent_syncs.lock().len(), 0);
    assert!(state.lock().device_connected);
}

#[tokio::test]
async fn test_firmware_flash_is_refused_when_the_database_is_unavailable() {
    // Without storage the counters cannot be saved, so flashing could lose
    // them for good (§U-3b).
    let (state, _storage, device, log_hub, pending_ops) =
        firmware_update_fixture(RuntimeMode::Idle, true);
    let no_storage: Arc<Mutex<Option<Storage>>> = Arc::new(Mutex::new(None));

    let r = handle_ipc_request(
        IpcRequest::InstallFirmwareUpdate { confirm: true },
        &state,
        &no_storage,
        &device,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;

    match r {
        IpcResponse::OperationRejected { reason } => {
            assert!(reason.contains("database"), "{reason}");
        }
        other => panic!("expected a rejection, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Automatic JSON counter backups.
//
// The timing is the whole design: a backup is a storage write, so P1-3 forbids
// it during PLAYING and COOLDOWN, and the delay is what keeps it out of both.
// ---------------------------------------------------------------------------

/// Issue #8: firmware predating FLAG_PER_SECOND would show KPM under a KPS
/// label, so such a layout is refused for it; KPM layouts still go through
#[tokio::test]
async fn kps_layouts_are_refused_for_a_pad_that_shows_only_kpm() {
    use opad_layout::{Widget, WidgetKind, FLAG_PER_SECOND};
    let now = Instant::now();
    let controller = RuntimeController::new(
        DeviceConfig::default(),
        None,
        counters("OPAD-KPS", 1, 0, 0),
        HashMap::new(),
        None,
        vec!["OPAD-KPS".to_string()],
        now,
    );
    let mut state = controller.state.clone();
    state.device_connected = true;
    // In a map the layout goes out without waiting for the pad's ack
    state.mode = RuntimeMode::Playing;
    let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
    let log_hub = LogHub::new();
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));

    let mut rate = Widget::new(WidgetKind::Text);
    rate.source = opad_model::ui_source::PLAY_PPM_SONG;
    let kpm = Layout {
        background: 0,
        widgets: vec![rate.clone()],
    };
    rate.set_flag(FLAG_PER_SECOND, true);
    let kps = Layout {
        background: 0,
        widgets: vec![rate],
    };

    for per_second in [false, true] {
        let mut device = MockDeviceLink::new(true);
        device.per_second = per_second;
        let daemon_state = Arc::new(Mutex::new(state.clone()));
        let set = |layout: &Layout| {
            handle_ipc_request(
                IpcRequest::SetLayout {
                    screen: Screen::Playing,
                    layout: layout.clone(),
                },
                &daemon_state,
                &storage,
                &device,
                &log_hub,
                &pending_ops,
                None,
            )
        };
        let r = set(&kpm).await;
        assert!(matches!(r, IpcResponse::LayoutApplied { .. }), "{r:?}");
        let r = set(&kps).await;
        if per_second {
            assert!(matches!(r, IpcResponse::LayoutApplied { .. }), "{r:?}");
            assert_eq!(daemon_state.lock().custom_layouts[&Screen::Playing], kps);
        } else {
            match r {
                IpcResponse::OperationRejected { reason } => assert!(reason.contains("KPS")),
                other => panic!("not refused: {other:?}"),
            }
            assert_eq!(daemon_state.lock().custom_layouts[&Screen::Playing], kpm);
        }
        assert_eq!(device.sent_layouts.lock().len(), 1 + per_second as usize);
    }
}

/// DA#2: every handler that writes to the pad or syncs from it refuses while
/// the pad is being left alone, and writes nothing on either side.
#[tokio::test]
async fn pad_writing_requests_are_refused_for_a_foreign_pad() {
    let (controller, info) = left_alone_foreign_pad();
    let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
    let device = MockDeviceLink::new(true);
    let log_hub = LogHub::new();
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    let daemon_state = Arc::new(Mutex::new(controller.state.clone()));
    let config_before = daemon_state.lock().config.clone();

    let backup = opad_daemon::backup::current(&daemon_state, &storage).unwrap();
    let layout = Layout {
        background: 0,
        widgets: Vec::new(),
    };
    let mut new_config = config_before.clone();
    new_config.brightness = config_before.brightness.saturating_sub(1).max(1);

    let requests = vec![
        IpcRequest::ForceSync,
        IpcRequest::UpdateConfig(new_config),
        IpcRequest::SetLayout {
            screen: Screen::Idle,
            layout,
        },
        IpcRequest::ResetLayout {
            screen: Screen::Idle,
        },
        IpcRequest::ResetCounters { confirm: true },
        IpcRequest::RestoreDeviceFromPc { confirm: true },
        IpcRequest::ImportPcFromDevice { confirm: true },
        IpcRequest::ImportBackup {
            backup,
            confirm: true,
        },
    ];
    for req in requests {
        let label = format!("{req:?}");
        let resp = handle_ipc_request(
            req,
            &daemon_state,
            &storage,
            &device,
            &log_hub,
            &pending_ops,
            None,
        )
        .await;
        match resp {
            IpcResponse::Error(reason) => {
                assert!(reason.contains("another install"), "{label}: {reason}")
            }
            other => panic!("{label} was not refused: {other:?}"),
        }
    }

    assert!(device.sent_syncs.lock().is_empty());
    assert!(device.sent_configs.lock().is_empty());
    assert!(device.sent_layouts.lock().is_empty());
    let st = daemon_state.lock().clone();
    assert_eq!(st.config, config_before);
    assert_eq!(st.counters.lifetime_key1, 700, "counters untouched");
    assert!(st.custom_layouts.is_empty());
    assert!(
        storage
            .lock()
            .as_ref()
            .unwrap()
            .load_device_state(&info.device_id)
            .unwrap()
            .is_none(),
        "nothing saved under the foreign pad"
    );
    let pending = pending_ops.lock();
    assert!(pending.pending_config.is_none() && pending.pending_layouts.is_empty());
}

/// DC#2: ResumeDevice hands the port back at once, with no reconnect wait
#[tokio::test]
async fn resume_device_resumes_without_waiting_for_the_pad() {
    let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
    let device = MockDeviceLink::new(true);
    let log_hub = LogHub::new();
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    let daemon_state = Arc::new(Mutex::new(idle_state(true, None, CounterState::default())));

    let prepared = handle_ipc_request(
        IpcRequest::PrepareFlash,
        &daemon_state,
        &storage,
        &device,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;
    assert!(matches!(prepared, IpcResponse::ReadyForFlash { .. }));
    assert!(!device.is_connected(), "paused for the flash");

    let started = Instant::now();
    let resumed = tokio::time::timeout(
        Duration::from_secs(2),
        handle_ipc_request(
            IpcRequest::ResumeDevice,
            &daemon_state,
            &storage,
            &device,
            &log_hub,
            &pending_ops,
            None,
        ),
    )
    .await
    .expect("ResumeDevice must not wait for a reconnect");
    assert!(matches!(resumed, IpcResponse::DeviceResumed), "{resumed:?}");
    assert!(device.is_connected(), "resumed");
    assert!(started.elapsed() < Duration::from_secs(1));
}

/// DC#3: which connection holds a flash pause, so the daemon can resume the
/// pad when that connection drops
#[test]
fn a_flash_pause_is_held_from_ready_for_flash_until_released() {
    use opad_daemon::ipc_handlers::{holds_flash_pause, FlashStep};
    let ready = IpcResponse::ReadyForFlash { port: None };
    let rejected = IpcResponse::OperationRejected {
        reason: "playing".into(),
    };

    assert_eq!(FlashStep::of(&IpcRequest::PrepareFlash), FlashStep::Prepare);
    assert_eq!(FlashStep::of(&IpcRequest::FinishFlash), FlashStep::Release);
    assert_eq!(FlashStep::of(&IpcRequest::ResumeDevice), FlashStep::Release);
    assert_eq!(FlashStep::of(&IpcRequest::GetStatus), FlashStep::Other);

    // Only a granted PrepareFlash takes the pause
    assert!(holds_flash_pause(false, FlashStep::Prepare, &ready));
    assert!(!holds_flash_pause(false, FlashStep::Prepare, &rejected));
    // Other requests on the same connection keep it
    assert!(holds_flash_pause(
        true,
        FlashStep::Other,
        &IpcResponse::Error("x".into())
    ));
    // FinishFlash or ResumeDevice gives it back, whatever they answer
    assert!(!holds_flash_pause(
        true,
        FlashStep::Release,
        &IpcResponse::Error("did not reconnect".into())
    ));
    assert!(!holds_flash_pause(
        true,
        FlashStep::Release,
        &IpcResponse::DeviceResumed
    ));
}

/// A request before any handshake is refused, and the connection closed
/// before it could do anything to the pad
#[tokio::test]
async fn requests_before_a_handshake_are_refused() {
    let device = Arc::new(MockDeviceLink::new(true));
    let (mut client, task) = serve(device.clone());

    let resp = opad_ipc::send_request(&mut client, &IpcRequest::PrepareFlash)
        .await
        .unwrap();
    assert!(
        matches!(&resp, IpcResponse::Error(e) if e.contains("Handshake required")),
        "{resp:?}"
    );
    task.await.unwrap();
    assert!(opad_ipc::send_request(&mut client, &IpcRequest::GetStatus)
        .await
        .is_err());
    assert!(device.is_connected(), "the pad was never paused");
}

/// A rejected handshake ends the connection: the client cannot ignore the
/// rejection and carry on
#[tokio::test]
async fn a_rejected_handshake_closes_the_connection() {
    let device = Arc::new(MockDeviceLink::new(true));
    let (mut client, task) = serve(device.clone());

    let resp = opad_ipc::send_request(&mut client, &handshake("0.0.1-other"))
        .await
        .unwrap();
    assert!(
        matches!(resp, IpcResponse::HandshakeRejected { .. }),
        "{resp:?}"
    );
    task.await.unwrap();
    assert!(
        opad_ipc::send_request(&mut client, &IpcRequest::PrepareFlash)
            .await
            .is_err()
    );
    assert!(device.is_connected(), "the pad was never paused");
}

/// After a good handshake requests are served; a client that paused the pad
/// for a flash and vanished gets it resumed (DC#3, through the real loop)
#[tokio::test]
async fn a_handshaken_client_is_served_and_its_flash_pause_released_on_drop() {
    let device = Arc::new(MockDeviceLink::new(true));
    let (mut client, task) = serve(device.clone());

    let resp = opad_ipc::send_request(&mut client, &handshake(env!("CARGO_PKG_VERSION")))
        .await
        .unwrap();
    assert!(matches!(resp, IpcResponse::HandshakeAck { .. }), "{resp:?}");
    let resp = opad_ipc::send_request(&mut client, &IpcRequest::GetStatus)
        .await
        .unwrap();
    assert!(matches!(resp, IpcResponse::Status { .. }), "{resp:?}");
    let resp = opad_ipc::send_request(&mut client, &IpcRequest::PrepareFlash)
        .await
        .unwrap();
    assert!(
        matches!(resp, IpcResponse::ReadyForFlash { .. }),
        "{resp:?}"
    );
    assert!(!device.is_connected(), "paused for the flash");

    drop(client);
    task.await.unwrap();
    assert!(device.is_connected(), "resumed when the client left");
}

/// Issue #2: the history period applies at once, and the setting waits for
/// IDLE when gameplay blocks storage writes
#[tokio::test]
async fn the_tap_history_period_is_applied_now_and_saved_when_allowed() {
    let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
    let device = MockDeviceLink::new(false);
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    let state = Arc::new(Mutex::new(idle_state(false, None, CounterState::default())));
    let log_hub = LogHub::new();
    let ask =
        |req| handle_ipc_request(req, &state, &storage, &device, &log_hub, &pending_ops, None);

    match ask(IpcRequest::SetTapHistoryPeriod { days: 7 }).await {
        IpcResponse::TapStats(s) => {
            assert_eq!(s.period_days, 7);
            assert_eq!(s.history.map(|h| (h.period_days, h.attempts)), Some((7, 0)));
        }
        other => panic!("{other:?}"),
    }
    assert!(!state.lock().tap.period_unsaved);
    assert_eq!(
        storage.lock().as_ref().unwrap().tap_history_days().unwrap(),
        7
    );

    // Mid-map: shown at once, saved later
    storage.lock().as_ref().unwrap().set_writes_allowed(false);
    state.lock().mode = RuntimeMode::Playing;
    assert!(matches!(
        ask(IpcRequest::SetTapHistoryPeriod { days: 0 }).await,
        IpcResponse::TapStats(ref s) if s.period_days == 0
    ));
    assert!(state.lock().tap.period_unsaved);
    assert_eq!(
        storage.lock().as_ref().unwrap().tap_history_days().unwrap(),
        7
    );

    assert!(matches!(
        ask(IpcRequest::SetTapHistoryPeriod { days: 100_000 }).await,
        IpcResponse::Error(_)
    ));
    assert!(matches!(
        ask(IpcRequest::GetTapStats).await,
        IpcResponse::TapStats(ref s) if s.period_days == 0
    ));
}

/// The designer's live preview reads GetUiValues, so the tap rate the daemon
/// works out has to be in it alongside tosu's values
#[tokio::test]
async fn live_ui_values_include_the_tap_rate() {
    let storage = Arc::new(Mutex::new(None));
    let device = MockDeviceLink::new(false);
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    let state = Arc::new(Mutex::new(idle_state(false, None, CounterState::default())));
    state.lock().tap.snapshot.history = Some(opad_model::tap_rate::TapHistory {
        period_days: 30,
        attempts: 1,
        combined: opad_model::tap_rate::ChannelHistory {
            average_ppm: Some(194.0),
            ..Default::default()
        },
        ..Default::default()
    });
    let resp = handle_ipc_request(
        IpcRequest::GetUiValues,
        &state,
        &storage,
        &device,
        &LogHub::new(),
        &pending_ops,
        None,
    )
    .await;
    let IpcResponse::UiValues(values) = resp else {
        panic!("{resp:?}")
    };
    use opad_model::ui_source as src;
    assert!(values.contains(&(src::HISTORY_PPM_AVG, SourceValue::Number(194.0))));
    assert!(values.contains(&(src::PLAY_PPM, SourceValue::Clear)));
}

#[tokio::test]
async fn calibration_ipc_checks_connection_capability_ownership_and_idle() {
    for (connected, capable, foreign, mode, start) in [
        (false, true, false, RuntimeMode::Idle, true),
        (true, false, false, RuntimeMode::Idle, true),
        (true, true, true, RuntimeMode::Idle, true),
        (true, true, false, RuntimeMode::Playing, true),
        (true, true, false, RuntimeMode::Cooldown, true),
        (false, true, false, RuntimeMode::Idle, false),
        (true, false, false, RuntimeMode::Idle, false),
        (true, true, true, RuntimeMode::Idle, false),
    ] {
        let (state, storage, mut device, logs, pending) = firmware_update_fixture(mode, connected);
        device.he_capable = capable;
        state.lock().foreign_pad = foreign;
        let req = if start {
            IpcRequest::StartHeCalibration
        } else {
            IpcRequest::CancelHeCalibration
        };
        let response =
            handle_ipc_request(req, &state, &storage, &device, &logs, &pending, None).await;
        assert!(matches!(response, IpcResponse::Error(_)), "{response:?}");
        assert!(device.cal_requests.lock().is_empty());
    }
}

#[tokio::test]
async fn calibration_start_preserves_fast_progress_and_cancel_is_forwarded() {
    let (state, storage, mut device, logs, pending) =
        firmware_update_fixture(RuntimeMode::Idle, true);
    device.he_capable = true;
    device.progress_on_start = Some(state.clone());
    let response = handle_ipc_request(
        IpcRequest::StartHeCalibration,
        &state,
        &storage,
        &device,
        &logs,
        &pending,
        None,
    )
    .await;
    assert!(matches!(response, IpcResponse::HeCalibrationStarted));
    assert_eq!(
        state.lock().latest_he_progress.as_ref().unwrap().stage,
        opad_model::HeCalStage::Rest
    );
    let response = handle_ipc_request(
        IpcRequest::GetHeCalibrationProgress,
        &state,
        &storage,
        &device,
        &logs,
        &pending,
        None,
    )
    .await;
    assert!(matches!(
        response,
        IpcResponse::HeCalibrationProgress(Some(_))
    ));
    let response = handle_ipc_request(
        IpcRequest::CancelHeCalibration,
        &state,
        &storage,
        &device,
        &logs,
        &pending,
        None,
    )
    .await;
    assert!(matches!(response, IpcResponse::HeCalibrationCancelled));
    assert_eq!(*device.cal_requests.lock(), vec!["start", "cancel"]);
}

// Requests run concurrently, one task per connection. A handler that held the
// state lock while waiting for the storage lock, against one doing the
// reverse, stopped the daemon for good.
#[test]
fn concurrent_requests_never_hold_the_state_and_storage_locks_together() {
    let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
    let device = Arc::new(MockDeviceLink::new(false));
    let log_hub = Arc::new(LogHub::new());
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    let daemon_state = Arc::new(Mutex::new(DaemonState {
        mode: RuntimeMode::Idle,
        device_connected: false,
        // A known pad, so the status and the backup both read the storage
        device_info: Some(pad_info("LOCKS")),
        counters: counters("LOCKS", 1, 10, 20),
        counters_source: CounterSource::Pc,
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

    let requests: [fn() -> IpcRequest; 4] = [
        || IpcRequest::GetStatus,
        || IpcRequest::SetUpdateEnabled {
            component: opad_ipc::UpdateComponent::App,
            enabled: true,
        },
        || IpcRequest::ExportBackup,
        || IpcRequest::ResetCounters { confirm: true },
    ];
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    for make in requests {
        let (state, storage, device, log_hub, pending_ops, done_tx) = (
            daemon_state.clone(),
            storage.clone(),
            device.clone(),
            log_hub.clone(),
            pending_ops.clone(),
            done_tx.clone(),
        );
        // Plain threads: a deadlock must fail this test, not hang a runtime
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                for _ in 0..3000 {
                    handle_ipc_request(
                        make(),
                        &state,
                        &storage,
                        &*device,
                        &log_hub,
                        &pending_ops,
                        None,
                    )
                    .await;
                }
            });
            let _ = done_tx.send(());
        });
    }
    for _ in 0..requests.len() {
        done_rx
            .recv_timeout(Duration::from_secs(30))
            .expect("the handlers deadlocked on the state and storage locks");
    }
}

// One flash at a time. A second `opadctl flash` used to be told the port was
// ready while the first was still writing through it.
#[tokio::test]
async fn a_second_flash_is_refused_while_one_holds_the_pad() {
    let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
    let device = MockDeviceLink::new(true);
    let log_hub = LogHub::new();
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    let daemon_state = Arc::new(Mutex::new(idle_state(true, None, CounterState::default())));
    let ask = |req| {
        handle_ipc_request(
            req,
            &daemon_state,
            &storage,
            &device,
            &log_hub,
            &pending_ops,
            None,
        )
    };

    assert!(matches!(
        ask(IpcRequest::PrepareFlash).await,
        IpcResponse::ReadyForFlash { .. }
    ));
    match ask(IpcRequest::PrepareFlash).await {
        IpcResponse::OperationRejected { reason } => {
            assert!(reason.contains("already being flashed"), "{reason}")
        }
        other => panic!("a second flash was let in: {other:?}"),
    }
    // Handing the port back frees the pad for the next one
    assert!(matches!(
        ask(IpcRequest::ResumeDevice).await,
        IpcResponse::DeviceResumed
    ));
    assert!(daemon_state.lock().flash.is_none());
    assert!(matches!(
        ask(IpcRequest::PrepareFlash).await,
        IpcResponse::ReadyForFlash { .. }
    ));
}

// The daemon's own firmware update owns the port until the pad is back. A
// client resuming the device loop in the middle of it reopened the port the
// flasher was writing through.
#[tokio::test]
async fn a_client_cannot_resume_or_flash_during_the_daemons_firmware_update() {
    use opad_daemon::runtime::FlashHolder;
    let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
    // Paused by the firmware update: the mock reports that as not connected
    let device = MockDeviceLink::new(false);
    let log_hub = LogHub::new();
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    let daemon_state = Arc::new(Mutex::new(idle_state(false, None, CounterState::default())));
    daemon_state.lock().flash = Some(FlashHolder::FirmwareUpdate);
    let ask = |req| {
        handle_ipc_request(
            req,
            &daemon_state,
            &storage,
            &device,
            &log_hub,
            &pending_ops,
            None,
        )
    };

    for req in [
        IpcRequest::ResumeDevice,
        IpcRequest::FinishFlash,
        IpcRequest::PrepareFlash,
    ] {
        match ask(req.clone()).await {
            IpcResponse::OperationRejected { reason } => {
                assert!(reason.contains("firmware is being updated"), "{reason}")
            }
            other => panic!("{req:?} was accepted mid-update: {other:?}"),
        }
    }
    assert!(!device.is_connected(), "the device loop stayed paused");
    assert_eq!(daemon_state.lock().flash, Some(FlashHolder::FirmwareUpdate));
}

// "Settings saved" used to be answered whatever the pad did with them: the
// send result was thrown away and its ConfigAck never read.
#[tokio::test]
async fn a_config_the_pad_refuses_or_never_confirms_is_not_reported_as_saved() {
    let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
    let log_hub = LogHub::new();
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    let before = DeviceConfig::default();
    let mut dimmer = before.clone();
    dimmer.brightness = before.brightness.saturating_sub(10).max(1);

    for (answer, expected) in [
        (Some(Err("brightness out of range".to_string())), "rejected"),
        (None, "did not confirm"),
    ] {
        let device = MockDeviceLink::new(true);
        *device.config_ack.lock() = answer;
        let daemon_state = Arc::new(Mutex::new(idle_state(true, None, CounterState::default())));
        let resp = handle_ipc_request(
            IpcRequest::UpdateConfig(dimmer.clone()),
            &daemon_state,
            &storage,
            &device,
            &log_hub,
            &pending_ops,
            None,
        )
        .await;
        let said = match resp {
            IpcResponse::OperationRejected { reason } => reason,
            IpcResponse::Error(e) => e,
            other => panic!("reported as saved: {other:?}"),
        };
        assert!(said.contains(expected), "{said}");
        assert_eq!(daemon_state.lock().config, before, "the PC kept its config");
        assert_eq!(
            storage.lock().as_ref().unwrap().load_config().unwrap(),
            before,
            "nothing was saved"
        );
    }
}

// The pad keeps its own settings and they replace this PC's on connect, so
// one saved without the pad was silently undone. Only what this PC keeps for
// itself can change while the pad is away.
#[tokio::test]
async fn without_the_pad_only_this_pcs_own_settings_can_change() {
    let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
    let device = MockDeviceLink::new(false);
    let log_hub = LogHub::new();
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    let daemon_state = Arc::new(Mutex::new(idle_state(false, None, CounterState::default())));
    let ask = |cfg| {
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
    let before = DeviceConfig::default();

    let mut dimmer = before.clone();
    dimmer.brightness = before.brightness.saturating_sub(10).max(1);
    match ask(dimmer).await {
        IpcResponse::OperationRejected { reason } => {
            assert!(reason.contains("not connected"), "{reason}")
        }
        other => panic!("a pad setting was accepted without the pad: {other:?}"),
    }
    assert_eq!(daemon_state.lock().config, before);

    let mut elsewhere = before.clone();
    elsewhere.tosu_endpoint = "ws://127.0.0.1:24051/websocket/v2".to_string();
    let resp = ask(elsewhere.clone()).await;
    assert!(
        matches!(resp, IpcResponse::ConfigUpdated { .. }),
        "{resp:?}"
    );
    assert_eq!(daemon_state.lock().config, elsewhere);
    assert!(device.sent_configs.lock().is_empty());
}

/// A watched answer is sent once, and again only when it changes
#[tokio::test]
async fn a_watch_sends_its_answer_once_and_again_when_it_changes() {
    let mut served = serve_handshaken().await;
    opad_ipc::subscribe(&mut served.client, vec![watch(IpcRequest::GetStatus)])
        .await
        .unwrap();
    let first = pushed(&mut served.client).await;
    assert!(
        matches!(
            first,
            Some(IpcResponse::Status {
                tosu_connected: false,
                ..
            })
        ),
        "{first:?}"
    );
    // Many looks later nothing changed, so nothing was sent
    assert!(pushed(&mut served.client).await.is_none());

    served.state.lock().tosu_connected = true;
    let changed = pushed(&mut served.client).await;
    assert!(
        matches!(
            changed,
            Some(IpcResponse::Status {
                tosu_connected: true,
                ..
            })
        ),
        "{changed:?}"
    );
    assert!(pushed(&mut served.client).await.is_none());

    // The client leaving ends the connection, though nothing is being sent
    drop(served.client);
    tokio::time::timeout(Duration::from_secs(2), served.task)
        .await
        .expect("the connection ends when the client leaves")
        .unwrap();
}

/// A watched log sends each entry once, in order, and nothing in between
#[tokio::test]
async fn a_watched_log_sends_every_entry_once() {
    let mut served = serve_handshaken().await;
    served
        .log
        .push(LogSource::Program, LogLevel::Info, "test", "one");
    let logs = IpcRequest::GetLogEntries {
        since_seq: None,
        // Two at a time, so a burst has to arrive over several answers
        limit: 2,
        level: None,
        source: None,
    };
    opad_ipc::subscribe(&mut served.client, vec![watch(logs)])
        .await
        .unwrap();
    let messages = |resp: Option<IpcResponse>| match resp {
        Some(IpcResponse::LogEntries { entries, .. }) => {
            entries.into_iter().map(|e| e.message).collect::<Vec<_>>()
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(messages(pushed(&mut served.client).await), ["one"]);
    assert!(pushed(&mut served.client).await.is_none());

    for message in ["two", "three", "four"] {
        served
            .log
            .push(LogSource::Program, LogLevel::Info, "test", message);
    }
    let mut seen = messages(pushed(&mut served.client).await);
    seen.extend(messages(pushed(&mut served.client).await));
    assert_eq!(seen, ["two", "three", "four"]);
    assert!(pushed(&mut served.client).await.is_none());
}

/// An empty log still answers once, so the client knows it is subscribed
/// to it
#[tokio::test]
async fn a_watched_empty_log_answers_once() {
    let mut served = serve_handshaken().await;
    let logs = IpcRequest::GetLogEntries {
        since_seq: None,
        limit: 200,
        level: None,
        source: None,
    };
    opad_ipc::subscribe(&mut served.client, vec![watch(logs)])
        .await
        .unwrap();
    let first = pushed(&mut served.client).await;
    assert!(
        matches!(&first, Some(IpcResponse::LogEntries { entries, .. }) if entries.is_empty()),
        "{first:?}"
    );
    assert!(pushed(&mut served.client).await.is_none());
}

/// Only requests that read can be watched; a refused Subscribe leaves the
/// connection serving requests as before
#[tokio::test]
async fn a_request_that_changes_something_cannot_be_watched() {
    let mut served = serve_handshaken().await;
    for refused in [
        IpcRequest::ForceSync,
        IpcRequest::RestartPad,
        IpcRequest::PrepareFlash,
        IpcRequest::Subscribe { watches: vec![] },
    ] {
        let asked = vec![watch(IpcRequest::GetStatus), watch(refused)];
        let result = opad_ipc::subscribe(&mut served.client, asked).await;
        assert!(
            matches!(&result, Err(opad_ipc::IpcError::Protocol(e)) if e.contains("read")),
            "{result:?}"
        );
    }
    let too_many = vec![watch(IpcRequest::GetStatus); opad_ipc::MAX_WATCHES + 1];
    assert!(opad_ipc::subscribe(&mut served.client, too_many)
        .await
        .is_err());

    assert!(pushed(&mut served.client).await.is_none());
    let resp = opad_ipc::send_request(&mut served.client, &IpcRequest::GetStatus)
        .await
        .unwrap();
    assert!(matches!(resp, IpcResponse::Status { .. }), "{resp:?}");
}

/// A subscribed connection takes no request but another Subscribe, which
/// replaces its watches
#[tokio::test]
async fn a_subscribed_connection_only_takes_another_subscribe() {
    let mut served = serve_handshaken().await;
    opad_ipc::subscribe(&mut served.client, vec![watch(IpcRequest::GetStatus)])
        .await
        .unwrap();
    assert!(matches!(
        pushed(&mut served.client).await,
        Some(IpcResponse::Status { .. })
    ));

    // A request that would pause the pad is not run
    let resp = opad_ipc::send_request(&mut served.client, &IpcRequest::PrepareFlash)
        .await
        .unwrap();
    assert!(
        matches!(&resp, IpcResponse::Error(e) if e.contains("subscribed")),
        "{resp:?}"
    );
    assert!(served.state.lock().flash.is_none());

    // Other watches: their answers come, the old one's no longer do
    opad_ipc::subscribe(&mut served.client, vec![watch(IpcRequest::GetLayouts)])
        .await
        .unwrap();
    assert!(matches!(
        pushed(&mut served.client).await,
        Some(IpcResponse::Layouts { .. })
    ));
    served.state.lock().tosu_connected = true;
    assert!(pushed(&mut served.client).await.is_none());

    // None at all: the connection goes quiet
    opad_ipc::subscribe(&mut served.client, vec![])
        .await
        .unwrap();
    served.state.lock().custom_layouts.insert(
        Screen::Idle,
        Layout {
            background: 0,
            widgets: vec![],
        },
    );
    assert!(pushed(&mut served.client).await.is_none());
}

/// A request that arrives in two pieces is still read whole, however many
/// watches come due in between
#[tokio::test]
async fn a_watch_coming_due_does_not_break_a_request_being_read() {
    use tokio::io::AsyncWriteExt;
    let mut served = serve_handshaken().await;
    opad_ipc::subscribe(&mut served.client, vec![watch(IpcRequest::GetStatus)])
        .await
        .unwrap();
    assert!(matches!(
        pushed(&mut served.client).await,
        Some(IpcResponse::Status { .. })
    ));

    let payload = serde_json::to_vec(&IpcRequest::Subscribe {
        watches: vec![watch(IpcRequest::GetLayouts)],
    })
    .unwrap();
    let mut frame = (payload.len() as u32).to_le_bytes().to_vec();
    frame.extend(&payload);
    let (head, tail) = frame.split_at(7);
    served.client.write_all(head).await.unwrap();
    // The Status watch comes due several times, and sends, meanwhile
    for connected in [true, false, true] {
        served.state.lock().tosu_connected = connected;
        assert!(matches!(
            pushed(&mut served.client).await,
            Some(IpcResponse::Status { .. })
        ));
    }
    served.client.write_all(tail).await.unwrap();

    let ack = pushed(&mut served.client).await;
    assert!(matches!(ack, Some(IpcResponse::Subscribed)), "{ack:?}");
    assert!(matches!(
        pushed(&mut served.client).await,
        Some(IpcResponse::Layouts { .. })
    ));
}

// D2-01: a backup's pad settings cannot be imported with the pad away: its
// own copy would replace them on the next connect.
#[tokio::test]
async fn importing_pad_settings_without_the_pad_is_refused() {
    let id = "OPAD-AWAY";
    let (state, storage) = idle_pad_state(id, false);
    let device = MockDeviceLink::new(false);
    let changed = DeviceConfig {
        debounce_us: DeviceConfig::default().debounce_us + 1000,
        ..DeviceConfig::default()
    };
    let backup = JsonBackup::new(&pad_info(id), &counters(id, 3, 500, 600), &changed);
    let resp = ipc(
        IpcRequest::ImportBackup {
            backup,
            confirm: true,
        },
        &state,
        &storage,
        &device,
    )
    .await;
    assert!(
        matches!(resp, IpcResponse::OperationRejected { .. }),
        "{resp:?}"
    );
    assert_eq!(
        state.lock().config.debounce_us,
        DeviceConfig::default().debounce_us
    );
}

// D8-05: a replay or spectated play keeps the daemon's write guard (Playing)
// but does not put the pad in a map: no Quick Retry while watching.
#[tokio::test]
async fn watching_a_replay_does_not_put_the_pad_in_a_map() {
    let now = Instant::now();
    let mut controller = RuntimeController::new(
        DeviceConfig::default(),
        Some(pad_info("OPAD-W")),
        counters("OPAD-W", 1, 0, 0),
        HashMap::new(),
        None,
        vec!["OPAD-W".to_string()],
        now,
    );
    controller.state.device_connected = true;
    let actions = controller.on_event(
        RuntimeEvent::TosuTelemetry {
            beatmap: Default::default(),
            failed: false,
            clock: None,
            other_player: true,
            results_grade: None,
            is_playing: true,
            live_time_ms: 1000.0,
            values: Vec::new(),
        },
        now,
    );
    assert_eq!(controller.state.mode, RuntimeMode::Playing);
    assert!(actions.iter().any(|a| matches!(
        a,
        RuntimeAction::SendHostStatus {
            is_playing: false,
            ..
        }
    )));
    assert!(!actions.iter().any(|a| matches!(
        a,
        RuntimeAction::SendHostStatus {
            is_playing: true,
            ..
        }
    )));
}

/// The tools that reach into the pad (pin detection, the board test, the
/// easter egg) are refused during a map and its cooldown, and on a pad this
/// install must leave alone; nothing is sent to the pad then (D2-09)
#[tokio::test]
async fn pad_tools_are_refused_during_a_map_and_on_a_guarded_pad() {
    let tools = || {
        [
            IpcRequest::DetectPin {
                key_id: 1,
                timeout_ms: 1000,
                exclude_gpio: 0,
            },
            IpcRequest::RunBoardTest,
            IpcRequest::TriggerEasterEgg,
        ]
    };
    for mode in [RuntimeMode::Playing, RuntimeMode::Cooldown] {
        let (state, storage, device, log_hub, pending_ops) = firmware_update_fixture(mode, true);
        for req in tools() {
            let resp = handle_ipc_request(
                req.clone(),
                &state,
                &storage,
                &device,
                &log_hub,
                &pending_ops,
                None,
            )
            .await;
            assert!(
                matches!(resp, IpcResponse::Error(_)),
                "{req:?} in {mode:?}: {resp:?}"
            );
        }
        assert!(device.pad_tools.lock().is_empty(), "{mode:?}");
    }

    let (state, storage, device, log_hub, pending_ops) =
        firmware_update_fixture(RuntimeMode::Idle, true);
    state.lock().foreign_pad = true;
    for req in tools() {
        let resp = handle_ipc_request(
            req.clone(),
            &state,
            &storage,
            &device,
            &log_hub,
            &pending_ops,
            None,
        )
        .await;
        assert!(matches!(resp, IpcResponse::Error(_)), "{req:?}: {resp:?}");
    }
    assert!(device.pad_tools.lock().is_empty());

    // Idle and the pad is this install's: they go through
    state.lock().foreign_pad = false;
    let resp = handle_ipc_request(
        IpcRequest::DetectPin {
            key_id: 1,
            timeout_ms: 1000,
            exclude_gpio: 0,
        },
        &state,
        &storage,
        &device,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;
    assert!(
        matches!(resp, IpcResponse::PinDetected { success: true, .. }),
        "{resp:?}"
    );
    let resp = handle_ipc_request(
        IpcRequest::TriggerEasterEgg,
        &state,
        &storage,
        &device,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;
    assert!(matches!(resp, IpcResponse::EasterEggTriggered), "{resp:?}");
    // The egg's own animation id (F6-06), after source 67 for firmware
    // predating it, which then drops the unknown animation behind the egg
    assert_eq!(
        *device.pad_tools.lock(),
        vec!["detect_pin", "data_update", "easter_egg"]
    );
}
