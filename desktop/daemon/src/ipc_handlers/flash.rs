use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;
use tracing::info;

use opad_device::app_flash::{self, PadWatcher};
use opad_device::DeviceEvent;
use opad_ipc::IpcResponse;
use opad_model::RuntimeMode;

use crate::runtime::{DaemonState, FlashHolder};
use crate::sync::{await_event, AwaitError, DeviceLink};

/// `PrepareFlash`: the pad is paused and its serial port released
pub(super) async fn prepare_flash<D: DeviceLink>(
    state: &Arc<Mutex<DaemonState>>,
    device: &D,
    mode: RuntimeMode,
) -> IpcResponse {
    if mode == RuntimeMode::Playing || mode == RuntimeMode::Cooldown {
        return IpcResponse::OperationRejected {
            reason: "Cannot flash firmware during gameplay or cooldown".to_string(),
        };
    }
    // One flash at a time: claimed here, in one step with the check
    {
        let mut st = state.lock();
        if let Some(holder) = st.flash {
            return IpcResponse::OperationRejected {
                reason: holder.busy_reason().to_string(),
            };
        }
        st.flash = Some(FlashHolder::Client);
    }
    info!("Releasing serial port for firmware flash...");
    if !device.pause_and_release(Duration::from_secs(2)).await {
        device.resume();
        state.lock().flash = None;
        return IpcResponse::OperationRejected {
            reason: "Timed out waiting for the serial port to be released".to_string(),
        };
    }
    {
        let mut st = state.lock();
        st.device_connected = false;
    }
    let port = device.port().or_else(opad_device::find_target_port);
    IpcResponse::ReadyForFlash { port }
}

/// `FinishFlash`: the port is taken back and the pad awaited
pub(super) async fn finish_flash<D: DeviceLink>(
    state: &Arc<Mutex<DaemonState>>,
    device: &D,
) -> IpcResponse {
    if let Some(refused) = release_client_flash(state) {
        return refused;
    }
    info!("Flash finished, resuming device discovery and waiting for reconnect...");
    let mut events = device.subscribe();
    device.resume();

    let wait_res = await_event(&mut events, Duration::from_secs(15), |e| match e {
        DeviceEvent::Connected(info, _) => Some(info),
        _ => None,
    })
    .await;

    match wait_res {
        Ok(info) => {
            let compatible = info.protocol_version == opad_protocol::DEVICE_PROTOCOL_VERSION;
            IpcResponse::FlashFinished {
                firmware_version: info.firmware_version,
                protocol_version: info.protocol_version,
                compatible,
            }
        }
        Err(AwaitError::Closed) => {
            IpcResponse::Error("Flash verification failed: Event stream closed".to_string())
        }
        Err(AwaitError::TimedOut) => {
            IpcResponse::Error("Device did not reconnect within 15 seconds after flash".to_string())
        }
    }
}

/// `ResumeDevice`: the port is taken back, with no wait for the pad
pub(super) fn resume_device<D: DeviceLink>(
    state: &Arc<Mutex<DaemonState>>,
    device: &D,
) -> IpcResponse {
    if let Some(refused) = release_client_flash(state) {
        return refused;
    }
    info!("Resuming device discovery (no post-flash verification requested)");
    device.resume();
    IpcResponse::DeviceResumed
}

/// `opadctl flash` to a pad that takes the image over its own connection
pub(super) async fn flash_over_usb<D: DeviceLink>(
    image: &str,
    state: &Arc<Mutex<DaemonState>>,
    device: &D,
) -> IpcResponse {
    if !device.is_connected() || device.capabilities().ota_chunk_max == 0 {
        return IpcResponse::UsbFlashUnavailable {
            reason: "the pad is flashed through the ROM bootloader".to_string(),
        };
    }
    let bytes = match std::fs::read(image) {
        Ok(b) => b,
        Err(e) => return IpcResponse::Error(format!("Cannot read {image}: {e}")),
    };
    if let Err(e) = opad_device::flash::check_esp32s3_image(&bytes) {
        return IpcResponse::Error(format!("{image}: {e}"));
    }
    let before = {
        let mut st = state.lock();
        if st.mode == RuntimeMode::Playing || st.mode == RuntimeMode::Cooldown {
            return IpcResponse::OperationRejected {
                reason: "Cannot flash firmware during gameplay or cooldown".to_string(),
            };
        }
        if let Some(holder) = st.flash {
            return IpcResponse::OperationRejected {
                reason: holder.busy_reason().to_string(),
            };
        }
        st.flash = Some(FlashHolder::Client);
        st.device_info
            .as_ref()
            .and_then(|i| i.running_partition.clone())
    };

    info!(
        "Sending {} ({} KB) to the pad over USB",
        image,
        bytes.len() / 1024
    );
    let mut events = device.subscribe();
    let sent = device
        .update_over_usb(&bytes, &|done, total| {
            if done % (128 * 1024) < 4096 || done == total {
                info!("Firmware over USB: {} of {} KB", done / 1024, total / 1024);
            }
        })
        .await;
    if let Err(e) = sent {
        state.lock().flash = None;
        return IpcResponse::Error(format!("{e}. The pad keeps its current firmware."));
    }

    // It restarts into the new slot: back within the trial boot's window, or
    // rolled back to the old one
    let back = events.wait_back(app_flash::ROLLBACK_WINDOW).await;
    state.lock().flash = None;
    match app_flash::judge(app_flash::other_slot(before.as_deref()), back) {
        app_flash::Outcome::Updated(back) => IpcResponse::FlashOverUsbFinished {
            compatible: back.protocol_version == opad_protocol::DEVICE_PROTOCOL_VERSION,
            firmware_version: back.firmware_version,
            running_partition: back.running_partition,
            protocol_version: back.protocol_version,
        },
        other => IpcResponse::Error(other.problem().unwrap_or_default()),
    }
}

/// Ends a client's flash pause before the port is handed back. The daemon's
/// own firmware update is not a client's to end: resuming the device loop in
/// the middle of it would reopen the port the flasher is writing through.
fn release_client_flash(state: &Arc<Mutex<DaemonState>>) -> Option<IpcResponse> {
    let mut st = state.lock();
    match st.flash {
        Some(holder @ FlashHolder::FirmwareUpdate) => Some(IpcResponse::OperationRejected {
            reason: format!(
                "{}; the daemon resumes the pad itself when it has finished",
                holder.busy_reason()
            ),
        }),
        Some(FlashHolder::Client) | None => {
            st.flash = None;
            None
        }
    }
}
