//! What the daemon's tests share: the mock pad link and the fixtures that
//! build daemon state. Each tests/*.rs file uses its own part of it.
#![allow(dead_code, unused_imports)]

pub use parking_lot::Mutex;
pub use std::collections::HashMap;
pub use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
pub use std::sync::Arc;
pub use std::time::{Duration, Instant};

pub use tokio::sync::broadcast;

pub use opad_daemon::ipc_handlers::handle_ipc_request;
pub use opad_daemon::log_hub::LogHub;
pub use opad_daemon::runtime::{
    DaemonState, PendingOperations, RuntimeAction, RuntimeController, RuntimeEvent,
    COOLDOWN_DURATION,
};
pub use opad_daemon::sync::{key3_sync_target, perform_sync, DeviceLink};
pub use opad_device::{DeviceError, DeviceEvent};
pub use opad_ipc::{IpcRequest, IpcResponse, IPC_PROTOCOL_VERSION};
pub use opad_layout::{Layout, Screen};
pub use opad_model::ui_source::SourceValue;
pub use opad_model::{
    CounterSource, CounterState, DeviceConfig, DeviceInfo, JsonBackup, LogLevel, LogSource,
    RuntimeMode,
};
pub use opad_storage::Storage;

pub struct MockDeviceLink {
    pub event_tx: broadcast::Sender<DeviceEvent>,
    pub connected: Arc<AtomicBool>,
    pub sent_configs: Arc<Mutex<Vec<DeviceConfig>>>,
    pub sent_layouts: Arc<Mutex<Vec<Screen>>>,
    pub sent_syncs: Arc<Mutex<Vec<(CounterState, bool)>>>,
    /// Key 3's count each `send_counter_sync_key3` carried
    pub restored_key3: Mutex<Vec<Option<u64>>>,
    pub sync_response: Arc<Mutex<Option<Result<(), String>>>>,
    pub sync_seq: Arc<AtomicU32>,
    pub claimed_owners: Arc<Mutex<Vec<Vec<u8>>>>,
    /// When set, the mock applies the firmware's own acceptance rules against
    /// these counters and reports them back, as the pad does
    pub device_counters: Arc<Mutex<Option<CounterState>>>,
    pub he_capable: bool,
    /// HelloAck.tap_rate_per_second
    pub per_second: bool,
    pub cal_requests: Mutex<Vec<&'static str>>,
    pub progress_on_start: Option<Arc<Mutex<DaemonState>>>,
    /// The pad's answer to a SetConfig; `None` is a pad that never answers
    pub config_ack: Mutex<Option<Result<(), String>>>,
    /// Pin detection, board test and DataUpdate requests sent to the pad
    pub pad_tools: Mutex<Vec<&'static str>>,
}

impl MockDeviceLink {
    pub fn new(connected: bool) -> Self {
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
    fn capabilities(&self) -> opad_device::Capabilities {
        opad_device::Capabilities {
            he_calibration: self.he_capable,
            tap_rate_per_second: self.per_second,
            ..Default::default()
        }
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

    async fn play_animation(&self, animation: u32, _grade: &str) -> Result<(), DeviceError> {
        if animation == opad_model::result_anim::EASTER_EGG {
            self.pad_tools.lock().push("easter_egg");
        }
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

pub fn pad_info(id: &str) -> DeviceInfo {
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

pub fn counters(id: &str, generation: u32, k1: u64, k2: u64) -> CounterState {
    CounterState {
        device_id: id.to_string(),
        counter_generation: generation,
        lifetime_key1: k1,
        lifetime_key2: k2,
        map_key1: 0,
        map_key2: 0,
    }
}

pub fn owner_bytes(install_id: &str) -> Vec<u8> {
    opad_daemon::identity::parse_owner_id(install_id)
        .expect("a valid install id")
        .to_vec()
}

pub fn ownership_controller(install_id: Option<&str>, known: Vec<String>) -> RuntimeController {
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

pub fn pad(device_id: &str) -> DeviceInfo {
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

/// State, storage, a mock pad, a log hub and the pending-operations queue:
/// everything `handle_ipc_request` takes.
pub type IpcFixture = (
    Arc<Mutex<DaemonState>>,
    Arc<Mutex<Option<Storage>>>,
    MockDeviceLink,
    LogHub,
    Arc<Mutex<PendingOperations>>,
);

pub fn firmware_update_fixture(mode: RuntimeMode, connected: bool) -> IpcFixture {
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

    (
        state,
        Arc::new(Mutex::new(Some(storage))),
        MockDeviceLink::new(connected),
        LogHub::new(),
        Arc::new(Mutex::new(PendingOperations::default())),
    )
}

/// Drives one full play session and returns the controller sitting in IDLE
/// with the backup armed, plus the instant the sync completed.
pub fn play_a_session(start: Instant) -> (RuntimeController, Instant) {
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
    assert_eq!(controller.state.mode, RuntimeMode::Cooldown);

    // Cooldown expires into SYNC
    let synced = ended + COOLDOWN_DURATION;
    let actions = controller.on_event(RuntimeEvent::Tick(synced), synced);
    assert_eq!(controller.state.mode, RuntimeMode::Sync);
    assert!(actions.contains(&RuntimeAction::TriggerSync));
    // Not yet: SYNC is not IDLE
    assert!(!actions.contains(&RuntimeAction::WriteAutoBackup));

    let _ = controller.on_event(
        RuntimeEvent::SyncCompleted(Ok((
            CounterState::default(),
            "2026-09-17T00:00:00Z".to_string(),
        ))),
        synced,
    );
    assert_eq!(controller.state.mode, RuntimeMode::Idle);
    (controller, synced)
}

/// Sets up a pad owned by another install with `pad_k` presses, and this PC's
/// stored counters for it at `pc_k`, then runs the automatic resolution.
pub async fn foreign_pad_with(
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

/// A foreign pad after the user said "leave it alone": the prompt is gone but
/// `foreign_pad` stays set.
pub fn left_alone_foreign_pad() -> (RuntimeController, DeviceInfo) {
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

pub fn idle_state(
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
    }
}

/// One connection served by the daemon's real connection loop, over an
/// in-memory stream, with the mock pad
pub fn serve(
    device: Arc<MockDeviceLink>,
) -> (tokio::io::DuplexStream, tokio::task::JoinHandle<()>) {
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

pub fn handshake(version: &str) -> IpcRequest {
    IpcRequest::Handshake {
        client_protocol: IPC_PROTOCOL_VERSION,
        client_version: version.to_string(),
    }
}

/// Issue #3: one telemetry frame on the play screen or the results screen
pub fn screen(playing: bool, results_grade: Option<&str>, other_player: bool) -> RuntimeEvent {
    RuntimeEvent::TosuTelemetry {
        beatmap: Default::default(),
        failed: false,
        clock: None,
        other_player,
        results_grade: results_grade.map(str::to_string),
        is_playing: playing,
        live_time_ms: 1000.0,
        values: Vec::new(),
    }
}

pub fn animations(actions: &[RuntimeAction]) -> Vec<(u32, String)> {
    actions
        .iter()
        .filter_map(|a| match a {
            RuntimeAction::PlayAnimation { animation, grade } => Some((*animation, grade.clone())),
            _ => None,
        })
        .collect()
}

/// A connection served like `serve`, with the state and the log in the
/// test's hands
pub struct Served {
    pub client: tokio::io::DuplexStream,
    pub task: tokio::task::JoinHandle<()>,
    pub state: Arc<Mutex<DaemonState>>,
    pub log: LogHub,
}

/// A handshaken connection to the real connection loop
pub async fn serve_handshaken() -> Served {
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

pub fn watch(request: IpcRequest) -> opad_ipc::Watch {
    opad_ipc::Watch {
        request,
        every_ms: 20,
    }
}

/// The next answer a subscribed connection is sent, or `None` when none
/// comes for a while
pub async fn pushed(client: &mut tokio::io::DuplexStream) -> Option<IpcResponse> {
    tokio::time::timeout(Duration::from_millis(300), opad_ipc::read_response(client))
        .await
        .ok()
        .map(|r| r.unwrap())
}

/// A connected, idle daemon state for pad `id` with stored counters
pub fn idle_pad_state(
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

pub async fn ipc(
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
