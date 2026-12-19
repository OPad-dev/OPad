//! The daemon without its database: it says so, and refuses what would
//! need one, without touching the pad's counters

use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;

use opad_daemon::ipc_handlers::handle_ipc_request;
use opad_daemon::log_hub::LogHub;
use opad_daemon::runtime::{DaemonState, PendingOperations};
use opad_daemon::sync::perform_sync;
use opad_device::DeviceManager;
use opad_ipc::{IpcRequest, IpcResponse};
use opad_model::{CounterSource, CounterState, DeviceConfig, DeviceInfo, RuntimeMode};
use opad_storage::Storage;

#[tokio::test]
async fn test_sqlite_failure_isolation() {
    let (device_manager, _) = DeviceManager::new_dummy();
    let device_manager = Arc::new(device_manager);
    let log_hub = LogHub::new();
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));
    let storage: Arc<Mutex<Option<Storage>>> = Arc::new(Mutex::new(None));

    let daemon_state = Arc::new(Mutex::new(DaemonState {
        mode: RuntimeMode::Idle,
        device_connected: true,
        device_info: Some(DeviceInfo {
            key_count: 2,
            input_module: Default::default(),
            device_id: "OPAD-TEST".to_string(),
            board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
            firmware_version: "1.0.0".to_string(),
            protocol_version: 1,
            running_partition: None,
            he_input: false,
            he_calibration: false,
        }),
        counters: CounterState {
            device_id: "OPAD-TEST".to_string(),
            counter_generation: 1,
            lifetime_key1: 50,
            lifetime_key2: 60,
            map_key1: 0,
            map_key2: 0,
        },
        counters_source: CounterSource::Device,
        pc_counters: None,
        esp_counters: Some(CounterState {
            device_id: "OPAD-TEST".to_string(),
            counter_generation: 1,
            lifetime_key1: 50,
            lifetime_key2: 60,
            map_key1: 0,
            map_key2: 0,
        }),
        config: DeviceConfig::default(),
        last_sync_time: None,
        last_sync_error: None,
        storage_error: Some("Database permission denied".to_string()),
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

    // 1. GetStatus surfaces storage_error
    let resp = handle_ipc_request(
        IpcRequest::GetStatus,
        &daemon_state,
        &storage,
        &*device_manager,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;
    match resp {
        IpcResponse::Status { storage_error, .. } => {
            assert_eq!(
                storage_error,
                Some("Database permission denied".to_string())
            );
        }
        other => panic!("Expected Status response, got {:?}", other),
    }

    // 2. Destructive/reconciliation operations rejected without SQLite
    let resp = handle_ipc_request(
        IpcRequest::ForceSync,
        &daemon_state,
        &storage,
        &*device_manager,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;
    assert!(matches!(resp, IpcResponse::OperationRejected { .. }));

    let resp = handle_ipc_request(
        IpcRequest::ResetCounters { confirm: true },
        &daemon_state,
        &storage,
        &*device_manager,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;
    assert!(matches!(resp, IpcResponse::OperationRejected { .. }));

    let resp = handle_ipc_request(
        IpcRequest::RestoreDeviceFromPc { confirm: true },
        &daemon_state,
        &storage,
        &*device_manager,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;
    assert!(matches!(resp, IpcResponse::OperationRejected { .. }));

    let resp = handle_ipc_request(
        IpcRequest::ImportPcFromDevice { confirm: true },
        &daemon_state,
        &storage,
        &*device_manager,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;
    assert!(matches!(resp, IpcResponse::OperationRejected { .. }));

    // 3. Layouts still work in-memory
    let resp = handle_ipc_request(
        IpcRequest::GetLayouts,
        &daemon_state,
        &storage,
        &*device_manager,
        &log_hub,
        &pending_ops,
        None,
    )
    .await;
    assert!(matches!(
        resp,
        IpcResponse::Layouts {
            idle: None,
            playing: None
        }
    ));

    // 4. perform_sync does not modify ESP counters when storage is None
    let res = perform_sync(&daemon_state, &storage, &*device_manager, &pending_ops).await;
    assert!(res.is_err());
    let st = daemon_state.lock();
    assert_eq!(st.counters.lifetime_key1, 50);
    assert_eq!(st.counters.lifetime_key2, 60);
    assert!(st.last_sync_error.is_some());
}
