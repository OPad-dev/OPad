use std::sync::Arc;

use opad_device::DeviceManager;
use opad_model::{CounterState, LogSource};
use opad_storage::Storage;
use parking_lot::Mutex;
use tokio::sync::mpsc;
use tracing::{info, warn};

use crate::device_actor::DeviceCommand;
use crate::he_debug_log::HeDebugLog;
use crate::log_hub::LogHub;
use crate::runtime::{
    refresh_tap_history, DaemonState, PendingOperations, RuntimeAction, RuntimeController,
};
use crate::sync::{perform_sync, SyncGate};
use crate::{backup, identity};

/// What carrying out a `RuntimeAction` needs: the pad's command queue, the
/// state the daemon's tasks share, and where a sync reports back
pub struct ActionContext {
    /// Every runtime action reaches the pad through this one ordered queue
    pub device_cmd: mpsc::Sender<DeviceCommand>,
    /// This install's identity (§W3-1)
    pub install_id: Option<String>,
    pub storage: Arc<Mutex<Option<Storage>>>,
    pub daemon_state: Arc<Mutex<DaemonState>>,
    pub device_manager: Arc<DeviceManager>,
    pub log_hub: LogHub,
    pub pending_ops: Arc<Mutex<PendingOperations>>,
    pub sync_gate: Arc<SyncGate>,
    /// Syncs run in their own task (they can take ~10 s) and report back here
    pub sync_done_tx: mpsc::UnboundedSender<Result<CounterState, String>>,
    /// The HE debug firmware's log lines, kept in a file (he_debug_log.rs)
    pub he_debug_log: HeDebugLog,
}

/// Carries out one action the runtime controller asked for. The controller
/// itself is only needed to take back tap attempts that could not be saved.
pub async fn execute_action(
    action: RuntimeAction,
    ctx: &mut ActionContext,
    controller: &mut RuntimeController,
) {
    let ActionContext {
        device_cmd,
        install_id,
        storage,
        daemon_state,
        device_manager,
        log_hub,
        pending_ops,
        sync_gate,
        sync_done_tx,
        he_debug_log,
    } = ctx;
    match action {
        RuntimeAction::SendTimeSync => {
            let _ = device_cmd.send(DeviceCommand::TimeSync).await;
        }
        RuntimeAction::ClaimOwnership => {
            // §W3-2: an NVS write, which the firmware honours only
            // in IDLE. Connect time already is one.
            if let Some(owner) = install_id.as_deref().and_then(identity::parse_owner_id) {
                let _ = device_cmd
                    .send(DeviceCommand::ClaimOwnership(owner.to_vec()))
                    .await;
            }
        }
        RuntimeAction::SendConfig(cfg) => {
            let _ = device_cmd.send(DeviceCommand::Config(Box::new(cfg))).await;
        }
        RuntimeAction::SaveDeviceConfig(cfg) => {
            let s_guard = storage.lock();
            if let Some(s) = s_guard.as_ref() {
                if let Err(e) = s.save_config(&cfg) {
                    warn!("Failed to persist device configuration from pad: {}", e);
                } else {
                    info!("Saved pad configuration to SQLite database");
                }
            }
        }
        RuntimeAction::SendHostStatus {
            tosu_connected,
            is_playing,
            play_id,
            osu_active,
        } => {
            let _ = device_cmd
                .send(DeviceCommand::HostStatus {
                    tosu_connected,
                    is_playing,
                    play_id,
                    osu_active,
                })
                .await;
        }
        RuntimeAction::SendDataUpdate(changes) => {
            let _ = device_cmd.send(DeviceCommand::DataUpdate(changes)).await;
        }
        RuntimeAction::PlayAnimation { animation, grade } => {
            let _ = device_cmd
                .send(DeviceCommand::PlayAnimation { animation, grade })
                .await;
        }
        RuntimeAction::SendLayout(screen, layout) => {
            let _ = device_cmd.send(DeviceCommand::Layout(screen, layout)).await;
        }
        RuntimeAction::TakeOverIfPadIsAhead => {
            let ds = daemon_state.clone();
            let stg = storage.clone();
            let dm = device_manager.clone();
            let hub = log_hub.clone();
            let po = pending_ops.clone();
            tokio::spawn(async move {
                crate::ipc_handlers::take_over_if_pad_is_ahead(&ds, &stg, &*dm, &hub, &po).await;
            });
        }
        RuntimeAction::TriggerSync => {
            let ds = daemon_state.clone();
            let stg = storage.clone();
            let dm = device_manager.clone();
            let po = pending_ops.clone();
            let done = sync_done_tx.clone();
            // One sync at a time; triggers meanwhile run it once
            // more instead of queueing one each (D2-06)
            if sync_gate.request() {
                let gate = sync_gate.clone();
                tokio::spawn(async move {
                    loop {
                        let res = perform_sync(&ds, &stg, &*dm, &po).await;
                        let _ = done.send(res);
                        if !gate.finished() {
                            break;
                        }
                    }
                });
            }
        }
        RuntimeAction::RequestDeviceStatus => {
            let _ = device_cmd.send(DeviceCommand::RequestStatus).await;
        }
        RuntimeAction::SetStorageWritesAllowed(allowed) => {
            if let Some(s) = storage.lock().as_mut() {
                s.set_writes_allowed(allowed);
            }
        }
        RuntimeAction::SaveInitialDeviceState(info, counters) => {
            if let Some(s) = storage.lock().as_ref() {
                let _ = s.save_device_state(&info, &counters);
            }
        }
        RuntimeAction::TouchDeviceLastSeen(device_id) => {
            if let Some(s) = storage.lock().as_ref() {
                let _ = s.touch_device_last_seen(&device_id);
            }
        }
        RuntimeAction::PushEspLog {
            level,
            tag,
            message,
        } => {
            if HeDebugLog::is_debug_tag(&tag) {
                he_debug_log.write(&level.to_string(), &tag, &message);
            }
            log_hub.push(LogSource::Esp, level, &tag, message);
        }
        RuntimeAction::SaveTapStats {
            attempts,
            period_days,
        } => {
            save_tap_stats(storage, daemon_state, controller, attempts, period_days);
        }
        RuntimeAction::RefreshTapHistory => {
            refresh_tap_history(storage, daemon_state);
        }
        RuntimeAction::WriteAutoBackup => {
            // Synchronous and cheap (one small JSON file), and we
            // are in IDLE by construction. Every failure inside is
            // logged and swallowed: a backup must never be able to
            // take the daemon down or hold up anything else.
            if let Some(backup) = backup::current(daemon_state, storage) {
                if let Some(at) = backup::write_and_log(&backup) {
                    daemon_state.lock().last_backup = Some(backup::format_stamp(at));
                }
            }
        }
        RuntimeAction::LaunchGuiCalibration => launch_gui_calibration(),
    }
}

fn launch_gui_calibration() {
    info!("Pad is uncalibrated; launching GUI on calibration page");
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| {
            p.parent().map(|d| {
                d.join(if cfg!(windows) {
                    "opad-gui.exe"
                } else {
                    "opad-gui"
                })
            })
        })
        .filter(|p| p.exists())
        .unwrap_or_else(|| std::path::PathBuf::from("opad-gui"));
    let mut cmd = tokio::process::Command::new(exe);
    cmd.arg("--page").arg("calibrate");
    match cmd.spawn() {
        // Reaped when it exits (a hand-off to a running
        // app exits at once), not left a zombie (D2-13)
        Ok(mut child) => {
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
        }
        Err(e) => warn!("Failed to launch opad-gui on calibration page: {e}"),
    }
}

/// Saves the tap rate of ended attempts and the history period. IDLE by
/// construction. A failure keeps the attempts queued for the next IDLE tick
/// rather than losing them.
pub fn save_tap_stats(
    storage: &Arc<Mutex<Option<Storage>>>,
    daemon_state: &Arc<Mutex<DaemonState>>,
    controller: &mut RuntimeController,
    attempts: Vec<opad_model::tap_rate::AttemptStats>,
    period_days: Option<u32>,
) {
    let (unsaved, period_saved) = match storage.lock().as_ref() {
        None => (Some(attempts), period_days.is_none()),
        Some(s) => {
            let unsaved = match s.save_tap_attempts(&attempts) {
                Ok(n) => {
                    if n > 0 {
                        info!("Saved the tap rate of {} attempts", n);
                    }
                    None
                }
                Err(e) => {
                    warn!(
                        "Cannot save the tap rate of {} attempts yet: {}",
                        attempts.len(),
                        e
                    );
                    Some(attempts)
                }
            };
            let period_saved = period_days.is_none_or(|days| {
                s.set_tap_history_days(days)
                    .map_err(|e| warn!("Cannot save the tap rate history period yet: {}", e))
                    .is_ok()
            });
            (unsaved, period_saved)
        }
    };
    if let Some(attempts) = unsaved {
        controller.requeue_tap_attempts(attempts);
    }
    if !period_saved {
        daemon_state.lock().tap.period_unsaved = true;
    }
    refresh_tap_history(storage, daemon_state);
}
