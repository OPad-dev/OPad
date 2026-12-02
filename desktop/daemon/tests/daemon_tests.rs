use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::broadcast;

use opad_daemon::ipc_handlers::handle_ipc_request;
use opad_daemon::log_hub::LogHub;
use opad_daemon::runtime::{
    DaemonState, PendingOperations, RuntimeAction, RuntimeController, RuntimeEvent,
    COOLDOWN_DURATION,
};
use opad_daemon::sync::{key3_sync_target, perform_sync, DeviceLink};
use opad_device::{DeviceError, DeviceEvent};
use opad_ipc::{IpcRequest, IpcResponse, IPC_PROTOCOL_VERSION};
use opad_layout::{Layout, Screen};
use opad_model::ui_source::SourceValue;
use opad_model::{
    CounterSource, CounterState, DeviceConfig, DeviceInfo, JsonBackup, LogLevel, LogSource,
    RuntimeMode,
};
use opad_storage::Storage;

struct MockDeviceLink {
    event_tx: broadcast::Sender<DeviceEvent>,
    connected: Arc<AtomicBool>,
    sent_configs: Arc<Mutex<Vec<DeviceConfig>>>,
    sent_layouts: Arc<Mutex<Vec<Screen>>>,
    sent_syncs: Arc<Mutex<Vec<(CounterState, bool)>>>,
    /// Key 3's count each `send_counter_sync_key3` carried
    restored_key3: Mutex<Vec<Option<u64>>>,
    sync_response: Arc<Mutex<Option<Result<(), String>>>>,
    sync_seq: Arc<AtomicU32>,
    claimed_owners: Arc<Mutex<Vec<Vec<u8>>>>,
    /// When set, the mock applies the firmware's own acceptance rules against
    /// these counters and reports them back, as the pad does
    device_counters: Arc<Mutex<Option<CounterState>>>,
    he_capable: bool,
    /// HelloAck.tap_rate_per_second
    per_second: bool,
    cal_requests: Mutex<Vec<&'static str>>,
    progress_on_start: Option<Arc<Mutex<DaemonState>>>,
    /// The pad's answer to a SetConfig; `None` is a pad that never answers
    config_ack: Mutex<Option<Result<(), String>>>,
    /// Pin detection, board test and DataUpdate requests sent to the pad
    pad_tools: Mutex<Vec<&'static str>>,
}

impl MockDeviceLink {
    fn new(connected: bool) -> Self {
        let (event_tx, _) = broadcast::channel(64);
        Self {
            event_tx,
            connected: Arc::new(AtomicBool::new(connected)),
            sent_configs: Arc::new(Mutex::new(Vec::new())),
            sent_layouts: Arc::new(Mutex::new(Vec::new())),
            sent_syncs: Arc::new(Mutex::new(Vec::new())),
            restored_key3: Mutex::new(Vec::new()),
            sync_response: Arc::new(Mutex::new(Some(Ok(())))),
            sync_seq: Arc::new(AtomicU32::new(1)),
            claimed_owners: Arc::new(Mutex::new(Vec::new())),
            device_counters: Arc::new(Mutex::new(None)),
            he_capable: false,
            per_second: false,
            cal_requests: Mutex::new(Vec::new()),
            progress_on_start: None,
            config_ack: Mutex::new(Some(Ok(()))),
            pad_tools: Mutex::new(Vec::new()),
        }
    }
}

impl DeviceLink for MockDeviceLink {
    fn supports_he_calibration(&self) -> bool {
        self.he_capable
    }

    fn supports_tap_rate_per_second(&self) -> bool {
        self.per_second
    }

    async fn start_he_calibration(&self) -> Result<(), DeviceError> {
        self.cal_requests.lock().push("start");
        if let Some(state) = &self.progress_on_start {
            state.lock().latest_he_progress = Some(opad_model::HeCalibrationProgress {
                stage: opad_model::HeCalStage::Rest,
                ..Default::default()
            });
        }
        Ok(())
    }

    async fn cancel_he_calibration(&self) -> Result<(), DeviceError> {
        self.cal_requests.lock().push("cancel");
        Ok(())
    }

    async fn send_time_sync(&self) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn send_config(&self, config: &DeviceConfig) -> Result<(), DeviceError> {
        self.sent_configs.lock().push(config.clone());
        if let Some(answer) = self.config_ack.lock().clone() {
            let _ = self.event_tx.send(DeviceEvent::ConfigAck {
                seq: 0,
                success: answer.is_ok(),
                message: answer.err().unwrap_or_default(),
                current_config: Some(config.clone()),
            });
        }
        Ok(())
    }

    async fn send_layout(&self, screen: Screen, _layout: &Layout) -> Result<(), DeviceError> {
        self.sent_layouts.lock().push(screen);
        Ok(())
    }

    async fn reset_layout(&self, _screen: Screen) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn send_host_status(
        &self,
        _tosu_connected: bool,
        _is_playing: bool,
        _play_id: u32,
        _osu_active: bool,
    ) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn send_data_update(&self, _values: &[(u8, SourceValue)]) -> Result<(), DeviceError> {
        self.pad_tools.lock().push("data_update");
        Ok(())
    }

    async fn send_counter_sync_key3(
        &self,
        counters: &CounterState,
        force_restore: bool,
        lifetime_key3: Option<u64>,
    ) -> Result<u32, DeviceError> {
        self.restored_key3.lock().push(lifetime_key3);
        self.send_counter_sync(counters, force_restore).await
    }

    async fn send_counter_sync(
        &self,
        counters: &CounterState,
        force_restore: bool,
    ) -> Result<u32, DeviceError> {
        self.sent_syncs
            .lock()
            .push((counters.clone(), force_restore));
        let seq = self.sync_seq.fetch_add(1, Ordering::SeqCst);

        let mut device = self.device_counters.lock();
        if let Some(dev) = device.as_mut() {
            let non_monotonic = counters.counter_generation == dev.counter_generation
                && (counters.lifetime_key1 < dev.lifetime_key1
                    || counters.lifetime_key2 < dev.lifetime_key2);
            if !non_monotonic {
                *dev = counters.clone();
            }
            let _ = self.event_tx.send(DeviceEvent::CounterSyncResult {
                seq,
                success: !non_monotonic,
                message: if non_monotonic {
                    "non-monotonic".into()
                } else {
                    String::new()
                },
                state: Some(dev.clone()),
            });
            return Ok(seq);
        }
        drop(device);

        let resp_opt = self.sync_response.lock().clone();
        if let Some(resp) = resp_opt {
            let (success, message) = match resp {
                Ok(()) => (true, String::new()),
                Err(e) => (false, e),
            };
            let _ = self.event_tx.send(DeviceEvent::CounterSyncResult {
                seq,
                success,
                message,
                state: None,
            });
        }
        Ok(seq)
    }

    async fn claim_ownership(&self, owner_id: &[u8]) -> Result<(), DeviceError> {
        self.claimed_owners.lock().push(owner_id.to_vec());
        Ok(())
    }

    async fn request_status(&self) -> Result<(), DeviceError> {
        let _ = self.event_tx.send(DeviceEvent::StatusUpdate(
            opad_device::proto::DeviceStatus {
                state: opad_device::proto::DeviceState::Idle as i32,
                ..Default::default()
            },
        ));
        Ok(())
    }

    async fn request_logs(&self) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn reset_latency_stats(&self) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn send_detect_pin(
        &self,
        key_id: u32,
        _timeout_ms: u32,
        _exclude_gpio: u32,
    ) -> Result<(), DeviceError> {
        self.pad_tools.lock().push("detect_pin");
        let _ = self.event_tx.send(DeviceEvent::PinDetected {
            key_id,
            gpio: 5,
            success: true,
        });
        Ok(())
    }

    async fn run_board_test(&self) -> Result<(), DeviceError> {
        self.pad_tools.lock().push("board_test");
        Ok(())
    }

    fn supports_board_test(&self) -> bool {
        false
    }

    fn subscribe(&self) -> broadcast::Receiver<DeviceEvent> {
        self.event_tx.subscribe()
    }

    async fn pause_and_release(&self, _timeout: Duration) -> bool {
        self.connected.store(false, Ordering::SeqCst);
        true
    }

    fn resume(&self) {
        self.connected.store(true, Ordering::SeqCst);
    }

    fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }
}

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
            title: "Test Map".to_string(),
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
            title: "Test Map".to_string(),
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
            title: "Test Map 2".to_string(),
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
            title: "Test Map".to_string(),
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
            title: "Test Map".to_string(),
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
        RuntimeEvent::SyncCompleted {
            success: true,
            counters: synced.clone(),
            time_str: Some("2026-09-13T00:00:00Z".to_string()),
            error: None,
        },
        t_expired + Duration::from_millis(100),
    );
    assert_eq!(controller.state.mode, RuntimeMode::Idle);
    assert!(actions.contains(&RuntimeAction::SetStorageWritesAllowed(true)));
    assert_eq!(controller.state.counters.lifetime_key1, 100);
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
        IpcResponse::HandshakeRejected { reason, .. } => {
            assert!(reason.contains("9.9.9"), "{reason}");
            assert!(
                reason.contains("restart"),
                "the message must say what to do: {reason}"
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

fn pad_info(id: &str) -> DeviceInfo {
    DeviceInfo {
        key_count: 2,
        input_module: Default::default(),
        device_id: id.to_string(),
        board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
        firmware_version: "1.0.0".to_string(),
        protocol_version: 1,
        running_partition: None,

        he_input: false,

        he_calibration: false,
    }
}

fn counters(id: &str, generation: u32, k1: u64, k2: u64) -> CounterState {
    CounterState {
        device_id: id.to_string(),
        counter_generation: generation,
        lifetime_key1: k1,
        lifetime_key2: k2,
        map_key1: 0,
        map_key2: 0,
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
            title: "Map".to_string(),
            values: Vec::new(),
        },
        now,
    );

    for success in [true, false] {
        let actions = controller.on_event(
            RuntimeEvent::SyncCompleted {
                success,
                counters: controller.state.counters.clone(),
                time_str: None,
                error: if success {
                    None
                } else {
                    Some("not idle".to_string())
                },
            },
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
        RuntimeEvent::SyncCompleted {
            success: false,
            counters: CounterState::default(),
            time_str: None,
            error: Some("Device not in IDLE state within 3s timeout".to_string()),
        },
        now,
    );
    assert_eq!(controller.state.mode, RuntimeMode::Idle);
    assert!(actions.contains(&RuntimeAction::SetStorageWritesAllowed(true)));
    assert!(controller.state.last_sync_error.is_some());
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
            title: "Hotplug Map".to_string(),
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
            title: String::new(),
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

fn owner_bytes(install_id: &str) -> Vec<u8> {
    opad_daemon::identity::parse_owner_id(install_id)
        .expect("a valid install id")
        .to_vec()
}

fn ownership_controller(install_id: Option<&str>, known: Vec<String>) -> RuntimeController {
    let mut controller = RuntimeController::new(
        DeviceConfig::default(),
        None,
        CounterState::default(),
        HashMap::new(),
        None,
        known,
        Instant::now(),
    );
    controller.set_install_id(install_id.map(|s| s.to_string()));
    controller
}

fn pad(device_id: &str) -> DeviceInfo {
    DeviceInfo {
        key_count: 2,
        input_module: Default::default(),
        device_id: device_id.to_string(),
        board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
        firmware_version: "1.0.0".to_string(),
        protocol_version: 1,
        running_partition: None,

        he_input: false,

        he_calibration: false,
    }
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

/// State, storage, a mock pad, a log hub and the pending-operations queue:
/// everything `handle_ipc_request` takes.
type IpcFixture = (
    Arc<Mutex<DaemonState>>,
    Arc<Mutex<Option<Storage>>>,
    MockDeviceLink,
    LogHub,
    Arc<Mutex<PendingOperations>>,
);

fn firmware_update_fixture(mode: RuntimeMode, connected: bool) -> IpcFixture {
    let dev_info = DeviceInfo {
        key_count: 2,
        input_module: Default::default(),
        device_id: "OPAD-FW".to_string(),
        board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
        firmware_version: "1.0.0".to_string(),
        protocol_version: 1,
        running_partition: Some("ota_0".to_string()),

        he_input: false,

        he_calibration: false,
    };
    let counters = CounterState {
        device_id: "OPAD-FW".to_string(),
        counter_generation: 3,
        lifetime_key1: 100,
        lifetime_key2: 200,
        map_key1: 0,
        map_key2: 0,
    };
    let storage = Storage::open_in_memory().unwrap();
    storage.save_device_state(&dev_info, &counters).unwrap();

    let state = Arc::new(Mutex::new(DaemonState {
        mode,
        device_connected: connected,
        device_info: Some(dev_info),
        counters: counters.clone(),
        counters_source: CounterSource::Device,
        pc_counters: Some(counters.clone()),
        esp_counters: Some(counters),
        config: DeviceConfig::default(),
        last_sync_time: None,
        last_sync_error: None,
        storage_error: None,
        tosu_connected: false,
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

    (
        state,
        Arc::new(Mutex::new(Some(storage))),
        MockDeviceLink::new(connected),
        LogHub::new(),
        Arc::new(Mutex::new(PendingOperations::default())),
    )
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

/// Drives one full play session and returns the controller sitting in IDLE
/// with the backup armed, plus the instant the sync completed.
fn play_a_session(start: Instant) -> (RuntimeController, Instant) {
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
            title: "A Map".to_string(),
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
            title: "A Map".to_string(),
            values: Vec::new(),
        },
        ended,
    );
    assert_eq!(controller.state.mode, RuntimeMode::Cooldown);

    // Cooldown expires into SYNC
    let synced = ended + COOLDOWN_DURATION;
    let actions = controller.on_event(RuntimeEvent::Tick(synced), synced);
    assert_eq!(controller.state.mode, RuntimeMode::Sync);
    assert!(actions.contains(&RuntimeAction::TriggerSync));
    // Not yet: SYNC is not IDLE
    assert!(!actions.contains(&RuntimeAction::WriteAutoBackup));

    let _ = controller.on_event(
        RuntimeEvent::SyncCompleted {
            success: true,
            counters: CounterState::default(),
            time_str: Some("2026-09-17T00:00:00Z".to_string()),
            error: None,
        },
        synced,
    );
    assert_eq!(controller.state.mode, RuntimeMode::Idle);
    (controller, synced)
}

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
            title: "A Map".to_string(),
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
            title: "A Map".to_string(),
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
            title: "The Next Map".to_string(),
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
            title: "The Next Map".to_string(),
            values: Vec::new(),
        },
        ended,
    );
    let synced2 = ended + COOLDOWN_DURATION;
    let _ = controller.on_event(RuntimeEvent::Tick(synced2), synced2);
    let _ = controller.on_event(
        RuntimeEvent::SyncCompleted {
            success: true,
            counters: CounterState::default(),
            time_str: None,
            error: None,
        },
        synced2,
    );
    let due = synced2 + Duration::from_secs(20);
    let actions = controller.on_event(RuntimeEvent::Tick(due), due);
    assert!(actions.contains(&RuntimeAction::WriteAutoBackup));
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
        RuntimeEvent::SyncCompleted {
            success: true,
            counters: CounterState::default(),
            time_str: None,
            error: None,
        },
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
            title: "A Map".to_string(),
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
            title: "A Map".to_string(),
            values: Vec::new(),
        },
        ended,
    );
    let synced = ended + COOLDOWN_DURATION;
    let _ = controller.on_event(RuntimeEvent::Tick(synced), synced);
    let _ = controller.on_event(
        RuntimeEvent::SyncCompleted {
            success: false,
            counters: CounterState::default(),
            time_str: None,
            error: Some("the pad went away".to_string()),
        },
        synced,
    );
    let due = synced + Duration::from_secs(20);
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

/// Sets up a pad owned by another install with `pad_k` presses, and this PC's
/// stored counters for it at `pc_k`, then runs the automatic resolution.
async fn foreign_pad_with(
    pad_k: (u64, u64),
    pc_k: (u64, u64),
) -> (bool, DaemonState, MockDeviceLink) {
    let id = uuid::Uuid::new_v4().to_string();
    let other = uuid::Uuid::new_v4().to_string();
    let info = pad("OPAD-SHARED");
    let mut controller = ownership_controller(Some(&id), vec![info.device_id.clone()]);
    let now = Instant::now();
    controller.on_event(
        RuntimeEvent::DeviceCounters(counters(&info.device_id, 2, pad_k.0, pad_k.1)),
        now,
    );
    controller.on_event(RuntimeEvent::DeviceOwnership(owner_bytes(&other)), now);
    let actions = controller.on_event(RuntimeEvent::DeviceConnected(info.clone(), None), now);
    assert!(actions.contains(&RuntimeAction::TakeOverIfPadIsAhead));

    let storage = Storage::open_in_memory().unwrap();
    storage
        .save_device_state(&info, &counters(&info.device_id, 2, pc_k.0, pc_k.1))
        .unwrap();
    let storage = Arc::new(Mutex::new(Some(storage)));
    let device = MockDeviceLink::new(true);
    let daemon_state = Arc::new(Mutex::new(controller.state.clone()));
    let resolved = opad_daemon::ipc_handlers::take_over_if_pad_is_ahead(
        &daemon_state,
        &storage,
        &device,
        &LogHub::new(),
        &Arc::new(Mutex::new(PendingOperations::default())),
    )
    .await;
    let st = daemon_state.lock().clone();
    (resolved, st, device)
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

/// A foreign pad after the user said "leave it alone": the prompt is gone but
/// `foreign_pad` stays set.
fn left_alone_foreign_pad() -> (RuntimeController, DeviceInfo) {
    let info = pad("OPAD-THEIRS");
    let mut controller = ownership_controller(
        Some(&uuid::Uuid::new_v4().to_string()),
        vec![info.device_id.clone()],
    );
    let now = Instant::now();
    controller.on_event(
        RuntimeEvent::DeviceCounters(counters(&info.device_id, 4, 700, 800)),
        now,
    );
    controller.on_event(
        RuntimeEvent::DeviceOwnership(owner_bytes(&uuid::Uuid::new_v4().to_string())),
        now,
    );
    controller.on_event(RuntimeEvent::DeviceConnected(info.clone(), None), now);
    controller.state.pending_takeover = None;
    assert!(controller.state.foreign_pad);
    (controller, info)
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
        title: String::new(),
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
        title: String::new(),
        values: Vec::new(),
    };
    controller.on_event(play(true), now);
    controller.on_event(play(false), now);
    let after = now + COOLDOWN_DURATION + Duration::from_millis(1);
    let actions = controller.on_event(RuntimeEvent::Tick(after), after);
    assert!(actions.contains(&RuntimeAction::TriggerSync));
    assert_eq!(controller.state.mode, RuntimeMode::Sync);
}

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

    // The failure event, carrying the shared counters as main.rs now does
    let counters_now = daemon_state.lock().counters.clone();
    opad_daemon::runtime::apply_event(
        &mut controller,
        &daemon_state,
        &pending_ops,
        RuntimeEvent::SyncCompleted {
            success: false,
            counters: counters_now,
            time_str: None,
            error: Some("rejected".into()),
        },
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

fn idle_state(
    device_connected: bool,
    device_info: Option<DeviceInfo>,
    counters: CounterState,
) -> DaemonState {
    DaemonState {
        mode: RuntimeMode::Idle,
        device_connected,
        device_info,
        counters,
        counters_source: CounterSource::Device,
        pc_counters: None,
        esp_counters: None,
        config: DeviceConfig::default(),
        last_sync_time: None,
        last_sync_error: None,
        storage_error: None,
        tosu_connected: false,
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
    }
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

/// One connection served by the daemon's real connection loop, over an
/// in-memory stream, with the mock pad
fn serve(device: Arc<MockDeviceLink>) -> (tokio::io::DuplexStream, tokio::task::JoinHandle<()>) {
    let (client, mut server) = tokio::io::duplex(64 * 1024);
    let task = tokio::spawn(async move {
        let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
        let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
        let state = Arc::new(Mutex::new(idle_state(true, None, CounterState::default())));
        opad_daemon::ipc_handlers::serve_connection(
            &mut server,
            &state,
            &storage,
            &*device,
            &LogHub::new(),
            &pending_ops,
            None,
        )
        .await;
    });
    (client, task)
}

fn handshake(version: &str) -> IpcRequest {
    IpcRequest::Handshake {
        client_protocol: IPC_PROTOCOL_VERSION,
        client_version: version.to_string(),
    }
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

/// Issue #3: one telemetry frame on the play screen or the results screen
fn screen(playing: bool, results_grade: Option<&str>, other_player: bool) -> RuntimeEvent {
    RuntimeEvent::TosuTelemetry {
        beatmap: Default::default(),
        failed: false,
        clock: None,
        other_player,
        results_grade: results_grade.map(str::to_string),
        is_playing: playing,
        live_time_ms: 1000.0,
        title: String::new(),
        values: Vec::new(),
    }
}

fn animations(actions: &[RuntimeAction]) -> Vec<(u32, String)> {
    actions
        .iter()
        .filter_map(|a| match a {
            RuntimeAction::PlayAnimation { animation, grade } => Some((*animation, grade.clone())),
            _ => None,
        })
        .collect()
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
fn a_foreign_pad_gets_no_result_animation() {
    let (mut controller, _) = left_alone_foreign_pad();
    let now = Instant::now();
    controller.on_event(screen(true, None, false), now);
    let actions = controller.on_event(screen(false, Some("S"), false), now);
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

    let reset = {
        let (st, stg, dev, po, hub) = (
            daemon_state.clone(),
            storage.clone(),
            device.clone(),
            pending_ops.clone(),
            log_hub.clone(),
        );
        tokio::spawn(async move {
            handle_ipc_request(
                IpcRequest::ResetCounters { confirm: true },
                &st,
                &stg,
                &*dev,
                &hub,
                &po,
                None,
            )
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    // From here on the pad answers: the reset waits for its own ack (D2-02)
    *device.sync_response.lock() = Some(Ok(()));
    let _ = device.event_tx.send(DeviceEvent::CounterSyncResult {
        seq: 1,
        success: true,
        message: String::new(),
        state: None,
    });

    assert!(sync.await.unwrap().is_ok());
    assert!(matches!(
        reset.await.unwrap(),
        IpcResponse::CountersReset { .. }
    ));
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

/// A connection served like `serve`, with the state and the log in the
/// test's hands
struct Served {
    client: tokio::io::DuplexStream,
    task: tokio::task::JoinHandle<()>,
    state: Arc<Mutex<DaemonState>>,
    log: LogHub,
}

/// A handshaken connection to the real connection loop
async fn serve_handshaken() -> Served {
    let (mut client, mut server) = tokio::io::duplex(64 * 1024);
    let state = Arc::new(Mutex::new(idle_state(true, None, CounterState::default())));
    let log = LogHub::new();
    let task = tokio::spawn({
        let (state, log) = (state.clone(), log.clone());
        async move {
            let storage = Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap())));
            let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
            let device = MockDeviceLink::new(true);
            opad_daemon::ipc_handlers::serve_connection(
                &mut server,
                &state,
                &storage,
                &device,
                &log,
                &pending_ops,
                None,
            )
            .await;
        }
    });
    let resp = opad_ipc::send_request(&mut client, &handshake(env!("CARGO_PKG_VERSION")))
        .await
        .unwrap();
    assert!(matches!(resp, IpcResponse::HandshakeAck { .. }), "{resp:?}");
    Served {
        client,
        task,
        state,
        log,
    }
}

fn watch(request: IpcRequest) -> opad_ipc::Watch {
    opad_ipc::Watch {
        request,
        every_ms: 20,
    }
}

/// The next answer a subscribed connection is sent, or `None` when none
/// comes for a while
async fn pushed(client: &mut tokio::io::DuplexStream) -> Option<IpcResponse> {
    tokio::time::timeout(Duration::from_millis(300), opad_ipc::read_response(client))
        .await
        .ok()
        .map(|r| r.unwrap())
}

/// A watched answer is sent once, and again only when it changes
#[tokio::test]
async fn a_watch_sends_its_answer_once_and_again_when_it_changes() {
    let mut served = serve_handshaken().await;
    assert!(
        opad_ipc::subscribe(&mut served.client, vec![watch(IpcRequest::GetStatus)])
            .await
            .unwrap()
    );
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
    assert!(opad_ipc::subscribe(&mut served.client, vec![watch(logs)])
        .await
        .unwrap());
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
    assert!(opad_ipc::subscribe(&mut served.client, vec![watch(logs)])
        .await
        .unwrap());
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
    assert!(
        opad_ipc::subscribe(&mut served.client, vec![watch(IpcRequest::GetStatus)])
            .await
            .unwrap()
    );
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
    assert!(
        opad_ipc::subscribe(&mut served.client, vec![watch(IpcRequest::GetLayouts)])
            .await
            .unwrap()
    );
    assert!(matches!(
        pushed(&mut served.client).await,
        Some(IpcResponse::Layouts { .. })
    ));
    served.state.lock().tosu_connected = true;
    assert!(pushed(&mut served.client).await.is_none());

    // None at all: the connection goes quiet
    assert!(opad_ipc::subscribe(&mut served.client, vec![])
        .await
        .unwrap());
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
    assert!(
        opad_ipc::subscribe(&mut served.client, vec![watch(IpcRequest::GetStatus)])
            .await
            .unwrap()
    );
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
        title: "Map".to_string(),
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

/// A connected, idle daemon state for pad `id` with stored counters
fn idle_pad_state(
    id: &str,
    connected: bool,
) -> (Arc<Mutex<DaemonState>>, Arc<Mutex<Option<Storage>>>) {
    let dev = pad_info(id);
    let storage = Storage::open_in_memory().unwrap();
    storage
        .save_device_state(&dev, &counters(id, 3, 500, 600))
        .unwrap();
    storage.save_key3_lifetime(id, 70).unwrap();
    let mut state = RuntimeController::new(
        DeviceConfig::default(),
        Some(dev),
        counters(id, 3, 500, 600),
        HashMap::new(),
        None,
        vec![id.to_string()],
        Instant::now(),
    )
    .state;
    state.device_connected = connected;
    (
        Arc::new(Mutex::new(state)),
        Arc::new(Mutex::new(Some(storage))),
    )
}

async fn ipc(
    req: IpcRequest,
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    device: &MockDeviceLink,
) -> IpcResponse {
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    handle_ipc_request(
        req,
        state,
        storage,
        device,
        &LogHub::new(),
        &pending_ops,
        None,
    )
    .await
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
            title: "Map".to_string(),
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
    assert_eq!(*device.pad_tools.lock(), vec!["detect_pin", "data_update"]);
}
