use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};

use opad_device::DeviceEvent;
use opad_ipc::IpcResponse;
use opad_layout::{Layout, Screen};
use opad_model::{DeviceConfig, RuntimeMode};
use opad_storage::Storage;

use super::refuse_if_pad_guarded;
use crate::runtime::{DaemonState, PendingOperations};
use crate::sync::{await_event, AwaitError, DeviceLink};

/// `UpdateConfig`
pub(super) async fn update_config<D: DeviceLink>(
    new_config: DeviceConfig,
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    device: &D,
    pending_ops: &Arc<Mutex<PendingOperations>>,
    mode: RuntimeMode,
) -> IpcResponse {
    if let Some(refused) = refuse_if_pad_guarded(state) {
        return refused;
    }
    let (current_cfg, pad_connected) = {
        let st = state.lock();
        (st.config.clone(), st.device_connected)
    };
    // A key may keep a pin older firmware allowed; a new one must be listed
    if let Err(e) = new_config.validate_update(&current_cfg) {
        return IpcResponse::OperationRejected {
            reason: format!("Invalid configuration: {}", e),
        };
    }

    // The pad keeps its own settings, and its copy replaces this PC's
    // the next time it connects. Saving them here without the pad
    // looked like success and was undone on that connect.
    if !pad_connected && pad_settings_differ(&current_cfg, &new_config) {
        return IpcResponse::OperationRejected {
            reason: "The pad is not connected. Its settings are stored on the pad, \
                     so connect it to change them."
                .to_string(),
        };
    }

    if mode == RuntimeMode::Playing || mode == RuntimeMode::Cooldown {
        let keys_or_debounce_changed = current_cfg.key1_hid_usage != new_config.key1_hid_usage
            || current_cfg.key2_hid_usage != new_config.key2_hid_usage
            || current_cfg.debounce_us != new_config.debounce_us
            || current_cfg.key1_gpio != new_config.key1_gpio
            || current_cfg.key2_gpio != new_config.key2_gpio;

        if keys_or_debounce_changed {
            pending_ops.lock().pending_config = Some(new_config);
            return IpcResponse::OperationDeferred {
                reason: "Key mapping, pin and debounce changes are deferred until IDLE mode"
                    .to_string(),
            };
        }

        // Brightness / sleep / hz changes are applied to RAM immediately (§P1-3)
        if pad_connected {
            if let Some(refused) = push_config_to_pad(device, &new_config).await {
                return refused;
            }
        }
        {
            let mut st = state.lock();
            st.config = new_config.clone();
        }
        pending_ops.lock().pending_config = Some(new_config.clone());
        info!("Configuration applied to RAM (persistence queued for SYNC)");
        return IpcResponse::ConfigUpdated {
            config: new_config,
            deferred_persist: true,
        };
    }

    // The pad first: nothing is recorded as applied until it has
    // confirmed, so a full queue, a pulled cable or a refusal is
    // reported instead of being answered with "updated"
    if pad_connected {
        if let Some(refused) = push_config_to_pad(device, &new_config).await {
            return refused;
        }
    }

    if let Some(s) = storage.lock().as_ref() {
        if let Err(e) = s.save_config(&new_config) {
            return IpcResponse::Error(format!("Failed to save config: {}", e));
        }
    }

    {
        let mut st = state.lock();
        st.config = new_config.clone();
    }

    info!("Configuration updated");
    IpcResponse::ConfigUpdated {
        config: new_config,
        deferred_persist: false,
    }
}

/// `SetLayout`
pub(super) async fn set_layout<D: DeviceLink>(
    screen: Screen,
    layout: Layout,
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    device: &D,
    pending_ops: &Arc<Mutex<PendingOperations>>,
    mode: RuntimeMode,
) -> IpcResponse {
    if let Some(refused) = refuse_if_pad_guarded(state) {
        return refused;
    }
    if let Err(e) = layout.validate() {
        return IpcResponse::OperationRejected {
            reason: format!("Invalid layout: {}", e),
        };
    }
    // Older firmware ignores the flag and would show KPM next to a
    // label that says KPS
    if layout.uses_per_second()
        && state.lock().device_connected
        && !device.capabilities().tap_rate_per_second
    {
        return IpcResponse::OperationRejected {
            reason: "This pad's firmware shows tap rates in KPM only; update the \
                     pad's firmware to show them in KPS"
                .to_string(),
        };
    }
    state.lock().custom_layouts.insert(screen, layout.clone());
    if mode == RuntimeMode::Playing || mode == RuntimeMode::Cooldown {
        let _ = device.send_layout(screen, &layout).await;
        pending_ops
            .lock()
            .pending_layouts
            .push((screen, Some(layout)));
        return IpcResponse::LayoutApplied {
            screen,
            message: "Layout applied to pad RAM; will be saved after gameplay".to_string(),
        };
    }
    if let Some(s) = storage.lock().as_ref() {
        if let Err(e) = s.save_layout(screen.to_wire(), &layout.to_json()) {
            warn!("Failed to save layout: {}", e);
        }
    }
    info!("Layout {} saved", screen.label());
    if !state.lock().device_connected {
        return IpcResponse::LayoutApplied {
            screen,
            message: "Saved; it will be applied when the pad connects".to_string(),
        };
    }
    let mut events = device.subscribe();
    if let Err(e) = device.send_layout(screen, &layout).await {
        return IpcResponse::Error(format!("Failed to send layout: {}", e));
    }
    wait_for_layout_ack(&mut events, screen).await
}

/// `ResetLayout`
pub(super) async fn reset_layout<D: DeviceLink>(
    screen: Screen,
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    device: &D,
    pending_ops: &Arc<Mutex<PendingOperations>>,
    mode: RuntimeMode,
) -> IpcResponse {
    if let Some(refused) = refuse_if_pad_guarded(state) {
        return refused;
    }
    state.lock().custom_layouts.remove(&screen);
    if mode == RuntimeMode::Playing || mode == RuntimeMode::Cooldown {
        let _ = device.reset_layout(screen).await;
        pending_ops.lock().pending_layouts.push((screen, None));
        return IpcResponse::LayoutApplied {
            screen,
            message: "Layout reset in pad RAM; will be saved after gameplay".to_string(),
        };
    }
    if let Some(s) = storage.lock().as_ref() {
        if let Err(e) = s.delete_layout(screen.to_wire()) {
            warn!("Failed to delete layout: {}", e);
        }
    }
    info!("Layout {} reset to default", screen.label());
    if !state.lock().device_connected {
        return IpcResponse::LayoutApplied {
            screen,
            message: "Reset; the pad will use its default".to_string(),
        };
    }
    let mut events = device.subscribe();
    if let Err(e) = device.reset_layout(screen).await {
        return IpcResponse::Error(format!("Failed to reset layout: {}", e));
    }
    wait_for_layout_ack(&mut events, screen).await
}

/// How long the pad has to confirm a SetConfig. It answers within one
/// protocol task turn; this covers a busy USB link.
pub(super) const CONFIG_ACK_TIMEOUT: Duration = Duration::from_secs(3);

/// Whether two configs differ in something the pad stores. The tosu endpoint
/// and the result animations are this PC's own and never reach the pad's NVS.
pub(super) fn pad_settings_differ(current: &DeviceConfig, new: &DeviceConfig) -> bool {
    let mut on_pad = new.clone();
    on_pad.tosu_endpoint = current.tosu_endpoint.clone();
    on_pad.result_animations = current.result_animations;
    on_pad != *current
}

/// Sends a config to the pad and waits for its ConfigAck. `Some` is the
/// answer for the client when the pad was not reached, did not confirm, or
/// refused; `None` means the pad has it.
pub(super) async fn push_config_to_pad<D: DeviceLink>(
    device: &D,
    config: &DeviceConfig,
) -> Option<IpcResponse> {
    let mut events = device.subscribe();
    if let Err(e) = device.send_config(config).await {
        return Some(IpcResponse::Error(format!(
            "The pad did not take the settings ({e}). Nothing was changed; try again."
        )));
    }
    let answer = await_event(&mut events, CONFIG_ACK_TIMEOUT, |e| match e {
        DeviceEvent::ConfigAck {
            success, message, ..
        } => Some((success, message)),
        _ => None,
    })
    .await;
    match answer {
        Ok((true, _)) => None,
        Ok((false, message)) => Some(IpcResponse::OperationRejected {
            reason: format!("The pad rejected the settings: {message}"),
        }),
        Err(AwaitError::Closed) => {
            Some(IpcResponse::Error("Device event stream closed".to_string()))
        }
        Err(AwaitError::TimedOut) => Some(IpcResponse::Error(
            "The pad did not confirm the settings within 3 s. Nothing was saved; \
             check its USB cable and try again."
                .to_string(),
        )),
    }
}

pub async fn wait_for_layout_ack(
    events: &mut tokio::sync::broadcast::Receiver<DeviceEvent>,
    screen: Screen,
) -> IpcResponse {
    let answer = await_event(events, Duration::from_secs(3), |e| match e {
        DeviceEvent::LayoutAck {
            screen: s,
            success,
            message,
        } if s == screen.to_wire() => Some((success, message)),
        _ => None,
    })
    .await;
    match answer {
        Ok((true, message)) => IpcResponse::LayoutApplied { screen, message },
        Ok((false, message)) => {
            // Firmware older than a data source (e.g. the KPM ones) refuses
            // the whole layout rather than one widget
            let hint = if message.contains("unknown source") {
                ". Its firmware predates that data source; update the pad's firmware to use it"
            } else {
                ""
            };
            IpcResponse::OperationRejected {
                reason: format!("The pad rejected the layout: {}{}", message, hint),
            }
        }
        Err(AwaitError::Closed) => IpcResponse::Error("Device event stream closed".to_string()),
        Err(AwaitError::TimedOut) => {
            IpcResponse::Error("The pad did not confirm the layout within 3s".to_string())
        }
    }
}
