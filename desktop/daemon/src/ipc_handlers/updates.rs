use parking_lot::Mutex;
use std::sync::Arc;

use opad_ipc::{IpcResponse, UpdateComponent};
use opad_model::RuntimeMode;
use opad_storage::Storage;

use crate::runtime::{DaemonState, PendingOperations};
use crate::sync::DeviceLink;
use crate::updater::{self, UpdateService};

/// `GetUpdateStatus`
pub(super) fn get_update_status(updates: Option<&UpdateService>) -> IpcResponse {
    let Some(updates) = updates else {
        return IpcResponse::Error("The update worker is not running".to_string());
    };
    let status = updates.status();
    IpcResponse::UpdateStatus {
        app: status.app,
        tosu: status.tosu,
        last_check: status.last_check.map(|t| {
            jiff::Timestamp::try_from(t)
                .map(|t| format!("{t:.0}"))
                .unwrap_or_default()
        }),
        last_error: status.last_error,
        restart_required: status.restart_required,
        pending_version: status.pending_version,
        channel: status.channel,
        checking: status.checking,
        last_result: status.last_result,
        check_seq: status.check_seq,
    }
}

/// `CheckForUpdates`
pub(super) fn check_for_updates(mode: RuntimeMode, updates: Option<&UpdateService>) -> IpcResponse {
    if mode != RuntimeMode::Idle {
        return IpcResponse::OperationDeferred {
            reason: "Updates are checked once the map has ended".to_string(),
        };
    }
    let Some(updates) = updates else {
        return IpcResponse::Error("The update worker is not running".to_string());
    };
    match updates.request_check() {
        Ok(true) => IpcResponse::UpdateCheckStarted,
        Ok(false) => IpcResponse::OperationDeferred {
            reason: "Updates were checked under a minute ago; see `opadctl update status`"
                .to_string(),
        },
        Err(e) => IpcResponse::Error(e),
    }
}

/// `SetUpdateChannel`
pub(super) fn set_update_channel(
    channel: String,
    storage: &Arc<Mutex<Option<Storage>>>,
    updates: Option<&UpdateService>,
) -> IpcResponse {
    if channel != opad_update::STABLE && channel != opad_update::BETA {
        return IpcResponse::OperationRejected {
            reason: format!("Unknown update channel {channel:?}; it is stable or beta"),
        };
    }
    let Some(updates) = updates else {
        return IpcResponse::Error("The update worker is not running".to_string());
    };
    let saved = {
        let guard = storage.lock();
        match guard.as_ref() {
            Some(s) => s.set_app_state(updater::CHANNEL_KEY, &channel),
            None => return IpcResponse::Error("Storage is unavailable".to_string()),
        }
    };
    match saved {
        Ok(()) => match updates.channel_changed() {
            Ok(()) => IpcResponse::UpdateCheckStarted,
            Err(e) => IpcResponse::Error(e),
        },
        // Mid-map this is a blocked storage write, not a failure
        Err(e) => IpcResponse::OperationDeferred {
            reason: format!("Cannot save the update channel right now: {}", e),
        },
    }
}

/// `SetUpdateEnabled`
pub(super) fn set_update_enabled(
    component: UpdateComponent,
    enabled: bool,
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
) -> IpcResponse {
    let key = match component {
        UpdateComponent::App => updater::APP_ENABLED_KEY,
        UpdateComponent::Tosu => updater::TOSU_ENABLED_KEY,
        // Automatic firmware updates, while the pad is unused (§U-3)
        UpdateComponent::Firmware => updater::FIRMWARE_AUTO_KEY,
    };
    // The storage lock is released before the state is read
    let saved = storage
        .lock()
        .as_ref()
        .map(|s| s.set_app_state(key, if enabled { "1" } else { "0" }));
    match saved {
        Some(Ok(())) => IpcResponse::ConfigUpdated {
            config: state.lock().config.clone(),
            deferred_persist: false,
        },
        // Mid-map this is a blocked storage write, not a failure
        Some(Err(e)) => IpcResponse::OperationDeferred {
            reason: format!("Cannot save the update setting right now: {}", e),
        },
        None => IpcResponse::Error("Storage is unavailable".to_string()),
    }
}

/// `InstallUpdate`
pub(super) fn install_update(
    component: UpdateComponent,
    mode: RuntimeMode,
    updates: Option<&UpdateService>,
) -> IpcResponse {
    // The play-state gate comes first, before any question about
    // plumbing: §U-0.1 holds whether or not an updater is running.
    if mode != RuntimeMode::Idle {
        return IpcResponse::OperationDeferred {
            reason: format!("Cannot install an update while the daemon is {:?}", mode),
        };
    }
    let Some(updates) = updates else {
        return IpcResponse::Error("The update worker is not running".to_string());
    };
    match updates.request_install(component) {
        Ok(()) => IpcResponse::UpdateStarted { component },
        Err(e) => IpcResponse::Error(e),
    }
}

/// `GetFirmwareUpdate`
pub(super) fn get_firmware_update(
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    updates: Option<&UpdateService>,
) -> IpcResponse {
    let storage_available = storage.lock().is_some();
    let debug_first_newer = storage.lock().as_ref().and_then(|s| {
        s.get_app_state(crate::firmware_update::DEBUG_FIRST_NEWER_KEY)
            .ok()
            .flatten()
    });
    IpcResponse::FirmwareUpdateOffer(crate::firmware_update::offer_on_debug(
        updates.and_then(|u| u.manifest()).as_ref(),
        state,
        storage_available,
        crate::updater::read_flag(storage, crate::updater::FIRMWARE_AUTO_KEY),
        debug_first_newer.as_deref(),
    ))
}

/// `InstallFirmwareUpdate` and `SwitchFirmwareBuild`
pub(super) async fn install_firmware_update<D: DeviceLink>(
    want: crate::firmware_update::Want,
    confirm: bool,
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    device: &D,
    pending_ops: &Arc<Mutex<PendingOperations>>,
    updates: Option<&UpdateService>,
) -> IpcResponse {
    let manifest = updates.and_then(|u| u.manifest());
    match crate::firmware_update::install(
        manifest.as_ref(),
        want,
        confirm,
        state,
        storage,
        device,
        pending_ops,
    )
    .await
    {
        Ok(crate::firmware_update::FirmwareUpdateOutcome::Installed { from, to, info }) => {
            IpcResponse::FirmwareUpdateFinished {
                from,
                to,
                firmware_version: info.firmware_version.clone(),
                running_partition: info.running_partition.clone(),
                protocol_version: info.protocol_version,
                compatible: info.protocol_version == opad_protocol::DEVICE_PROTOCOL_VERSION,
            }
        }
        Ok(crate::firmware_update::FirmwareUpdateOutcome::Refused { reasons }) => {
            IpcResponse::OperationRejected {
                reason: reasons.join(" "),
            }
        }
        // Everything that reaches here has either written nothing or
        // says plainly that it wrote something and the pad did not come
        // back. Neither is ever reported as a success.
        Err(e) => IpcResponse::Error(e.to_string()),
    }
}
