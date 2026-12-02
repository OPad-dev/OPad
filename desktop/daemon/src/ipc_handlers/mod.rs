use parking_lot::Mutex;
use std::sync::Arc;

use opad_ipc::{IpcRequest, IpcResponse};
use opad_layout::Screen;
use opad_model::RuntimeMode;
use opad_storage::Storage;

use crate::log_hub::LogHub;
use crate::runtime::{DaemonState, PendingOperations};
use crate::sync::DeviceLink;
use crate::updater::UpdateService;

mod connection;
mod counters;
mod flash;
mod pad_config;
mod pad_tools;
mod status;
mod updates;

pub use connection::{holds_flash_pause, refuse_before_handshake, serve_connection, FlashStep};
pub use counters::take_over_if_pad_is_ahead;
pub use pad_config::wait_for_layout_ack;

/// The refusal every pad-writing handler returns while
/// [`DaemonState::pad_guard`] says the connected pad must be left alone.
fn refuse_if_pad_guarded(state: &Arc<Mutex<DaemonState>>) -> Option<IpcResponse> {
    state
        .lock()
        .pad_guard()
        .map(|reason| IpcResponse::Error(reason.to_string()))
}

/// The refusal for tools that reach into the pad (pin detection, the board
/// test, the easter egg): a guarded pad is left alone, and a map or its
/// cooldown is never interrupted by them (D2-09)
fn refuse_pad_tool(state: &Arc<Mutex<DaemonState>>) -> Option<IpcResponse> {
    refuse_if_pad_guarded(state).or_else(|| {
        matches!(
            state.lock().mode,
            RuntimeMode::Playing | RuntimeMode::Cooldown
        )
        .then(|| IpcResponse::Error("Not while a map is played".to_string()))
    })
}

/// Answers one IPC request.
///
/// Lock rule for everything in the daemon: the state lock and the storage
/// lock are never held at the same time. Copy what is needed out of one,
/// release it, then take the other. Requests run concurrently (one task per
/// connection), so a handler holding state while waiting for storage and
/// another holding storage while waiting for state would stop the daemon for
/// good.
pub async fn handle_ipc_request<D: DeviceLink>(
    req: IpcRequest,
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    device: &D,
    log_hub: &LogHub,
    pending_ops: &Arc<Mutex<PendingOperations>>,
    updates: Option<&UpdateService>,
) -> IpcResponse {
    let mode = { state.lock().mode };

    match req {
        IpcRequest::Handshake {
            client_protocol,
            client_version,
        } => connection::handshake(client_protocol, client_version, state),
        IpcRequest::Shutdown => connection::shutdown(state),

        IpcRequest::GetStatus => status::get_status(state, storage),
        IpcRequest::GetUiValues => status::get_ui_values(state),
        IpcRequest::GetTapStats => IpcResponse::TapStats(state.lock().tap.snapshot.clone()),
        IpcRequest::SetTapHistoryPeriod { days } => {
            status::set_tap_history_period(days, state, storage)
        }
        IpcRequest::GetLogEntries {
            since_seq,
            limit,
            level,
            source,
        } => {
            let (entries, latest_seq) =
                log_hub.get_matching_entries(since_seq, limit, level, source);
            IpcResponse::LogEntries {
                entries,
                latest_seq,
            }
        }
        IpcRequest::GetHeCalibrationProgress => {
            let prog = state.lock().latest_he_progress.clone();
            IpcResponse::HeCalibrationProgress(prog)
        }

        IpcRequest::GetLayouts => {
            let st = state.lock();
            IpcResponse::Layouts {
                idle: st.custom_layouts.get(&Screen::Idle).cloned(),
                playing: st.custom_layouts.get(&Screen::Playing).cloned(),
            }
        }
        IpcRequest::SetLayout { screen, layout } => {
            pad_config::set_layout(screen, layout, state, storage, device, pending_ops, mode).await
        }
        IpcRequest::ResetLayout { screen } => {
            pad_config::reset_layout(screen, state, storage, device, pending_ops, mode).await
        }
        IpcRequest::UpdateConfig(new_config) => {
            pad_config::update_config(new_config, state, storage, device, pending_ops, mode).await
        }

        IpcRequest::GetUpdateStatus => updates::get_update_status(updates),
        IpcRequest::CheckForUpdates => updates::check_for_updates(mode, updates),
        IpcRequest::SetUpdateChannel { channel } => {
            updates::set_update_channel(channel, storage, updates)
        }
        IpcRequest::SetUpdateEnabled { component, enabled } => {
            updates::set_update_enabled(component, enabled, state, storage)
        }
        IpcRequest::InstallUpdate { component } => {
            updates::install_update(component, mode, updates)
        }
        IpcRequest::GetFirmwareUpdate => updates::get_firmware_update(state, storage, updates),
        IpcRequest::InstallFirmwareUpdate { confirm } => {
            let want = crate::firmware_update::Want::Update;
            updates::install_firmware_update(
                want,
                confirm,
                state,
                storage,
                device,
                pending_ops,
                updates,
            )
            .await
        }
        IpcRequest::SwitchFirmwareBuild { debug, confirm } => {
            use opad_update::firmware::Build;
            let want = crate::firmware_update::Want::Switch(if debug {
                Build::Debug
            } else {
                Build::Normal
            });
            updates::install_firmware_update(
                want,
                confirm,
                state,
                storage,
                device,
                pending_ops,
                updates,
            )
            .await
        }

        IpcRequest::ForceSync => {
            counters::force_sync(state, storage, device, pending_ops, mode).await
        }
        IpcRequest::ResetCounters { confirm } => {
            counters::reset_counters(confirm, state, storage, device, pending_ops).await
        }
        IpcRequest::RestoreDeviceFromPc { confirm } => {
            counters::restore_device_from_pc(confirm, state, storage, device).await
        }
        IpcRequest::ImportPcFromDevice { confirm } => {
            counters::import_pc_from_device(confirm, state, storage, device).await
        }
        IpcRequest::ResolveTakeover {
            take_over,
            keep_device_counters,
        } => {
            counters::resolve_takeover(take_over, keep_device_counters, state, storage, device)
                .await
        }
        IpcRequest::ResolveReplacement { restore } => {
            counters::resolve_replacement(restore, state, storage, device).await
        }
        IpcRequest::ExportBackup => counters::export_backup(state, storage),
        IpcRequest::PreviewImport(backup) => counters::preview_import(backup, state),
        IpcRequest::ImportBackup { backup, confirm } => {
            counters::import_backup(backup, confirm, state, storage, device).await
        }

        IpcRequest::PrepareFlash => flash::prepare_flash(state, device, mode).await,
        IpcRequest::FinishFlash => flash::finish_flash(state, device).await,
        IpcRequest::FlashOverUsb { image } => flash::flash_over_usb(&image, state, device).await,
        IpcRequest::ResumeDevice => flash::resume_device(state, device),

        IpcRequest::RunBoardTest => pad_tools::run_board_test(state, device).await,
        IpcRequest::DetectPin {
            key_id,
            timeout_ms,
            exclude_gpio,
        } => pad_tools::detect_pin(key_id, timeout_ms, exclude_gpio, state, device).await,
        IpcRequest::PlayAnimation { animation, grade } => {
            pad_tools::play_animation(animation, grade, state, device).await
        }
        IpcRequest::RestartPad => pad_tools::restart_pad(state, device).await,
        IpcRequest::StartHeCalibration => pad_tools::start_he_calibration(state, device).await,
        IpcRequest::CancelHeCalibration => pad_tools::cancel_he_calibration(state, device).await,
        IpcRequest::GetHeLive => pad_tools::get_he_live(state, device),
        IpcRequest::TriggerEasterEgg => pad_tools::trigger_easter_egg(state, device).await,
        IpcRequest::ResetLatencyStats => pad_tools::reset_latency_stats(state, device).await,

        IpcRequest::GetTosuSource => match updates {
            Some(u) => crate::tosu_choice::source(u.tosu()),
            None => IpcResponse::TosuSource(opad_tosu::tosu_source(
                crate::tosu_choice::load().as_deref(),
            )),
        },

        IpcRequest::SetTosuPath(path) => match updates {
            Some(u) => crate::tosu_choice::set(
                u.tosu(),
                opad_tosu::custom_tosu_path_file().as_deref(),
                path,
            ),
            None => IpcResponse::Error("This daemon does not run tosu.".to_string()),
        },

        // The connection loop answers it (`serve_connection`): the watches
        // belong to the connection, which this function never sees
        IpcRequest::Subscribe { .. } => {
            IpcResponse::Error("Subscribe is only served on a connection".to_string())
        }
    }
}
