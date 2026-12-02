//! How the daemon stops (D2-05, D5-04, E9): asked over IPC or by a signal,
//! it lets go of the pad and stops the tosu it runs before exiting.

use std::sync::Arc;
use std::time::Duration;

use opad_daemon::log_hub::LogHub;
use opad_daemon::runtime::{PendingOperations, RuntimeAction, RuntimeController};
use opad_ipc::{IpcRequest, IpcResponse};
use opad_model::{CounterState, DeviceConfig, RuntimeMode};
use opad_storage::Storage;
use parking_lot::Mutex;

fn controller() -> RuntimeController {
    RuntimeController::new(
        DeviceConfig::default(),
        None,
        CounterState::default(),
        Default::default(),
        None,
        Vec::new(),
        std::time::Instant::now(),
    )
}

/// The stop request is taken before any handshake (the app restarting a
/// daemon of another version) and answered before the daemon goes; the
/// main loop then hears it
#[tokio::test]
async fn shutdown_is_taken_before_a_handshake_and_reaches_the_main_loop() {
    let (device, _) = opad_device::DeviceManager::new_dummy();
    let (mut client, mut server) = tokio::io::duplex(64 * 1024);
    let state = Arc::new(Mutex::new(controller().state.clone()));
    let served = tokio::spawn(async move {
        opad_daemon::ipc_handlers::serve_connection(
            &mut server,
            &state,
            &Arc::new(Mutex::new(Some(Storage::open_in_memory().unwrap()))),
            &device,
            &LogHub::new(),
            &Arc::new(Mutex::new(PendingOperations::default())),
            None,
        )
        .await;
    });
    let resp = opad_ipc::send_request(&mut client, &IpcRequest::Shutdown)
        .await
        .unwrap();
    assert!(matches!(resp, IpcResponse::ShuttingDown), "{resp:?}");
    let why = tokio::time::timeout(Duration::from_secs(2), opad_daemon::shutdown::requested())
        .await
        .expect("the main loop was told");
    assert!(why.contains("IPC"), "{why}");
    drop(client);
    served.await.unwrap();
}

/// Not while the pad is being flashed: stopping then could leave the flash
/// half done, so the app is told why and leaves the daemon running
#[tokio::test]
async fn shutdown_is_refused_during_a_flash() {
    let (device, _) = opad_device::DeviceManager::new_dummy();
    let mut st = controller().state.clone();
    st.flash = Some(opad_daemon::runtime::FlashHolder::Client);
    let state = Arc::new(Mutex::new(st));
    let resp = opad_daemon::ipc_handlers::handle_ipc_request(
        IpcRequest::Shutdown,
        &state,
        &Arc::new(Mutex::new(None)),
        &device,
        &LogHub::new(),
        &Arc::new(Mutex::new(PendingOperations::default())),
        None,
    )
    .await;
    assert!(
        matches!(resp, IpcResponse::OperationRejected { .. }),
        "{resp:?}"
    );
}

/// Stopping kills and reaps the tosu the daemon runs (a stand-in script in
/// a temp dir), so none is left orphaned holding tosu's port
#[cfg(target_os = "linux")]
#[tokio::test]
async fn stopping_leaves_no_tosu_running() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("tosu.pid");
    let bin = dir.path().join("tosu");
    std::fs::write(
        &bin,
        format!(
            "#!/bin/sh\necho $$ > '{}'\nexec sleep 600\n",
            pid_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    let found = bin.clone();
    // Port 1: nothing listens there, so the supervisor launches its own
    let tosu = opad_tosu::spawn_supervisor_with(
        "127.0.0.1:1".to_string(),
        move || Some(found.clone()),
        |bin| tokio::process::Command::new(bin).kill_on_drop(true).spawn(),
    );
    let pid = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(pid) = std::fs::read_to_string(&pid_file)
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
            {
                return pid;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the stand-in tosu started");
    let alive = |pid: u32| std::path::Path::new(&format!("/proc/{pid}")).exists();
    assert!(alive(pid));

    let (device, _) = opad_device::DeviceManager::new_dummy();
    opad_daemon::shutdown::release(&tosu, &device).await;
    assert!(!alive(pid), "tosu outlived the daemon's stop");
    // And it is not started again
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!alive(pid));
}

/// Ended attempts still waiting to be saved are saved when the daemon stops
/// in IDLE, and never during a map (P1-3)
#[test]
fn stopping_saves_what_waits_only_in_idle() {
    let mut c = controller();
    c.state.tap.period_unsaved = true;
    c.state.mode = RuntimeMode::Playing;
    assert!(c.flush_on_shutdown().is_none());
    c.state.mode = RuntimeMode::Idle;
    assert!(matches!(
        c.flush_on_shutdown(),
        Some(RuntimeAction::SaveTapStats {
            period_days: Some(_),
            ..
        })
    ));
    assert!(c.flush_on_shutdown().is_none(), "saved once");
}
