use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;
use tracing::info;

use opad_device::DeviceEvent;
use opad_ipc::IpcResponse;
use opad_model::RuntimeMode;

use super::{refuse_if_pad_guarded, refuse_pad_tool};
use crate::runtime::DaemonState;
use crate::sync::{await_event, DeviceLink};

/// The pad takes about 30 ms; this covers a busy USB link and a slow protocol task
const BOARD_TEST_TIMEOUT: Duration = Duration::from_secs(3);

/// `RunBoardTest`
pub(super) async fn run_board_test<D: DeviceLink>(
    state: &Arc<Mutex<DaemonState>>,
    device: &D,
) -> IpcResponse {
    if let Some(refused) = refuse_pad_tool(state) {
        return refused;
    }
    if !device.is_connected() {
        return IpcResponse::Error("The pad is not connected".to_string());
    }
    if !device.capabilities().board_test {
        return IpcResponse::Error(
            "This pad's firmware has no board test. Update the firmware, then run it again."
                .to_string(),
        );
    }
    let mut sub = device.subscribe();
    if let Err(e) = device.run_board_test().await {
        return IpcResponse::Error(format!("Could not ask the pad for a board test: {e}"));
    }
    let result = await_event(&mut sub, BOARD_TEST_TIMEOUT, |e| match e {
        DeviceEvent::BoardTest(report) => Some(report),
        _ => None,
    })
    .await;
    match result {
        Ok(report) => IpcResponse::BoardTest(report),
        _ => IpcResponse::Error("The pad did not answer the board test".to_string()),
    }
}

/// `DetectPin`
pub(super) async fn detect_pin<D: DeviceLink>(
    key_id: u32,
    timeout_ms: u32,
    exclude_gpio: u32,
    state: &Arc<Mutex<DaemonState>>,
    device: &D,
) -> IpcResponse {
    if let Some(refused) = refuse_pad_tool(state) {
        return refused;
    }
    if !device.is_connected() {
        return IpcResponse::Error("Device is not connected".to_string());
    }
    let mut sub = device.subscribe();
    let effective_timeout = if timeout_ms == 0 { 10000 } else { timeout_ms };
    if let Err(_e) = device
        .send_detect_pin(key_id, effective_timeout, exclude_gpio)
        .await
    {
        return IpcResponse::PinDetected {
            key_id,
            gpio: 0,
            success: false,
        };
    }
    let wait_timeout = Duration::from_millis(effective_timeout as u64 + 2000);
    let result = await_event(&mut sub, wait_timeout, |e| match e {
        DeviceEvent::PinDetected {
            key_id: kid,
            gpio,
            success,
        } if kid == key_id => Some((gpio, success)),
        _ => None,
    })
    .await;

    match result {
        Ok((gpio, success)) => IpcResponse::PinDetected {
            key_id,
            gpio,
            success,
        },
        _ => IpcResponse::PinDetected {
            key_id,
            gpio: 0,
            success: false,
        },
    }
}

/// `PlayAnimation`
pub(super) async fn play_animation<D: DeviceLink>(
    animation: u32,
    grade: String,
    state: &Arc<Mutex<DaemonState>>,
    device: &D,
) -> IpcResponse {
    if let Some(refused) = refuse_if_pad_guarded(state) {
        return refused;
    }
    if !device.is_connected() {
        return IpcResponse::Error("The pad is not connected".to_string());
    }
    if device.capabilities().builtin_animations == 0 {
        return IpcResponse::Error(
            "This pad's firmware has no result animations. Update the firmware, then try again."
                .to_string(),
        );
    }
    if state.lock().mode == RuntimeMode::Playing {
        return IpcResponse::Error("Not while a map is played".to_string());
    }
    match device.play_animation(animation, &grade).await {
        Ok(()) => IpcResponse::AnimationPlayed,
        Err(e) => IpcResponse::Error(format!("Could not reach the pad: {e}")),
    }
}

/// `RestartPad`
pub(super) async fn restart_pad<D: DeviceLink>(
    state: &Arc<Mutex<DaemonState>>,
    device: &D,
) -> IpcResponse {
    if let Some(refused) = refuse_if_pad_guarded(state) {
        return refused;
    }
    if !device.is_connected() {
        return IpcResponse::Error("The pad is not connected".to_string());
    }
    if !device.capabilities().restart {
        return IpcResponse::Error(
            "This pad's firmware cannot restart on request. Replug its USB cable instead."
                .to_string(),
        );
    }
    if state.lock().mode == RuntimeMode::Playing {
        return IpcResponse::Error("Not while a map is played".to_string());
    }
    match device.restart_pad().await {
        Ok(()) => IpcResponse::PadRestarting,
        Err(e) => IpcResponse::Error(format!("Could not reach the pad: {e}")),
    }
}

/// `StartHeCalibration`
pub(super) async fn start_he_calibration<D: DeviceLink>(
    state: &Arc<Mutex<DaemonState>>,
    device: &D,
) -> IpcResponse {
    if let Some(refused) = refuse_if_pad_guarded(state) {
        return refused;
    }
    if !device.is_connected() {
        return IpcResponse::Error("The pad is not connected".to_string());
    }
    if !device.capabilities().he_calibration {
        return IpcResponse::Error(
            "This pad does not support Hall Effect calibration.".to_string(),
        );
    }
    if state.lock().mode != RuntimeMode::Idle {
        return IpcResponse::Error("Calibration is only allowed in IDLE".to_string());
    }
    // Clear before enqueueing: a fast progress event must not be
    // erased by the IPC completion that follows it.
    state.lock().latest_he_progress = None;
    match device.start_he_calibration().await {
        Ok(()) => IpcResponse::HeCalibrationStarted,
        Err(e) => IpcResponse::Error(format!("Could not start calibration: {e}")),
    }
}

/// `CancelHeCalibration`
pub(super) async fn cancel_he_calibration<D: DeviceLink>(
    state: &Arc<Mutex<DaemonState>>,
    device: &D,
) -> IpcResponse {
    if let Some(refused) = refuse_if_pad_guarded(state) {
        return refused;
    }
    if !device.is_connected() {
        return IpcResponse::Error("The pad is not connected".to_string());
    }
    if !device.capabilities().he_calibration {
        return IpcResponse::Error(
            "This pad does not support Hall Effect calibration.".to_string(),
        );
    }
    match device.cancel_he_calibration().await {
        Ok(()) => IpcResponse::HeCalibrationCancelled,
        Err(e) => IpcResponse::Error(format!("Could not cancel calibration: {e}")),
    }
}

/// `GetHeLive`
pub(super) fn get_he_live<D: DeviceLink>(
    state: &Arc<Mutex<DaemonState>>,
    device: &D,
) -> IpcResponse {
    // A pad this install leaves alone (§W3-3) is sent nothing
    if refuse_if_pad_guarded(state).is_some() || !device.capabilities().he_live {
        return IpcResponse::HeLive {
            supported: false,
            sample: None,
        };
    }
    IpcResponse::HeLive {
        supported: true,
        sample: device.he_live_poll(),
    }
}

/// `TriggerEasterEgg`
pub(super) async fn trigger_easter_egg<D: DeviceLink>(
    state: &Arc<Mutex<DaemonState>>,
    device: &D,
) -> IpcResponse {
    if let Some(refused) = refuse_pad_tool(state) {
        return refused;
    }
    // Firmware predating the egg's animation id (F6-06) plays it on
    // DataUpdate source 67, and then drops the unknown animation
    // that follows, because the egg is already up. Newer firmware
    // ignores the number (source 67 is a text source) and plays the
    // egg from the animation id, in IDLE only.
    let _ = device
        .send_data_update(&[(67, opad_model::ui_source::SourceValue::Number(67.0))])
        .await;
    let _ = device
        .play_animation(opad_model::result_anim::EASTER_EGG, "")
        .await;
    IpcResponse::EasterEggTriggered
}

/// `ResetLatencyStats`
pub(super) async fn reset_latency_stats<D: DeviceLink>(
    state: &Arc<Mutex<DaemonState>>,
    device: &D,
) -> IpcResponse {
    if let Err(e) = device.reset_latency_stats().await {
        return IpcResponse::Error(format!("Failed to reset latency stats: {}", e));
    }
    state.lock().latency = None;
    info!("Latency statistics reset");
    IpcResponse::LatencyStatsReset
}
