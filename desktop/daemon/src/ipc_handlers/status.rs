use parking_lot::Mutex;
use std::sync::Arc;
use tracing::warn;

use opad_ipc::IpcResponse;
use opad_storage::Storage;

use crate::runtime::DaemonState;

/// `GetStatus`
pub(super) fn get_status(
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
) -> IpcResponse {
    // Storage first, then the state: the two locks are never held
    // together (see `handle_ipc_request`). Watches ask this every few
    // tens of ms: storage answers from the row it last read, so the
    // lock the runtime loop saves under is held for a copy, not a
    // query (D2-32)
    let device_id = {
        let st = state.lock();
        st.device_info.as_ref().map(|i| i.device_id.clone())
    };
    let stored = device_id.and_then(|id| {
        storage
            .lock()
            .as_ref()
            .and_then(|s| s.load_device_state(&id).unwrap_or(None))
    });
    let st = state.lock();
    let pc_counters = stored.or_else(|| st.pc_counters.clone());
    let takeover_prompt = st.pending_takeover.as_ref().map(|t| {
        let pc = pc_counters.clone().unwrap_or_default();
        Box::new(opad_ipc::TakeoverPrompt {
            device_id: t.device_id.clone(),
            device_key1: t.device_key1,
            device_key2: t.device_key2,
            pc_key1: pc.lifetime_key1,
            pc_key2: pc.lifetime_key2,
        })
    });
    IpcResponse::Status {
        mode: st.mode,
        device_connected: st.device_connected,
        device_info: st.device_info.clone(),
        counters: st.counters.clone(),
        counters_source: st.counters_source,
        pc_counters,
        esp_counters: st.esp_counters.clone(),
        config: st.config.clone(),
        last_sync_time: st.last_sync_time.clone(),
        last_sync_error: st.last_sync_error.clone(),
        storage_error: st.storage_error.clone(),
        tosu_connected: st.tosu_connected,
        tosu_offsets_missing: st.tosu_offsets_missing.clone(),
        latency: st.latency,
        pending_replacement: st.pending_replacement.clone(),
        pending_takeover: takeover_prompt,
        incompatible: st.incompatible.clone(),
        last_backup: st.last_backup.clone(),
        foreign_pad: st.foreign_pad,
        he_calibration: st.he_calibration,
        key3: st.key3,
    }
}

/// `GetUiValues`
pub(super) fn get_ui_values(state: &Arc<Mutex<DaemonState>>) -> IpcResponse {
    // Everything the pad is shown: tosu's values plus the tap rate the
    // daemon works out, so the designer's live preview has KPM too
    let st = state.lock();
    let tap = &st.tap.snapshot;
    let mut values = st.ui_values.clone();
    values.extend(opad_model::tap_rate::attempt_ui_values(
        tap.current.as_ref().or(tap.last.as_ref()),
    ));
    values.extend(opad_model::tap_rate::history_ui_values(
        tap.history.as_ref(),
    ));
    IpcResponse::UiValues(values)
}

/// `SetTapHistoryPeriod`
pub(super) fn set_tap_history_period(
    days: u32,
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
) -> IpcResponse {
    if let Err(e) = opad_model::tap_rate::validate_history_days(days) {
        return IpcResponse::Error(e);
    }
    // The history is a read, allowed in any mode; the setting is a
    // write, so during gameplay it waits for IDLE (P1-3) and applies
    // in memory meanwhile
    let (history, saved) = match storage.lock().as_ref() {
        Some(s) => (
            s.tap_history(days, jiff::Timestamp::now())
                .map_err(|e| warn!("Cannot read the tap rate history: {}", e))
                .ok(),
            s.set_tap_history_days(days).is_ok(),
        ),
        None => (None, false),
    };
    let mut st = state.lock();
    st.tap.snapshot.period_days = days;
    st.tap.snapshot.history = history;
    st.tap.period_unsaved = !saved;
    IpcResponse::TapStats(st.tap.snapshot.clone())
}
