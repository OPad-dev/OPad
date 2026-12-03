use parking_lot::Mutex;
use std::sync::Arc;
use tracing::info;

use opad_device::DeviceEvent;
use opad_ipc::{CurrentBackupState, IpcRequest, IpcResponse};
use opad_model::{
    char_to_hid_usage, CounterState, DeviceConfig, DeviceInfo, JsonBackup, RuntimeMode,
};
use opad_storage::Storage;

use super::pad_config::{pad_settings_differ, push_config_to_pad, CONFIG_ACK_TIMEOUT};
use super::{handle_ipc_request, refuse_if_pad_guarded};
use crate::identity;
use crate::log_hub::LogHub;
use crate::runtime::{DaemonState, PendingCounterReset, PendingOperations};
use crate::sync::{await_event, perform_sync, AwaitError, DeviceLink};

/// Resolves a pending takeover without asking when the pad has at least as many
/// presses as this PC on both keys: the pad is taken over keeping its own
/// counters, exactly as if the user had picked that, so nothing is lost. When
/// this PC is ahead the prompt stays for the user. Returns whether it resolved.
pub async fn take_over_if_pad_is_ahead<D: DeviceLink>(
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    device: &D,
    log_hub: &LogHub,
    pending_ops: &Arc<Mutex<PendingOperations>>,
) -> bool {
    let (pending, st_pc) = {
        let st = state.lock();
        (st.pending_takeover.clone(), st.pc_counters.clone())
    };
    let Some(pending) = pending else {
        return false;
    };
    // This PC's counters for this pad; none means it has never counted for it
    let pc = storage
        .lock()
        .as_ref()
        .and_then(|s| s.load_device_state(&pending.device_id).unwrap_or(None))
        .or(st_pc.filter(|c| c.device_id == pending.device_id));
    let pad = CounterState {
        device_id: pending.device_id.clone(),
        lifetime_key1: pending.device_key1,
        lifetime_key2: pending.device_key2,
        ..Default::default()
    };
    if crate::runtime::pc_is_ahead(pc.as_ref(), &pad) {
        return false;
    }
    info!(
        "Pad {} is paired with another installation but has at least this PC's presses; taking it over without asking",
        pending.device_id
    );
    let resp = Box::pin(handle_ipc_request(
        IpcRequest::ResolveTakeover {
            take_over: true,
            keep_device_counters: true,
        },
        state,
        storage,
        device,
        log_hub,
        pending_ops,
        None,
    ))
    .await;
    matches!(resp, IpcResponse::CountersRestored { .. })
}

/// `ForceSync`
pub(super) async fn force_sync<D: DeviceLink>(
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    device: &D,
    pending_ops: &Arc<Mutex<PendingOperations>>,
    mode: RuntimeMode,
) -> IpcResponse {
    if let Some(refused) = refuse_if_pad_guarded(state) {
        return refused;
    }
    if mode == RuntimeMode::Playing || mode == RuntimeMode::Cooldown {
        return IpcResponse::OperationRejected {
            reason: "Cannot force synchronization during gameplay or cooldown".to_string(),
        };
    }
    if storage.lock().is_none() {
        return IpcResponse::OperationRejected {
            reason: "Database unavailable: counter sync is rejected without persistent storage"
                .to_string(),
        };
    }
    match perform_sync(state, storage, device, pending_ops).await {
        Ok(counters) => IpcResponse::SyncCompleted {
            success: true,
            counters,
        },
        Err(e) => IpcResponse::Error(format!("Sync failed: {}", e)),
    }
}

/// `ResetCounters`
pub(super) async fn reset_counters<D: DeviceLink>(
    confirm: bool,
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    device: &D,
    pending_ops: &Arc<Mutex<PendingOperations>>,
) -> IpcResponse {
    // Not while a sync is rewriting the counters, and the mode is
    // read again after the wait (see `sync::counters_lock`)
    let _counters = crate::sync::counters_lock().lock().await;
    let mode = state.lock().mode;
    if let Some(refused) = refuse_if_pad_guarded(state) {
        return refused;
    }
    if !confirm {
        return IpcResponse::OperationRejected {
            reason: "ResetCounters requires explicit confirmation (--yes or modal confirm)"
                .to_string(),
        };
    }

    if mode == RuntimeMode::Playing || mode == RuntimeMode::Cooldown {
        return IpcResponse::OperationRejected {
            reason: "Cannot reset counters during gameplay or cooldown".to_string(),
        };
    }

    if storage.lock().is_none() {
        return IpcResponse::OperationRejected {
            reason: "Database unavailable: counter reset is rejected without persistent storage"
                .to_string(),
        };
    }

    let (updated, info, connected) = {
        let st = state.lock();
        let mut updated = st.counters.clone();
        updated.counter_generation = updated.counter_generation.saturating_add(1);
        updated.lifetime_key1 = 0;
        updated.lifetime_key2 = 0;
        (updated, st.device_info.clone(), st.device_connected)
    };
    // Key 3 too: the reset reaches the pad as a sync to zeros. Nothing
    // changes here unless the pad took it (D2-02).
    if connected {
        if let Some(failed) = push_counters_to_pad(device, &updated, Some(0)).await {
            return failed;
        }
    }
    state.lock().counters = updated.clone();
    // Saved with the state lock released
    if let Some(info) = &info {
        if let Some(s) = storage.lock().as_ref() {
            let _ = s.save_device_state(info, &updated);
            let _ = s.save_key3_lifetime(&info.device_id, 0);
        }
    }
    let target = info.map(|i| i.device_id);

    if !connected {
        // Honoured by the next sync with this pad (perform_sync)
        pending_ops.lock().pending_device_push = Some(PendingCounterReset { device_id: target });
    }
    info!("Lifetime counters reset with incremented generation");
    IpcResponse::CountersReset { counters: updated }
}

/// `RestoreDeviceFromPc`
pub(super) async fn restore_device_from_pc<D: DeviceLink>(
    confirm: bool,
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    device: &D,
) -> IpcResponse {
    // Not while a sync is rewriting the counters, and the mode is
    // read again after the wait (see `sync::counters_lock`)
    let _counters = crate::sync::counters_lock().lock().await;
    let mode = state.lock().mode;
    let preflight = counter_overwrite_preflight(
        state,
        storage,
        mode,
        confirm,
        OverwriteText {
            busy: "Cannot restore counters during active gameplay or cooldown",
            unconfirmed: "Confirmation required to force-restore ESP counters from PC",
            no_storage: "Database unavailable: restore from PC is rejected without \
                         persistent storage",
        },
    );
    let CounterOverwrite {
        info,
        counters: in_memory_counters,
        pc: pc_state,
    } = match preflight {
        Ok(p) => p,
        Err(refused) => return *refused,
    };
    let Some(pc_counters) = pc_state else {
        return IpcResponse::OperationRejected {
            reason: "No PC counter state found in database for this device".to_string(),
        };
    };

    let new_gen = std::cmp::max(
        pc_counters.counter_generation,
        in_memory_counters.counter_generation,
    )
    .saturating_add(1);
    let target = CounterState {
        device_id: info.device_id.clone(),
        counter_generation: new_gen,
        lifetime_key1: pc_counters.lifetime_key1,
        lifetime_key2: pc_counters.lifetime_key2,
        map_key1: 0,
        map_key2: 0,
    };

    let pc_key3 = storage
        .lock()
        .as_ref()
        .and_then(|s| s.load_key3_lifetime(&info.device_id).ok().flatten());
    if let Some(failed) = push_counters_to_pad(device, &target, pc_key3).await {
        return failed;
    }
    if let Some(s) = storage.lock().as_ref() {
        let _ = s.save_device_state(&info, &target);
        let _ = s.touch_device_last_seen(&info.device_id);
    }
    {
        let mut st = state.lock();
        st.counters = target.clone();
        st.pc_counters = Some(target.clone());
        st.esp_counters = Some(target.clone());
    }
    info!(
        "Force-restored ESP counters from PC (generation: {})",
        new_gen
    );
    IpcResponse::CountersRestored { counters: target }
}

/// `ImportPcFromDevice`
pub(super) async fn import_pc_from_device<D: DeviceLink>(
    confirm: bool,
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    device: &D,
) -> IpcResponse {
    // Not while a sync is rewriting the counters, and the mode is
    // read again after the wait (see `sync::counters_lock`)
    let _counters = crate::sync::counters_lock().lock().await;
    let mode = state.lock().mode;
    let preflight = counter_overwrite_preflight(
        state,
        storage,
        mode,
        confirm,
        OverwriteText {
            busy: "Cannot import counters during active gameplay or cooldown",
            unconfirmed: "Confirmation required to overwrite PC counters from ESP",
            no_storage: "Database unavailable: import from device is rejected without \
                         persistent storage",
        },
    );
    let CounterOverwrite {
        info,
        counters: in_memory_counters,
        pc: pc_state,
    } = match preflight {
        Ok(p) => p,
        Err(refused) => return *refused,
    };
    let pc_gen = pc_state.as_ref().map(|c| c.counter_generation).unwrap_or(0);

    let new_gen = std::cmp::max(pc_gen, in_memory_counters.counter_generation).saturating_add(1);
    let target = CounterState {
        device_id: info.device_id.clone(),
        counter_generation: new_gen,
        lifetime_key1: in_memory_counters.lifetime_key1,
        lifetime_key2: in_memory_counters.lifetime_key2,
        map_key1: 0,
        map_key2: 0,
    };

    let pad_key3 = state.lock().key3.map(|k| k.lifetime);
    if let Some(failed) = push_counters_to_pad(device, &target, None).await {
        return failed;
    }
    if let Some(s) = storage.lock().as_ref() {
        let _ = s.save_device_state(&info, &target);
        let _ = s.touch_device_last_seen(&info.device_id);
        if let Some(k3) = pad_key3 {
            let _ = s.save_key3_lifetime(&info.device_id, k3);
        }
    }
    {
        let mut st = state.lock();
        st.counters = target.clone();
        st.pc_counters = Some(target.clone());
        st.esp_counters = Some(target.clone());
    }
    info!(
        "Overwrote PC database counters from ESP (generation: {})",
        new_gen
    );
    IpcResponse::CountersRestored { counters: target }
}

/// `ResolveTakeover`
pub(super) async fn resolve_takeover<D: DeviceLink>(
    take_over: bool,
    keep_device_counters: bool,
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    device: &D,
) -> IpcResponse {
    // Not while a sync is rewriting the counters, and the mode is
    // read again after the wait (see `sync::counters_lock`)
    let _counters = crate::sync::counters_lock().lock().await;
    let mode = state.lock().mode;
    // P1-3: taking over writes NVS on the pad and SQLite here.
    if mode == RuntimeMode::Playing || mode == RuntimeMode::Cooldown {
        return IpcResponse::OperationDeferred {
            reason: "Cannot resolve pad ownership during gameplay or cooldown".to_string(),
        };
    }

    let (pending, info_opt, device_counters, install_id) = {
        let mut st = state.lock();
        (
            st.pending_takeover.take(),
            st.device_info.clone(),
            st.counters.clone(),
            st.install_id.clone(),
        )
    };
    let Some(pending) = pending else {
        return IpcResponse::OperationRejected {
            reason: "No pad is waiting on an ownership decision".to_string(),
        };
    };
    let Some(info) = info_opt else {
        return IpcResponse::OperationRejected {
            reason: "No device currently connected".to_string(),
        };
    };

    if !take_over {
        // "Leave it alone": nothing is written to the pad and nothing
        // is synced from it. It stays a working keyboard (§A.6.1).
        info!(
            "Leaving pad {} with its current owner; telemetry and config stay off",
            pending.device_id
        );
        return IpcResponse::OperationRejected {
            reason: "Left the pad paired with its other installation".to_string(),
        };
    }

    if storage.lock().is_none() {
        // Put the prompt back: an unanswerable takeover must not be
        // silently forgotten.
        state.lock().pending_takeover = Some(pending);
        return IpcResponse::OperationRejected {
            reason: "Database unavailable: taking over a pad needs persistent storage".to_string(),
        };
    }

    // The pad is ours from here. Which counters survive is the user's
    // choice, and is applied before anything is saved, so no counter is
    // ever written under the wrong owner (§W3-3).
    let pc_state = {
        let s_guard = storage.lock();
        s_guard
            .as_ref()
            .and_then(|s| s.load_device_state(&info.device_id).unwrap_or(None))
    };
    let pc_gen = pc_state.as_ref().map(|c| c.counter_generation).unwrap_or(0);
    let new_gen = std::cmp::max(pc_gen, device_counters.counter_generation).saturating_add(1);

    let (key1, key2) = if keep_device_counters {
        (device_counters.lifetime_key1, device_counters.lifetime_key2)
    } else {
        pc_state
            .as_ref()
            .map(|c| (c.lifetime_key1, c.lifetime_key2))
            .unwrap_or((0, 0))
    };
    let target = CounterState {
        device_id: info.device_id.clone(),
        counter_generation: new_gen,
        lifetime_key1: key1,
        lifetime_key2: key2,
        map_key1: 0,
        map_key2: 0,
    };

    // Record the new owner on the pad itself *before* anything else,
    // and refuse the takeover if it does not stick. Without this the
    // pad still names the other install and would prompt again on the
    // next connect, which §W3-3 says must not happen.
    let Some(owner) = install_id.as_deref().and_then(identity::parse_owner_id) else {
        state.lock().pending_takeover = Some(pending);
        return IpcResponse::OperationRejected {
            reason: "This install has no identity, so it cannot take a pad over".to_string(),
        };
    };
    if let Err(e) = device.claim_ownership(&owner).await {
        state.lock().pending_takeover = Some(pending);
        return IpcResponse::Error(format!("Could not record ownership on the pad: {}", e));
    }

    if let Some(failed) = push_counters_to_pad(device, &target, None).await {
        state.lock().pending_takeover = Some(pending);
        return failed;
    }
    if let Some(s) = storage.lock().as_ref() {
        let _ = s.save_device_state(&info, &target);
        let _ = s.touch_device_last_seen(&info.device_id);
    }
    // The pad is ours now, so the config we suppressed while it was
    // foreign goes out (§W3-3)...
    // ...and so do the custom layouts, held back on connect under the
    // same condition
    let (config, layouts) = {
        let st = state.lock();
        (st.config.clone(), st.custom_layouts.clone())
    };
    let _ = device.send_config(&config).await;
    for (screen, layout) in &layouts {
        let _ = device.send_layout(*screen, layout).await;
    }
    {
        let mut st = state.lock();
        st.foreign_pad = false;
        st.counters = target.clone();
        st.pc_counters = Some(target.clone());
        st.esp_counters = Some(target.clone());
    }
    info!(
        "Took over pad {} (keeping {} counters, generation {})",
        info.device_id,
        if keep_device_counters {
            "the pad's"
        } else {
            "this PC's"
        },
        new_gen
    );
    IpcResponse::CountersRestored { counters: target }
}

/// `ResolveReplacement`
pub(super) async fn resolve_replacement<D: DeviceLink>(
    restore: bool,
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    device: &D,
) -> IpcResponse {
    // Not while a sync is rewriting the counters, and the mode is
    // read again after the wait (see `sync::counters_lock`)
    let _counters = crate::sync::counters_lock().lock().await;
    let mode = state.lock().mode;
    if mode == RuntimeMode::Playing || mode == RuntimeMode::Cooldown {
        return IpcResponse::OperationRejected {
            reason: "Cannot resolve replacement during gameplay or cooldown".to_string(),
        };
    }
    if storage.lock().is_none() {
        return IpcResponse::OperationRejected {
            reason:
                "Database unavailable: resolving replacement is rejected without persistent storage"
                    .to_string(),
        };
    }

    // Peek, check, and take the prompt only once it is resolved: a
    // refusal keeps it, so the user is asked again (D2-04)
    let (old_device_id_opt, current_info_opt, current_counters, connected, guarded) = {
        let st = state.lock();
        (
            st.pending_replacement.clone(),
            st.device_info.clone(),
            st.counters.clone(),
            st.device_connected,
            st.foreign_pad || st.pending_takeover.is_some(),
        )
    };

    let Some(current_info) = current_info_opt.filter(|_| connected) else {
        return IpcResponse::OperationRejected {
            reason: "No device currently connected to resolve replacement for".to_string(),
        };
    };
    if guarded {
        return IpcResponse::OperationRejected {
            reason: "This pad belongs to another installation: resolve that first".to_string(),
        };
    }

    if restore {
        let old_state = old_device_id_opt.as_ref().and_then(|old_id| {
            let s_guard = storage.lock();
            s_guard
                .as_ref()
                .and_then(|s| s.load_device_state(old_id).unwrap_or(None))
                .map(|c| (old_id.clone(), c))
        });
        let Some((old_id, old_c)) = old_state else {
            return IpcResponse::OperationRejected {
                reason: "No previous device state found to restore from".to_string(),
            };
        };
        let new_gen = std::cmp::max(
            old_c.counter_generation,
            current_counters.counter_generation,
        )
        .saturating_add(1);
        let restored = CounterState {
            device_id: current_info.device_id.clone(),
            counter_generation: new_gen,
            lifetime_key1: old_c.lifetime_key1,
            lifetime_key2: old_c.lifetime_key2,
            map_key1: 0,
            map_key2: 0,
        };
        let old_key3 = storage
            .lock()
            .as_ref()
            .and_then(|s| s.load_key3_lifetime(&old_id).ok().flatten());
        if let Some(failed) = push_counters_to_pad(device, &restored, old_key3).await {
            return failed;
        }
        if let Some(s) = storage.lock().as_ref() {
            let _ = s.save_device_state(&current_info, &restored);
            let _ = s.touch_device_last_seen(&current_info.device_id);
            if let Some(k3) = old_key3 {
                let _ = s.save_key3_lifetime(&current_info.device_id, k3);
            }
        }
        {
            let mut st = state.lock();
            st.pending_replacement = None;
            st.counters = restored.clone();
            st.pc_counters = Some(restored.clone());
            st.esp_counters = Some(restored.clone());
        }
        info!("Restored lifetime counters from previous pad");
        IpcResponse::CountersReset { counters: restored }
    } else {
        // Treat as new pad: register it in SQLite
        if let Some(s) = storage.lock().as_ref() {
            let _ = s.save_device_state(&current_info, &current_counters);
            let _ = s.touch_device_last_seen(&current_info.device_id);
        }
        state.lock().pending_replacement = None;
        info!("Adopted new pad as separate device");
        IpcResponse::CountersReset {
            counters: current_counters,
        }
    }
}

/// `ExportBackup`
pub(super) fn export_backup(
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
) -> IpcResponse {
    match crate::backup::current(state, storage) {
        // The same document the automatic backup writes (§21), built in
        // one place so a manual export and an automatic one cannot differ.
        Some(backup) => IpcResponse::BackupExported(backup),
        None => IpcResponse::OperationRejected {
            reason: "No counters known yet: connect the pad once".to_string(),
        },
    }
}

/// `PreviewImport`
pub(super) fn preview_import(backup: JsonBackup, state: &Arc<Mutex<DaemonState>>) -> IpcResponse {
    if let Err(err) = backup.validate() {
        return IpcResponse::Error(format!("Invalid backup: {}", err));
    }

    let st = state.lock();
    let current = Some(CurrentBackupState {
        device_id: st.counters.device_id.clone(),
        counter_generation: st.counters.counter_generation,
        lifetime_key1: st.counters.lifetime_key1,
        lifetime_key2: st.counters.lifetime_key2,
        lifetime_key3: st.key3.map(|k| k.lifetime),
        config: st.config.clone(),
    });

    let device_id_matches =
        st.counters.device_id.is_empty() || st.counters.device_id == backup.device.device_id;
    let key3_rollback = matches!(
        (backup.stats.lifetime_key3, st.key3),
        (Some(incoming), Some(now)) if incoming < now.lifetime
    );
    let is_counter_rollback = backup.stats.lifetime_key1 < st.counters.lifetime_key1
        || backup.stats.lifetime_key2 < st.counters.lifetime_key2
        || key3_rollback;

    let mut warnings = Vec::new();
    if !device_id_matches {
        warnings.push(format!(
            "Device ID mismatch: backup is for '{}', current pad is '{}'",
            backup.device.device_id, st.counters.device_id
        ));
    }
    if is_counter_rollback {
        warnings.push(
            "Incoming lifetime counters are lower than current counters (counter rollback)"
                .to_string(),
        );
    }
    if backup.device.counter_generation <= st.counters.counter_generation {
        warnings.push(
            "Incoming counter generation is not greater than current generation; generation will be bumped"
                .to_string(),
        );
    }

    IpcResponse::ImportPreview {
        current,
        incoming: backup,
        device_id_matches,
        is_counter_rollback,
        warnings,
    }
}

/// `ImportBackup`
pub(super) async fn import_backup<D: DeviceLink>(
    backup: JsonBackup,
    confirm: bool,
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    device: &D,
) -> IpcResponse {
    // Not while a sync is rewriting the counters, and the mode is
    // read again after the wait (see `sync::counters_lock`)
    let _counters = crate::sync::counters_lock().lock().await;
    let mode = state.lock().mode;
    if let Some(refused) = refuse_if_pad_guarded(state) {
        return refused;
    }
    if !confirm {
        return IpcResponse::OperationRejected {
            reason: "ImportBackup requires explicit confirmation (--yes or user confirmation)"
                .to_string(),
        };
    }

    if mode == RuntimeMode::Playing || mode == RuntimeMode::Cooldown {
        return IpcResponse::OperationRejected {
            reason: "Cannot import backup during gameplay or cooldown".to_string(),
        };
    }

    if storage.lock().is_none() {
        return IpcResponse::OperationRejected {
            reason: "Database unavailable: backup import is rejected without persistent storage"
                .to_string(),
        };
    }

    if let Err(err) = backup.validate() {
        return IpcResponse::Error(format!("Invalid backup: {}", err));
    }

    let (current_tosu, current_gen) = {
        let st = state.lock();
        (
            st.config.tosu_endpoint.clone(),
            st.counters.counter_generation,
        )
    };

    let k1_usage = char_to_hid_usage(&backup.config.key1).unwrap_or(0x1D);
    let k2_usage = char_to_hid_usage(&backup.config.key2).unwrap_or(0x1B);

    // Key 3 and the game keys come from the backup when it has them
    // (a three-key pad's); otherwise they stay as they are
    let kept = { state.lock().config.clone() };
    let new_config = DeviceConfig {
        key3_hid_usage: backup
            .config
            .key3_hid_usage()
            .ok()
            .flatten()
            .unwrap_or(kept.key3_hid_usage),
        key3_he: backup.config.key3_he.or(kept.key3_he),
        game_keys: backup.config.game_keys.unwrap_or(kept.game_keys),
        key1_hid_usage: k1_usage,
        key2_hid_usage: k2_usage,
        debounce_us: backup.config.debounce_us,
        brightness: backup.config.brightness,
        display_sleep_seconds: backup.config.display_sleep_seconds,
        gameplay_display_hz: backup.config.gameplay_display_hz,
        tosu_endpoint: current_tosu,
        key1_gpio: backup.config.key1_gpio,
        key2_gpio: backup.config.key2_gpio,
        swipe_left_action: backup.config.swipe_left_action,
        swipe_right_action: backup.config.swipe_right_action,
        swipe_left_key: backup.config.swipe_left_key,
        swipe_right_key: backup.config.swipe_right_key,
        swipe_up_action: backup.config.swipe_up_action,
        swipe_down_action: backup.config.swipe_down_action,
        swipe_up_key: backup.config.swipe_up_key,
        swipe_down_key: backup.config.swipe_down_key,
        swipe_up_modifiers: backup.config.swipe_up_modifiers,
        swipe_down_modifiers: backup.config.swipe_down_modifiers,
        swipe_left_modifiers: backup.config.swipe_left_modifiers,
        swipe_right_modifiers: backup.config.swipe_right_modifiers,
        result_animations: backup.config.result_animations,
        // From the backup when it has them; otherwise left as the
        // pad has them (D7-I4)
        key1_he: backup.config.key1_he,
        key2_he: backup.config.key2_he,
    };

    let new_counters = CounterState {
        device_id: backup.device.device_id.clone(),
        counter_generation: std::cmp::max(current_gen, backup.device.counter_generation)
            .saturating_add(1),
        lifetime_key1: backup.stats.lifetime_key1,
        lifetime_key2: backup.stats.lifetime_key2,
        map_key1: 0,
        map_key2: 0,
    };

    // Like UpdateConfig: the pad's settings live on the pad, and its
    // copy would replace the imported ones on the next connect (D2-01).
    // Connected, the pad takes the settings and the counters before
    // anything here is written (D2-02).
    if !state.lock().device_connected {
        if pad_settings_differ(&kept, &new_config) {
            return IpcResponse::OperationRejected {
                reason: "The pad is not connected. Its settings are stored on the pad, \
                         so connect it to import this backup."
                    .to_string(),
            };
        }
    } else {
        if let Some(failed) = push_config_to_pad(device, &new_config).await {
            return failed;
        }
        if let Some(failed) =
            push_counters_to_pad(device, &new_counters, backup.stats.lifetime_key3).await
        {
            return failed;
        }
    }

    // Read before the storage lock is taken, never under it
    let connected_firmware = state
        .lock()
        .device_info
        .as_ref()
        .map(|i| i.firmware_version.clone());
    if let Some(s) = storage.lock().as_ref() {
        let _ = s.save_config(&new_config);
        let last_firmware_version = connected_firmware
            .or_else(|| {
                s.list_device_states()
                    .ok()?
                    .into_iter()
                    .find(|(d, _)| d.device_id == backup.device.device_id)
                    .map(|(d, _)| d.firmware_version)
            })
            .unwrap_or_default();
        let stored = opad_storage::StoredDevice {
            device_id: backup.device.device_id,
            board_profile: backup.device.board_profile,
            firmware_version: last_firmware_version,
            last_seen_at: None,
        };
        let _ = s.save_stored_device(&stored, &new_counters);
        if let Some(k3) = backup.stats.lifetime_key3 {
            let _ = s.save_key3_lifetime(&stored.device_id, k3);
        }
    }

    {
        let mut st = state.lock();
        st.config = new_config.clone();
        st.counters = new_counters.clone();
    }

    info!("JSON Backup imported and applied");

    IpcResponse::BackupImported {
        success: true,
        counters: new_counters,
        config: new_config,
    }
}

/// What a refused counter overwrite says, per request
struct OverwriteText {
    busy: &'static str,
    unconfirmed: &'static str,
    no_storage: &'static str,
}

/// What a counter overwrite between the PC and the connected pad starts from
struct CounterOverwrite {
    info: DeviceInfo,
    /// The counters the daemon holds now (the pad's, once synced)
    counters: CounterState,
    /// This PC's stored counters for the pad, if it has any
    pc: Option<CounterState>,
}

/// The checks every counter overwrite makes before it touches anything, in
/// this order: a guarded pad, a map, the confirmation, the database, a
/// connected pad. `mode` is read after taking `sync::counters_lock`.
fn counter_overwrite_preflight(
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    mode: RuntimeMode,
    confirm: bool,
    text: OverwriteText,
) -> Result<CounterOverwrite, Box<IpcResponse>> {
    let rejected = |reason: &str| {
        Box::new(IpcResponse::OperationRejected {
            reason: reason.to_string(),
        })
    };
    if let Some(refused) = refuse_if_pad_guarded(state) {
        return Err(Box::new(refused));
    }
    if mode == RuntimeMode::Playing || mode == RuntimeMode::Cooldown {
        return Err(rejected(text.busy));
    }
    if !confirm {
        return Err(rejected(text.unconfirmed));
    }
    if storage.lock().is_none() {
        return Err(rejected(text.no_storage));
    }
    let (info, counters, connected) = {
        let st = state.lock();
        (
            st.device_info.clone(),
            st.counters.clone(),
            st.device_connected,
        )
    };
    let Some(info) = info else {
        return Err(rejected("No device currently connected"));
    };
    if !connected {
        return Err(rejected("Device is disconnected"));
    }
    let pc = storage
        .lock()
        .as_ref()
        .and_then(|s| s.load_device_state(&info.device_id).unwrap_or(None));
    Ok(CounterOverwrite { info, counters, pc })
}

/// Sends counters the pad must take as they are (force_restore) and waits
/// for its CounterSyncResult. `Some` is the answer for the client when the pad
/// was not reached, did not confirm, or refused; `None` means the pad has
/// them. Callers change nothing before this succeeds (D2-02).
async fn push_counters_to_pad<D: DeviceLink>(
    device: &D,
    counters: &CounterState,
    lifetime_key3: Option<u64>,
) -> Option<IpcResponse> {
    let mut events = device.subscribe();
    let seq = match device
        .send_counter_sync_key3(counters, true, lifetime_key3)
        .await
    {
        Ok(seq) => seq,
        Err(e) => {
            return Some(IpcResponse::Error(format!(
                "The pad did not take the counters ({e}). Nothing was changed; try again."
            )))
        }
    };
    let answer = await_event(&mut events, CONFIG_ACK_TIMEOUT, |e| match e {
        DeviceEvent::CounterSyncResult {
            seq: r_seq,
            success,
            message,
            ..
        } if r_seq == seq => Some((success, message)),
        _ => None,
    })
    .await;
    match answer {
        Ok((true, _)) => None,
        Ok((false, message)) => Some(IpcResponse::OperationRejected {
            reason: format!("The pad refused the counters ({message}). Nothing was changed."),
        }),
        Err(AwaitError::Closed) => {
            Some(IpcResponse::Error("Device event stream closed".to_string()))
        }
        Err(AwaitError::TimedOut) => Some(IpcResponse::Error(
            "The pad did not confirm the counters within 3 s. Nothing was changed; \
             check its USB cable and try again."
                .to_string(),
        )),
    }
}
