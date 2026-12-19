#![cfg_attr(windows, windows_subsystem = "windows")]

use anyhow::{Context, Result};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{debug, error, info, warn};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use opad_device::DeviceManager;
use opad_ipc::{create_listener, get_socket_path};
use opad_layout::{Layout, Screen};
use opad_model::{CounterState, DeviceConfig, LogSource, RuntimeMode};
use opad_storage::Storage;
use opad_tosu::{spawn_tosu_supervisor, TosuManager};

// The modules live in the library (src/lib.rs), built once: the binary and
// tests/ run the same code
use opad_daemon::{
    actions, backup, device_actor, device_events, firmware_update, he_debug_log, identity,
    ipc_handlers, log_hub, osu_window, runtime, shutdown, sync, tosu_choice, tosu_offsets, updater,
};

use actions::{execute_action, save_tap_stats, ActionContext};
use device_actor::DeviceCommand;
use log_hub::{LogHub, LogHubLayer};
use runtime::{
    apply_event, DaemonState, PendingOperations, RuntimeAction, RuntimeController, RuntimeEvent,
};
use updater::UpdateService;

#[tokio::main]
async fn main() -> Result<()> {
    let log_hub = LogHub::new();
    let fmt_layer = tracing_subscriber::fmt::layer();
    let hub_layer = LogHubLayer::new(log_hub.clone());
    // RUST_LOG as given (RUST_LOG=debug works); INFO without it (D2-08)
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));

    tracing_subscriber::registry()
        .with(filter)
        .with(fmt_layer)
        .with(hub_layer)
        .init();

    // A panic in any task takes the whole daemon down, loudly, so the service
    // manager (systemd Restart=on-failure) restarts it clean. Left alone, tokio
    // swallows a task's panic and the daemon limps on with that task missing.
    std::panic::set_hook(Box::new(|info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        error!("opad-daemon panicked: {}\n{}", info, backtrace);
        eprintln!("opad-daemon panicked: {info}");
        std::process::exit(1);
    }));

    info!("Starting opad-daemon v{}", env!("CARGO_PKG_VERSION"));

    let socket_path = get_socket_path();
    // The listener before anything is started: of two daemons starting
    // together, the one that loses exits here with nothing to leave behind,
    // not after launching a tosu that exit() would orphan (D2-05)
    let ipc_listener = match create_listener(&socket_path) {
        Ok(l) => l,
        Err(opad_ipc::IpcError::AlreadyRunning) => {
            eprintln!("opad-daemon is already running");
            std::process::exit(0);
        }
        Err(e) => return Err(e.into()),
    };

    let db_path = opad_model::paths::database_path()
        .context("Cannot resolve where to keep the OPad database")?;
    info!("Using SQLite database at {}", db_path.display());
    let (
        storage,
        storage_error,
        initial_config,
        initial_device,
        initial_counters,
        initial_layouts,
        existing_ids,
    ) = open_storage(&db_path);

    // This install's identity (§W3-1), needed before the first pad connects
    // so an unclaimed pad can be claimed silently on that first HelloAck.
    let install_id = identity::load_or_create(&storage);
    if install_id.is_none() {
        warn!("Running with no install identity; pad ownership will not be recorded (§W3-1)");
    }

    let start_now = Instant::now();
    // The HE debug firmware's log lines, kept in a file (he_debug_log.rs)
    let he_debug_log = he_debug_log::HeDebugLog::new();
    let mut controller = RuntimeController::new(
        initial_config.clone(),
        initial_device,
        initial_counters,
        initial_layouts,
        storage_error,
        existing_ids,
        start_now,
    );

    controller.set_install_id(install_id.clone());

    // Seed the last-backup time from the directory so a restart reports what
    // is really there rather than "Never".
    match backup::backup_dir() {
        Ok(dir) => {
            controller.state.last_backup = backup::newest(&dir).map(backup::format_stamp);
            info!(
                "Automatic counter backups: {} (keeping the {} most recent, written {:?} after a session settles)",
                dir.display(),
                backup::KEEP,
                runtime::AUTO_BACKUP_DELAY
            );
        }
        Err(e) => warn!("Automatic counter backups are unavailable: {}", e),
    }

    // Tap rate statistics (issue #2): the configured period and its history
    if let Some(s) = storage.lock().as_ref() {
        let tap = &mut controller.state.tap.snapshot;
        match s.tap_history_days() {
            Ok(days) => tap.period_days = days,
            Err(e) => warn!("Cannot read the tap rate history period: {}", e),
        }
        match s.tap_history(tap.period_days, jiff::Timestamp::now()) {
            Ok(history) => tap.history = Some(history),
            Err(e) => warn!("Cannot read the tap rate history: {}", e),
        }
    }

    let daemon_state = Arc::new(Mutex::new(controller.state.clone()));
    let pending_ops = Arc::new(Mutex::new(PendingOperations::default()));

    // Launch and supervise tosu, then follow its WebSocket
    let tosu_log_path =
        opad_model::paths::tosu_log_path().context("Cannot resolve where to keep the tosu log")?;

    replay_tosu_log(&tosu_log_path, &log_hub);

    let lh = log_hub.clone();
    // tosu's offsets for the running osu!lazer, fetched for it when it
    // cannot download them itself (tosu_offsets)
    let (offsets_feed, offsets_worker, mut tosu_offsets_rx) = tosu_offsets::channel();
    let tosu_cb = Arc::new(move |line: &str| {
        let clean = line.trim();
        if !clean.is_empty() {
            lh.push(LogSource::Tosu, classify_tosu_line(clean), "tosu", clean);
            offsets_feed.line(clean);
        }
    });

    let tosu_supervisor = spawn_tosu_supervisor(
        initial_config.tosu_endpoint.clone(),
        tosu_log_path,
        Some(tosu_cb),
        tosu_choice::load(),
    );
    offsets_worker.spawn(tosu_supervisor.clone());
    let (tosu_manager, mut tosu_rx) = TosuManager::new(initial_config.tosu_endpoint.clone());
    let mut tosu_connected_rx = tosu_manager.subscribe_connected();
    let mut tosu_keys_rx = tosu_manager.subscribe_keys();
    tosu_manager.start();
    let mut osu_active_rx = osu_window::watch();

    // Start Device CDC manager
    let (device_manager, mut device_rx) = DeviceManager::new();
    let device_manager = Arc::new(device_manager);
    // Every runtime action reaches the pad through this one ordered queue
    let resend_data = Arc::new(AtomicBool::new(false));
    let device_cmd = device_actor::spawn(device_manager.clone(), resend_data.clone());

    // Stopping stops this tosu too (shutdown::release)
    let tosu_for_shutdown = tosu_supervisor.clone();

    // Updates: tosu (§U-1) and the app (§U-2). Idle-only, daily, and inert
    // until a signing key is compiled in (§U-0.3).
    let update_service =
        updater::spawn_update_worker(daemon_state.clone(), storage.clone(), tosu_supervisor);

    // Automatic firmware updates (§U-3): with the setting on, once the pad has
    // gone unused for firmware_update::AUTO_IDLE. The same install a person's
    // Update now runs, consent given by the setting. A failed version is not
    // tried again for a day.
    spawn_firmware_auto_updates(
        daemon_state.clone(),
        storage.clone(),
        device_manager.clone(),
        pending_ops.clone(),
        update_service.clone(),
    );

    // Spawn IPC request handling task
    spawn_ipc_server(
        ipc_listener,
        daemon_state.clone(),
        storage.clone(),
        device_manager.clone(),
        log_hub.clone(),
        pending_ops.clone(),
        update_service.clone(),
    );

    // Main Runtime Coordinator loop (§11: IDLE <-> PLAYING <-> COOLDOWN <-> SYNC)
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    // After a suspend (or any stall) the ticks missed are skipped, not fired
    // back to back; the clock-jump check below notices the gap itself
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last_db_retry = Instant::now();
    let mut last_instant = Instant::now();
    let mut last_system_time = std::time::SystemTime::now();
    // Syncs run in their own task (they can take ~10 s) and report back here
    let (sync_done_tx, mut sync_done_rx) =
        tokio::sync::mpsc::unbounded_channel::<Result<CounterState, String>>();
    let mut action_ctx = ActionContext {
        device_cmd: device_cmd.clone(),
        install_id,
        storage: storage.clone(),
        daemon_state: daemon_state.clone(),
        device_manager: device_manager.clone(),
        log_hub: log_hub.clone(),
        pending_ops: pending_ops.clone(),
        sync_gate: Arc::new(sync::SyncGate::default()),
        sync_done_tx,
        he_debug_log,
    };
    // SIGTERM, Ctrl+C or a closed console, or IpcRequest::Shutdown
    let stop = shutdown::requested();
    tokio::pin!(stop);

    loop {
        let mut event_opt = None;

        tokio::select! {
            // 0. Asked to stop: leave the loop and release everything below
            why = &mut stop => {
                info!("Stopping opad-daemon: {why}");
                break;
            }

            // 1. Device hardware events
            res = device_rx.recv() => {
                let dev_event = match res {
                    Ok(ev) => ev,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        // Whatever was skipped (a Connected, a Counters) is
                        // lost; ask the pad to announce itself again
                        warn!("Fell {} device events behind; re-handshaking with the pad", skipped);
                        device_manager.rehandshake();
                        continue;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        anyhow::bail!("The device event channel closed");
                    }
                };
                event_opt = device_events::runtime_event(dev_event);
            }

            // 2. Telemetry events from tosu
            Ok(telemetry) = tosu_rx.recv() => {
                event_opt = Some(RuntimeEvent::TosuTelemetry {
                    is_playing: telemetry.is_playing,
                    live_time_ms: telemetry.live_time_ms,
                    values: telemetry.values,
                    beatmap: telemetry.beatmap,
                    failed: telemetry.failed,
                    clock: telemetry.clock,
                    other_player: telemetry.other_player,
                    results_grade: telemetry.results_grade,
                });
            }

            // 2b. osu!'s key counters, for the tap rate (issue #2). A lag
            //     loses a few presses from one attempt's statistics, nothing
            //     more, so it is not worth resynchronising anything for.
            res = tosu_keys_rx.recv() => {
                match res {
                    Ok(keys) => event_opt = Some(RuntimeEvent::TosuKeys(keys)),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        warn!("Fell {} tosu key updates behind; the tap rate skips them", n);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {}
                }
            }

            // 3. tosu WebSocket connected / disconnected
            Ok(()) = tosu_connected_rx.changed() => {
                let connected = *tosu_connected_rx.borrow_and_update();
                info!("{}", if connected { "tosu connected" } else { "tosu disconnected" });
                event_opt = Some(RuntimeEvent::TosuConnectionChanged(connected));
            }

            // 3a. tosu has no offsets for this osu!lazer, or has them again
            Ok(()) = tosu_offsets_rx.changed() => {
                let missing = tosu_offsets_rx.borrow_and_update().clone();
                event_opt = Some(RuntimeEvent::TosuOffsetsMissing(missing));
            }

            // 3b. osu! came to the front / started, or went away: where the
            //     pad's volume swipes go
            Ok(()) = osu_active_rx.changed() => {
                let active = *osu_active_rx.borrow_and_update();
                info!("{}", if active { "osu! active: volume swipes go to osu!" } else { "osu! inactive: volume swipes set the system volume" });
                event_opt = Some(RuntimeEvent::OsuActiveChanged(active));
            }

            // 4. A background sync finished
            Some(res) = sync_done_rx.recv() => {
                event_opt = Some(RuntimeEvent::SyncCompleted(
                    res.map(|counters| (counters, jiff::Timestamp::now().to_string())),
                ));
            }

            // 5. Periodic tick
            _ = tick.tick() => {
                let now = Instant::now();

                // Periodic clock jump check
                let now_system = std::time::SystemTime::now();
                let elapsed_instant = now.saturating_duration_since(last_instant);
                let clock_jump = match now_system.duration_since(last_system_time) {
                    Ok(sys_elapsed) => sys_elapsed.abs_diff(elapsed_instant) > Duration::from_secs(2),
                    Err(_) => true,
                };
                last_instant = now;
                last_system_time = now_system;

                if clock_jump && {
                    let ds = daemon_state.lock();
                    ds.device_connected && ds.mode == RuntimeMode::Idle
                } {
                    let _ = device_cmd.send(DeviceCommand::TimeSync).await;
                }

                // A telemetry diff met a full device queue, or a message to
                // the pad was lost on the wire: resend everything, or the
                // song, stars, ... stay missing until they next change
                let lost = device_manager.take_lost_writes();
                if resend_data.swap(false, Ordering::SeqCst) || lost {
                    controller.data_sync.reset_sent();
                }

                // Retry opening SQLite every 60s if unavailable (§P2-12)
                if storage.lock().is_none() && last_db_retry.elapsed() >= Duration::from_secs(60) {
                    last_db_retry = Instant::now();
                    reopen_storage(&db_path, &storage, &daemon_state, &pending_ops, &mut controller, now);
                }

                event_opt = Some(RuntimeEvent::Tick(now));
            }
        }

        if let Some(event) = event_opt {
            let now = Instant::now();
            let actions = apply_event(&mut controller, &daemon_state, &pending_ops, event, now);

            for action in actions {
                execute_action(action, &mut action_ctx, &mut controller).await;
            }
        }
    }

    // Stopping: what waits to be saved, then the pad's port and tosu
    if let Some(RuntimeAction::SaveTapStats {
        attempts,
        period_days,
    }) = controller.flush_on_shutdown()
    {
        save_tap_stats(
            &storage,
            &daemon_state,
            &mut controller,
            attempts,
            period_days,
        );
    }
    shutdown::release(&tosu_for_shutdown, &device_manager).await;
    info!("opad-daemon stopped");
    Ok(())
}

/// What the database held when the daemon started, or the defaults of degraded
/// mode with the error that caused it
type StoredState = (
    Arc<Mutex<Option<Storage>>>,
    Option<String>,
    DeviceConfig,
    Option<opad_model::DeviceInfo>,
    CounterState,
    HashMap<Screen, Layout>,
    Vec<String>,
);

fn open_storage(db_path: &std::path::Path) -> StoredState {
    match Storage::open(db_path) {
        Ok(s) => {
            let cfg = s.load_config().unwrap_or_default();
            let latest = s.load_latest_device_state().unwrap_or(None);
            let mut layouts = HashMap::new();
            for screen in Screen::ALL {
                if let Ok(Some(json)) = s.load_layout(screen.to_wire()) {
                    match Layout::from_json(&json) {
                        Ok(layout) => {
                            layouts.insert(*screen, layout);
                        }
                        // A layout from a newer app, say: kept in the
                        // database, and said so rather than dropped silently
                        // (D8-04)
                        Err(e) => warn!("Custom layout for {screen:?} could not be read: {e}"),
                    }
                }
            }
            // The last pad's counters, until a pad connects. Not its
            // DeviceInfo: what it reports on connect (key count, protocol,
            // module) is not stored, so none is made up for it.
            let init_cnt = latest.map(|(_, counters)| counters).unwrap_or_default();
            let existing = s
                .list_device_states()
                .unwrap_or_default()
                .into_iter()
                .map(|(stored, _)| stored.device_id)
                .collect();
            info!("opad-daemon initialized, storage loaded successfully");
            (
                Arc::new(Mutex::new(Some(s))),
                None,
                cfg,
                None,
                init_cnt,
                layouts,
                existing,
            )
        }
        Err(e) => {
            let err_msg = format!("Database error ({}): {}", db_path.display(), e);
            error!(
                "Failed to open/migrate SQLite database: {}. Starting in degraded mode (§P2-12)",
                err_msg
            );
            (
                Arc::new(Mutex::new(None)),
                Some(err_msg),
                DeviceConfig::default(),
                None,
                CounterState::default(),
                HashMap::new(),
                Vec::new(),
            )
        }
    }
}

/// The end of the tosu log a previous run left, shown as log lines
fn replay_tosu_log(path: &std::path::Path, log_hub: &LogHub) {
    if path.is_file() {
        if let Ok(content) = read_tail(path, 64 * 1024) {
            let lines: Vec<&str> = content.lines().collect();
            let start = lines.len().saturating_sub(150);
            for line in &lines[start..] {
                let clean = opad_tosu::strip_ansi(line);
                let trimmed = clean.trim();
                if !trimmed.is_empty() {
                    log_hub.push(
                        LogSource::Tosu,
                        classify_tosu_line(trimmed),
                        "tosu",
                        trimmed,
                    );
                }
            }
        }
    }
}

fn spawn_firmware_auto_updates(
    daemon_state: Arc<Mutex<DaemonState>>,
    storage: Arc<Mutex<Option<Storage>>>,
    device_manager: Arc<DeviceManager>,
    pending_ops: Arc<Mutex<PendingOperations>>,
    update_service: UpdateService,
) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(60));
        loop {
            ticker.tick().await;
            let Some(manifest) = update_service.manifest() else {
                continue;
            };
            // The newer firmware with the setting on. A pad on the debug
            // firmware keeps it for one newer version and is put back on
            // the normal one at the second, setting or not.
            let Some(want) = firmware_update::unasked(
                &manifest,
                &daemon_state,
                &storage,
                updater::read_flag(&storage, updater::FIRMWARE_AUTO_KEY),
            ) else {
                continue;
            };
            let offer = firmware_update::offer(Some(&manifest), &daemon_state, true, true);
            let available = match want {
                firmware_update::Want::Update => offer.available.clone(),
                firmware_update::Want::Switch(_) => {
                    offer.debug.as_ref().and_then(|d| d.leave.clone())
                }
            };
            let (Some(available), true) = (available, offer.blockers.is_empty()) else {
                continue;
            };
            // Kept in storage: a restart does not retry a flash that
            // just failed (D3-06)
            if !updater::auto_install_due(
                updater::firmware_auto_failure(&storage).as_ref(),
                &available,
                updater::unix_now(),
            ) {
                continue;
            }
            // Someone is flashing the pad: not a failure to remember
            if daemon_state.lock().flash.is_some() {
                continue;
            }
            if !firmware_update::may_install_unasked(&daemon_state.lock()) {
                continue;
            }
            if let Some(reason) = firmware_update::auto_wait(&daemon_state.lock()) {
                debug!("Firmware {} waits: {}", available, reason);
                continue;
            }
            let from = offer.installed.clone().unwrap_or_default();
            info!(
                "The pad has gone unused: updating its firmware from {} to {}",
                from, available
            );
            let outcome = firmware_update::install(
                Some(&manifest),
                want,
                true,
                &daemon_state,
                &storage,
                &*device_manager,
                &pending_ops,
            )
            .await;
            let error = match outcome {
                Ok(firmware_update::FirmwareUpdateOutcome::Installed { .. }) => None,
                Ok(firmware_update::FirmwareUpdateOutcome::Refused { reasons }) => {
                    Some(reasons.join(" "))
                }
                Err(e) => Some(e.to_string()),
            };
            match &error {
                None => info!("Firmware {} installed", available),
                Some(e) => {
                    warn!("Automatic firmware update to {} failed: {}", available, e);
                    updater::remember_firmware_auto_failure(&storage, &available);
                }
            }
            updater::record_result(
                &storage,
                &update_service,
                "firmware",
                &from,
                &available,
                error,
            );
        }
    });
}

fn spawn_ipc_server(
    ipc_listener: opad_ipc::IpcListener,
    daemon_state: Arc<Mutex<DaemonState>>,
    storage: Arc<Mutex<Option<Storage>>>,
    device_manager: Arc<DeviceManager>,
    log_hub: LogHub,
    pending_ops: Arc<Mutex<PendingOperations>>,
    update_service: UpdateService,
) {
    tokio::spawn(async move {
        loop {
            match ipc_listener.accept().await {
                Ok(mut stream) => {
                    let daemon_state = daemon_state.clone();
                    let storage = storage.clone();
                    let device_manager = device_manager.clone();
                    let log_hub = log_hub.clone();
                    let pending_ops = pending_ops.clone();
                    let update_service = update_service.clone();

                    tokio::spawn(async move {
                        ipc_handlers::serve_connection(
                            &mut stream,
                            &daemon_state,
                            &storage,
                            &*device_manager,
                            &log_hub,
                            &pending_ops,
                            Some(&update_service),
                        )
                        .await;
                    });
                }
                Err(e) => {
                    warn!("IPC accept error: {}", e);
                }
            }
        }
    });
}

/// One attempt to open the database the daemon is running without (§P2-12)
fn reopen_storage(
    db_path: &std::path::Path,
    storage: &Arc<Mutex<Option<Storage>>>,
    daemon_state: &Arc<Mutex<DaemonState>>,
    pending_ops: &Arc<Mutex<PendingOperations>>,
    controller: &mut RuntimeController,
    now: Instant,
) {
    info!(
        "Retrying SQLite database connection at {}",
        db_path.display()
    );
    match Storage::open(db_path) {
        Ok(s) => {
            info!(
                "Successfully reconnected to SQLite database at {}",
                db_path.display()
            );
            let cfg = s.load_config().ok();
            let mut layouts = Vec::new();
            for screen in Screen::ALL {
                if let Ok(Some(json)) = s.load_layout(screen.to_wire()) {
                    if let Ok(l) = Layout::from_json(&json) {
                        layouts.push((*screen, l));
                    }
                }
            }
            let device_id = daemon_state
                .lock()
                .device_info
                .as_ref()
                .map(|i| i.device_id.clone());
            let stored_dev = if let Some(device_id) = &device_id {
                s.load_device_state(device_id).unwrap_or(None)
            } else {
                None
            };
            *storage.lock() = Some(s);
            let _ = apply_event(
                controller,
                daemon_state,
                pending_ops,
                RuntimeEvent::SqliteReconnected {
                    config: cfg,
                    layouts,
                    stored_device: stored_dev,
                },
                now,
            );
        }
        Err(e) => {
            warn!("SQLite database reconnection attempt failed: {}", e);
            let _ = apply_event(
                controller,
                daemon_state,
                pending_ops,
                RuntimeEvent::SqliteError(format!("Database error ({}): {}", db_path.display(), e)),
                now,
            );
        }
    }
}

/// Level of a tosu output line (ANSI already stripped), from its wording
fn classify_tosu_line(line: &str) -> opad_model::LogLevel {
    if line.contains("error") || line.contains("Error") {
        opad_model::LogLevel::Error
    } else if line.contains("warn") || line.contains("Warn") {
        opad_model::LogLevel::Warn
    } else {
        opad_model::LogLevel::Info
    }
}

/// The last `max` bytes of a file as text, from the first whole line in them:
/// a long log is not read whole just to keep its end (D8-03)
fn read_tail(path: &std::path::Path, max: u64) -> std::io::Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let start = len.saturating_sub(max);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    Ok(match (start > 0, text.find('\n')) {
        (true, Some(i)) => text[i + 1..].to_string(),
        _ => text,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn read_tail_keeps_only_whole_lines_from_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tosu.log");
        let text: String = (0..1000).map(|i| format!("line {i}\n")).collect();
        std::fs::write(&path, &text).unwrap();
        let tail = super::read_tail(&path, 100).unwrap();
        assert!(tail.len() <= 100 && tail.starts_with("line ") && tail.ends_with("line 999\n"));
        assert_eq!(super::read_tail(&path, 1 << 20).unwrap(), text);
    }

    use super::*;

    #[test]
    fn tosu_lines_are_classified_by_their_wording() {
        use opad_model::LogLevel;
        assert_eq!(
            classify_tosu_line("[tosu] Error: port in use"),
            LogLevel::Error
        );
        assert_eq!(classify_tosu_line("socket error"), LogLevel::Error);
        assert_eq!(classify_tosu_line("Warn: slow memory read"), LogLevel::Warn);
        assert_eq!(classify_tosu_line("Server started"), LogLevel::Info);
    }
}
