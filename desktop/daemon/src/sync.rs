use chrono::Utc;
use parking_lot::Mutex;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use tracing::{error, info, warn};

use opad_device::{DeviceError, DeviceEvent, DeviceManager};
use opad_layout::{Layout, Screen};
use opad_model::ui_source::SourceValue;
use opad_model::{CounterState, DeviceConfig};
use opad_storage::{reconcile_counters, Storage};

use crate::runtime::{DaemonState, PendingOperations};

#[allow(async_fn_in_trait)]
pub trait DeviceLink: Send + Sync {
    async fn send_time_sync(&self) -> Result<(), DeviceError>;
    async fn send_config(&self, config: &DeviceConfig) -> Result<(), DeviceError>;
    async fn send_layout(&self, screen: Screen, layout: &Layout) -> Result<(), DeviceError>;
    async fn reset_layout(&self, screen: Screen) -> Result<(), DeviceError>;
    async fn send_host_status(
        &self,
        tosu_connected: bool,
        is_playing: bool,
        play_id: u32,
        osu_active: bool,
    ) -> Result<(), DeviceError>;
    async fn send_data_update(&self, values: &[(u8, SourceValue)]) -> Result<(), DeviceError>;
    async fn send_counter_sync(
        &self,
        counters: &CounterState,
        force_restore: bool,
    ) -> Result<u32, DeviceError>;
    /// `send_counter_sync` that also sets key 3's lifetime count when `Some`
    /// (`CounterState.lifetime_key3`; firmware without key 3 ignores it)
    async fn send_counter_sync_key3(
        &self,
        counters: &CounterState,
        force_restore: bool,
        lifetime_key3: Option<u64>,
    ) -> Result<u32, DeviceError> {
        let _ = lifetime_key3;
        self.send_counter_sync(counters, force_restore).await
    }
    /// Records this install as the pad's owner (§W3-2)
    async fn claim_ownership(&self, owner_id: &[u8]) -> Result<(), DeviceError>;
    async fn request_status(&self) -> Result<(), DeviceError>;
    async fn request_logs(&self) -> Result<(), DeviceError>;
    async fn reset_latency_stats(&self) -> Result<(), DeviceError>;
    async fn send_detect_pin(
        &self,
        key_id: u32,
        timeout_ms: u32,
        exclude_gpio: u32,
    ) -> Result<(), DeviceError>;
    /// Ask the pad for a board test; it answers with `DeviceEvent::BoardTest`
    async fn run_board_test(&self) -> Result<(), DeviceError>;
    /// Whether the connected pad answers `run_board_test`
    fn supports_board_test(&self) -> bool;
    /// Play a result animation over the pad's screen (0 stops it)
    async fn play_animation(&self, _animation: u32, _grade: &str) -> Result<(), DeviceError> {
        Ok(())
    }
    /// Highest built-in result animation the connected pad plays; 0 = none
    fn builtin_animations(&self) -> u32 {
        0
    }
    async fn restart_pad(&self) -> Result<(), DeviceError> {
        Ok(())
    }
    /// The connected pad restarts when asked
    fn supports_restart(&self) -> bool {
        false
    }
    /// The connected pad shows `FLAG_PER_SECOND` tap rates in keys per second
    fn supports_tap_rate_per_second(&self) -> bool {
        false
    }
    async fn start_he_calibration(&self) -> Result<(), DeviceError> {
        Ok(())
    }
    async fn cancel_he_calibration(&self) -> Result<(), DeviceError> {
        Ok(())
    }
    fn supports_he_calibration(&self) -> bool {
        false
    }
    /// The connected pad streams the live key view
    fn supports_he_live(&self) -> bool {
        false
    }
    /// Keep the live key view going and return the newest current sample
    fn he_live_poll(&self) -> Option<opad_model::HeLiveSample> {
        None
    }
    /// Largest firmware piece the connected pad takes over this connection;
    /// 0 when it is flashed through the ROM bootloader instead
    fn ota_chunk_max(&self) -> u32 {
        0
    }
    /// Send a firmware image over this connection and have the pad restart
    /// into it (opad_device::ota). On an error the pad keeps its image.
    async fn update_over_usb(
        &self,
        _image: &[u8],
        _progress: opad_device::ota::Progress<'_>,
    ) -> Result<(), opad_device::ota::OtaError> {
        Err(opad_device::ota::OtaError::Unsupported)
    }
    fn subscribe(&self) -> broadcast::Receiver<DeviceEvent>;
    async fn pause_and_release(&self, timeout: Duration) -> bool;
    fn resume(&self);
    fn is_connected(&self) -> bool;
    /// Serial port of the pad last handshaken with, when known
    fn port(&self) -> Option<String> {
        None
    }
}

impl DeviceLink for DeviceManager {
    async fn send_time_sync(&self) -> Result<(), DeviceError> {
        self.send_time_sync().await
    }

    async fn claim_ownership(&self, owner_id: &[u8]) -> Result<(), DeviceError> {
        self.claim_ownership(owner_id).await
    }

    async fn send_config(&self, config: &DeviceConfig) -> Result<(), DeviceError> {
        self.send_config(config).await
    }

    async fn send_layout(&self, screen: Screen, layout: &Layout) -> Result<(), DeviceError> {
        self.send_layout(screen, layout).await
    }

    async fn reset_layout(&self, screen: Screen) -> Result<(), DeviceError> {
        self.reset_layout(screen).await
    }

    async fn send_host_status(
        &self,
        tosu_connected: bool,
        is_playing: bool,
        play_id: u32,
        osu_active: bool,
    ) -> Result<(), DeviceError> {
        self.send_host_status(tosu_connected, is_playing, play_id, osu_active)
            .await
    }

    async fn send_data_update(&self, values: &[(u8, SourceValue)]) -> Result<(), DeviceError> {
        self.send_data_update(values).await
    }

    async fn send_counter_sync(
        &self,
        counters: &CounterState,
        force_restore: bool,
    ) -> Result<u32, DeviceError> {
        self.send_counter_sync(counters, force_restore).await
    }

    async fn send_counter_sync_key3(
        &self,
        counters: &CounterState,
        force_restore: bool,
        lifetime_key3: Option<u64>,
    ) -> Result<u32, DeviceError> {
        self.send_counter_sync_with_key3(counters, force_restore, lifetime_key3)
            .await
    }

    async fn request_status(&self) -> Result<(), DeviceError> {
        self.request_status().await
    }

    async fn request_logs(&self) -> Result<(), DeviceError> {
        self.request_logs().await
    }

    async fn reset_latency_stats(&self) -> Result<(), DeviceError> {
        self.reset_latency_stats().await
    }

    async fn send_detect_pin(
        &self,
        key_id: u32,
        timeout_ms: u32,
        exclude_gpio: u32,
    ) -> Result<(), DeviceError> {
        self.send_detect_pin(key_id, timeout_ms, exclude_gpio).await
    }

    async fn run_board_test(&self) -> Result<(), DeviceError> {
        self.run_board_test().await
    }

    fn supports_board_test(&self) -> bool {
        DeviceManager::supports_board_test(self)
    }

    async fn play_animation(&self, animation: u32, grade: &str) -> Result<(), DeviceError> {
        self.play_animation(animation, grade).await
    }

    fn builtin_animations(&self) -> u32 {
        DeviceManager::builtin_animations(self)
    }

    async fn restart_pad(&self) -> Result<(), DeviceError> {
        self.restart_pad().await
    }

    fn supports_restart(&self) -> bool {
        DeviceManager::supports_restart(self)
    }

    fn supports_tap_rate_per_second(&self) -> bool {
        DeviceManager::supports_tap_rate_per_second(self)
    }

    async fn start_he_calibration(&self) -> Result<(), DeviceError> {
        self.start_he_calibration().await
    }

    async fn cancel_he_calibration(&self) -> Result<(), DeviceError> {
        self.cancel_he_calibration().await
    }

    fn supports_he_live(&self) -> bool {
        DeviceManager::supports_he_live(self)
    }

    fn he_live_poll(&self) -> Option<opad_model::HeLiveSample> {
        DeviceManager::he_live_poll(self)
    }

    fn supports_he_calibration(&self) -> bool {
        DeviceManager::supports_he_calibration(self)
    }

    fn ota_chunk_max(&self) -> u32 {
        self.ota_chunk_max()
    }

    async fn update_over_usb(
        &self,
        image: &[u8],
        progress: opad_device::ota::Progress<'_>,
    ) -> Result<(), opad_device::ota::OtaError> {
        opad_device::ota::update_over_usb(self, image, progress).await
    }

    fn subscribe(&self) -> broadcast::Receiver<DeviceEvent> {
        self.subscribe()
    }

    async fn pause_and_release(&self, timeout: Duration) -> bool {
        self.pause_and_release(timeout).await
    }

    fn port(&self) -> Option<String> {
        DeviceManager::port(self)
    }

    fn resume(&self) {
        self.resume()
    }

    fn is_connected(&self) -> bool {
        self.is_connected()
    }
}

/// What a sync sets key 3's lifetime count to: 0 for a counter reset (the
/// pad's own reset path is not used, so a sync to zeros must carry it), this
/// PC's count for a pad whose NVS was erased and now counts less, and
/// otherwise nothing: the pad's count stands and this PC records it.
pub fn key3_sync_target(
    reset: bool,
    nvs_restore: bool,
    stored: Option<u64>,
    pad: Option<u64>,
) -> Option<u64> {
    if reset {
        return Some(0);
    }
    match stored {
        Some(pc) if nvs_restore && pc > pad.unwrap_or(0) => Some(pc),
        _ => None,
    }
}

/// Held by everything that rewrites the counters: a sync, and every request
/// that resets, restores or imports them.
///
/// A sync reads the counters, talks to the pad for up to several seconds and
/// writes the result back. A reset that ran in between was undone by that
/// write, in memory and in SQLite, so those requests wait for the running
/// sync and a sync waits for them.
pub fn counters_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

pub async fn perform_sync<D: DeviceLink>(
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    device: &D,
    pending_ops: &Arc<Mutex<PendingOperations>>,
) -> Result<CounterState, String> {
    // The runtime (post-cooldown, connect, periodic) and ForceSync can overlap; run one at a time
    let _sync_guard = counters_lock().lock().await;

    // Mode and the storage write guard belong to the RuntimeController: a map can start
    // while this runs, and storage writes must then stay blocked
    info!("Performing atomic state synchronization (§11.3, §13)...");

    let is_storage_available = storage.lock().is_some();
    if !is_storage_available {
        let err_msg = "Sync skipped: persistent storage unavailable".to_string();
        warn!("perform_sync skipped: SQLite storage unavailable (P2-12). ESP counters will not be modified.");
        let mut st = state.lock();
        st.last_sync_error = Some(err_msg.clone());
        return Err(err_msg);
    }

    let (info_opt, in_memory_counters, is_connected, guard) = {
        let st = state.lock();
        (
            st.device_info.clone(),
            st.counters.clone(),
            st.device_connected,
            st.pad_guard(),
        )
    };

    // Every caller checks this before triggering a sync; it is repeated here
    // because the takeover prompt can appear between the trigger and the run.
    if let Some(reason) = guard {
        warn!("perform_sync skipped: {}", reason);
        return Err(reason.to_string());
    }

    let Some(info) = info_opt else {
        return Ok(in_memory_counters);
    };

    if !is_connected {
        return Ok(in_memory_counters);
    }

    // Step 1: Wait up to 3s for device to reach IDLE (§P1-1)
    let mut idle_reached = false;
    let mut events = device.subscribe();
    let poll_deadline = Instant::now() + Duration::from_secs(3);

    while Instant::now() < poll_deadline {
        let _ = device.request_status().await;
        let wait_res = tokio::time::timeout(Duration::from_millis(100), async {
            loop {
                match events.recv().await {
                    Ok(DeviceEvent::StatusUpdate(s)) => {
                        return s.state == opad_device::proto::DeviceState::Idle as i32;
                    }
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => return false,
                }
            }
        })
        .await;

        if let Ok(is_idle) = wait_res {
            if is_idle {
                idle_reached = true;
                break;
            }
        }
    }

    if !idle_reached {
        let err_msg = "Device not in IDLE state within 3s timeout".to_string();
        warn!("Timed out waiting for device to report IDLE state before counter sync");
        let mut st = state.lock();
        st.last_sync_error = Some(err_msg.clone());
        return Err(err_msg);
    }

    let stored_counters = {
        let s_guard = storage.lock();
        s_guard
            .as_ref()
            .and_then(|s| s.load_device_state(&info.device_id).unwrap_or(None))
            .unwrap_or_else(|| CounterState {
                device_id: info.device_id.clone(),
                counter_generation: in_memory_counters.counter_generation,
                lifetime_key1: 0,
                lifetime_key2: 0,
                map_key1: 0,
                map_key2: 0,
            })
    };

    // Reconcile (§13)
    let mut reconciled = reconcile_counters(&stored_counters, &in_memory_counters);

    // A reset made while the pad was away is the user's intent and wins over
    // whatever the pad reported on connect, however it reconciles.
    let pending_reset = pending_ops
        .lock()
        .pending_device_push
        .clone()
        .filter(|r| r.applies_to(&info.device_id));
    if pending_reset.is_some() {
        reconciled = counter_reset(&info.device_id, &reconciled, &in_memory_counters);
        info!(
            "Applying the counter reset made while the pad was disconnected (gen={})",
            reconciled.counter_generation
        );
    }
    let force_restore = pending_reset.is_some();

    // Key 3's count (Hall Effect V3) is not in CounterState: the pad keeps it
    // and this PC records it, so a reset and an erased NVS treat it like keys
    // 1 and 2
    let (pad_key3, nvs_restore) = {
        let st = state.lock();
        (st.key3.map(|k| k.lifetime), st.nvs_restore_pending)
    };
    let stored_key3 = storage
        .lock()
        .as_ref()
        .and_then(|s| s.load_key3_lifetime(&info.device_id).ok().flatten());
    let key3_target = key3_sync_target(force_restore, nvs_restore, stored_key3, pad_key3);

    // Save reconciled state to SQLite (blocked by the write guard if a map started)
    {
        if let Some(s) = storage.lock().as_ref() {
            if let Err(e) = s.save_device_state(&info, &reconciled) {
                error!("Failed to save reconciled device state to SQLite: {}", e);
            }
        }
    }

    // Step 2 & 3: Send CounterSync and await matching CounterSyncResult (retry up to 3 times) (§P1-1)
    let mut sync_success = false;
    let mut last_error_msg = String::new();

    for attempt in 0..3 {
        let mut resp_events = device.subscribe();
        match device
            .send_counter_sync_key3(&reconciled, force_restore, key3_target)
            .await
        {
            Ok(seq) => {
                let wait_resp = tokio::time::timeout(Duration::from_secs(2), async {
                    loop {
                        match resp_events.recv().await {
                            Ok(DeviceEvent::CounterSyncResult {
                                seq: r_seq,
                                success,
                                message,
                                state,
                            }) if r_seq == seq => {
                                return Ok((success, message, state));
                            }
                            Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                                continue
                            }
                            Err(_) => return Err("Event channel closed".to_string()),
                        }
                    }
                })
                .await;

                match wait_resp {
                    Ok(Ok((true, _, _))) => {
                        sync_success = true;
                        break;
                    }
                    Ok(Ok((false, msg, device_now))) => {
                        last_error_msg = msg;
                        warn!(
                            "Device rejected CounterSync (attempt {}): {}",
                            attempt + 1,
                            last_error_msg
                        );
                        // The pad counted presses (or was reset) after the
                        // snapshot we reconciled from, so resending the same
                        // numbers would be rejected the same way. Its reply
                        // carries its counters now: reconcile against those.
                        if let Some(device_now) = device_now {
                            let refreshed = reconcile_counters(&reconciled, &device_now);
                            if refreshed != reconciled {
                                info!(
                                    "Re-reconciled against the pad's current counters: K1={}, K2={}, gen={}",
                                    refreshed.lifetime_key1,
                                    refreshed.lifetime_key2,
                                    refreshed.counter_generation
                                );
                                if let Some(s) = storage.lock().as_ref() {
                                    if let Err(e) = s.save_device_state(&info, &refreshed) {
                                        error!("Failed to save re-reconciled device state: {}", e);
                                    }
                                }
                                reconciled = refreshed;
                            }
                        }
                    }
                    Ok(Err(e)) => {
                        last_error_msg = e;
                        warn!(
                            "Error waiting for CounterSync response (attempt {}): {}",
                            attempt + 1,
                            last_error_msg
                        );
                    }
                    Err(_) => {
                        last_error_msg = "Timeout waiting for CounterSyncResponse (2s)".to_string();
                        warn!(
                            "Timeout waiting for CounterSync response (attempt {})",
                            attempt + 1
                        );
                    }
                }
            }
            Err(e) => {
                last_error_msg = format!("Failed to send CounterSync: {}", e);
                warn!("{}", last_error_msg);
            }
        }
        tokio::time::sleep(Duration::from_millis(200 * (1 << attempt))).await;
    }

    if !sync_success {
        error!(
            "State synchronization failed after 3 attempts: {}",
            last_error_msg
        );
        // SQLite keeps the reconciled row (§P1-1), but the in-memory counters
        // stay what the pad last reported: it rejected the reconciled values,
        // so showing them as the pad's (counters_source = Device) would be
        // wrong until its next report.
        state.lock().last_sync_error = Some(format!("Counter sync failed: {}", last_error_msg));
        return Err(last_error_msg);
    }

    // Step 4: Success path
    let _ = device.send_time_sync().await;
    let now_str = Utc::now().to_rfc3339();

    {
        if let Some(s) = storage.lock().as_ref() {
            let _ = s.save_device_state(&info, &reconciled);
            let _ = s.touch_device_last_seen(&info.device_id);
            if let Some(k3) = key3_target.or(pad_key3) {
                let _ = s.save_key3_lifetime(&info.device_id, k3);
            }
        }
    }

    // Drain pending operations (§P1-3)
    let (saved_cfg, pending_cfg, pending_layouts, pending_seen) = {
        let mut p = pending_ops.lock();
        // Only the reset this sync delivered: one queued meanwhile stays
        if pending_reset.is_some() && p.pending_device_push == pending_reset {
            p.pending_device_push = None;
        }
        (
            p.pending_saved_config.take(),
            p.pending_config.take(),
            std::mem::take(&mut p.pending_layouts),
            p.pending_last_seen.take(),
        )
    };

    // The pad's own config, adopted while a map blocked writes (D2-11). A
    // change the user queued meanwhile (pending_cfg) is newer and goes after.
    if let Some(cfg) = saved_cfg {
        if let Some(s) = storage.lock().as_ref() {
            if let Err(e) = s.save_config(&cfg) {
                warn!("Failed to persist device configuration from pad: {}", e);
            }
        }
    }

    if let Some(cfg) = pending_cfg {
        {
            if let Some(s) = storage.lock().as_ref() {
                let _ = s.save_config(&cfg);
            }
        }
        let _ = device.send_config(&cfg).await;
        // Otherwise the next connect would push the old config back to the pad
        state.lock().config = cfg;
    }

    for (screen, layout_opt) in pending_layouts {
        if let Some(layout) = layout_opt {
            {
                if let Some(s) = storage.lock().as_ref() {
                    let _ = s.save_layout(screen.to_wire(), &layout.to_json());
                }
            }
            let _ = device.send_layout(screen, &layout).await;
        } else {
            {
                if let Some(s) = storage.lock().as_ref() {
                    let _ = s.delete_layout(screen.to_wire());
                }
            }
            let _ = device.reset_layout(screen).await;
        }
    }

    if let Some(seen_id) = pending_seen {
        if let Some(s) = storage.lock().as_ref() {
            let _ = s.touch_device_last_seen(&seen_id);
        }
    }

    {
        let mut st = state.lock();
        // Counters the pad reported while this sync ran are newer than the
        // snapshot it reconciled: merge, never step back (D2-07)
        st.counters = reconcile_counters(&reconciled, &st.counters);
        st.pc_counters = Some(reconciled.clone());
        st.esp_counters = Some(reconciled.clone());
        st.last_sync_time = Some(now_str);
        st.last_sync_error = None;
    }

    info!("Synchronization completed successfully");
    Ok(reconciled)
}

/// Zeroed counters in a generation above both what reconciliation chose and
/// what the pad reported, so the pad cannot out-rank the reset. A stored reset
/// row that already out-ranks the pad keeps its generation.
fn counter_reset(
    device_id: &str,
    reconciled: &CounterState,
    device: &CounterState,
) -> CounterState {
    CounterState {
        device_id: device_id.to_string(),
        counter_generation: reconciled
            .counter_generation
            .max(device.counter_generation.saturating_add(1)),
        lifetime_key1: 0,
        lifetime_key2: 0,
        map_key1: 0,
        map_key2: 0,
    }
}

/// Coalesces sync triggers (D2-06): one sync runs at a time, and triggers that
/// arrive while it runs make it run once more, not once each. A burst of
/// replugs used to queue a 3–10 s sync per replug behind the counters lock.
#[derive(Default)]
pub struct SyncGate {
    state: parking_lot::Mutex<(bool, bool)>, // (running, run again)
}

impl SyncGate {
    /// True when the caller must start a sync; false when one is running and
    /// will run again instead
    pub fn request(&self) -> bool {
        let mut st = self.state.lock();
        if st.0 {
            st.1 = true;
            false
        } else {
            st.0 = true;
            true
        }
    }

    /// Called when a sync ends; true when it must run once more
    pub fn finished(&self) -> bool {
        let mut st = self.state.lock();
        if st.1 {
            st.1 = false;
            true
        } else {
            st.0 = false;
            false
        }
    }
}
