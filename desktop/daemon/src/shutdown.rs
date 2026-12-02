//! How the daemon stops: SIGTERM or SIGINT (systemd, a terminal), Ctrl+C or
//! a closed console on Windows, or `IpcRequest::Shutdown` (the app restarting
//! it after an update). Every way ends the same: the pad's port is let go
//! and the tosu the daemon runs is stopped before it exits, so no tosu is
//! left orphaned (D2-05, D5-04).

use std::sync::OnceLock;
use std::time::Duration;

use opad_device::DeviceManager;
use opad_tosu::TosuSupervisor;
use tokio::sync::Notify;
use tracing::warn;

/// How long the pad's port may take to close
const PORT_RELEASE: Duration = Duration::from_secs(2);

fn asked() -> &'static Notify {
    static ASKED: OnceLock<Notify> = OnceLock::new();
    ASKED.get_or_init(Notify::new)
}

/// Tells the main loop to stop (`IpcRequest::Shutdown`)
pub fn request() {
    asked().notify_one();
}

/// Resolves when the daemon is to stop, with why
pub async fn requested() -> &'static str {
    tokio::select! {
        _ = asked().notified() => "asked to exit over IPC",
        why = signal() => why,
    }
}

#[cfg(unix)]
async fn signal() -> &'static str {
    use tokio::signal::unix::{signal, SignalKind};
    match (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
    ) {
        (Ok(mut term), Ok(mut int)) => tokio::select! {
            _ = term.recv() => "SIGTERM",
            _ = int.recv() => "SIGINT",
        },
        (Err(e), _) | (_, Err(e)) => {
            warn!("Cannot listen for stop signals ({e}); only IPC can stop the daemon cleanly");
            std::future::pending().await
        }
    }
}

#[cfg(windows)]
async fn signal() -> &'static str {
    use tokio::signal::windows::{ctrl_c, ctrl_close};
    match (ctrl_c(), ctrl_close()) {
        (Ok(mut c), Ok(mut close)) => tokio::select! {
            _ = c.recv() => "Ctrl+C",
            _ = close.recv() => "console closed",
        },
        (Err(e), _) | (_, Err(e)) => {
            warn!("Cannot listen for stop signals ({e}); only IPC can stop the daemon cleanly");
            std::future::pending().await
        }
    }
}

/// Lets go of the pad's port, then stops tosu: killed and reaped, and not
/// started again
pub async fn release(tosu: &TosuSupervisor, device: &DeviceManager) {
    if !device.pause_and_release(PORT_RELEASE).await {
        warn!(
            "The pad's port was still open {:?} after asking to close it",
            PORT_RELEASE
        );
    }
    tosu.pause().await;
}
