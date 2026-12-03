//! Starting and restarting OPad's programs: the daemon, tosu, and this app
//! after an update

use crate::*;

/// A binary installed next to this one. `EXE_SUFFIX` matters: the sibling is
/// `opadctl.exe` on Windows, and without it the lookup always misses.
pub(crate) fn find_sibling_executable(stem: &str) -> std::path::PathBuf {
    let name = format!("{}{}", stem, std::env::consts::EXE_SUFFIX);
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join(&name);
            if candidate.exists() {
                return candidate;
            }
        }
    }
    std::path::PathBuf::from(name)
}

/// `(this client's version, the daemon's)` from a handshake the daemon refused
/// because they differ. The text is this app's own `IpcError::VersionMismatch`
/// (opad-ipc, from the answer's `daemon_version`), or, from a daemon of the
/// release before that field, its own `reason` in the same words
/// (opad-daemon ipc_handlers/connection.rs).
pub(crate) fn version_mismatch(error: &str) -> Option<(String, String)> {
    let rest = error.split("Version mismatch: this client is ").nth(1)?;
    let (client, rest) = rest.split_once(" but the running daemon is ")?;
    let daemon = rest
        .split_whitespace()
        .next()?
        .trim_end_matches('.')
        .to_string();
    Some((client.to_string(), daemon))
}

/// Starts this GUI again from its file on disk, which an update replaced,
/// and ends this one. With the window hidden it comes back to the tray.
/// Left by Restart OPad, so the copy that starts next opens its window
pub(crate) fn restart_marker_path() -> Option<std::path::PathBuf> {
    opad_model::paths::state_dir()
        .ok()
        .map(|d| d.join("show-after-restart"))
}

pub(crate) fn leave_restart_marker() {
    if let Some(path) = restart_marker_path() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&path, b"") {
            tracing::warn!("Could not write {}: {e}", path.display());
        }
    }
}

/// Removes the marker. True if it was left in the last few minutes: an old
/// one (a restart that never came) does not open the window at login
pub(crate) fn take_restart_marker() -> bool {
    restart_marker_path().is_some_and(|path| take_restart_marker_at(&path))
}

pub(crate) fn take_restart_marker_at(path: &std::path::Path) -> bool {
    let fresh = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < Duration::from_secs(5 * 60));
    let _ = std::fs::remove_file(path);
    fresh
}

/// Starts this GUI again and exits. With the window open it comes back with
/// its window; without one it starts in the tray (D4-13).
pub(crate) fn restart_gui(window_open: bool) {
    let exe = std::env::var_os("APPIMAGE")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_exe().ok());
    let Some(exe) = exe else {
        return;
    };
    let args = restart_args(std::env::args_os().skip(1).collect(), window_open);
    match std::process::Command::new(&exe).args(&args).spawn() {
        Ok(_) => std::process::exit(0),
        Err(e) => tracing::warn!("Could not restart the GUI ({}): {}", exe.display(), e),
    }
}

/// This run's arguments for the next one, with `--tray` only when no window
/// is open
pub(crate) fn restart_args(
    mut args: Vec<std::ffi::OsString>,
    window_open: bool,
) -> Vec<std::ffi::OsString> {
    args.retain(|a| a != "--tray");
    if !window_open {
        args.push("--tray".into());
    }
    args
}

/// How long a restart waits for the daemon it asked to exit: it lets go of
/// the pad (2 s at most) and stops tosu (10 s at most) first
pub(crate) const DAEMON_EXIT_WAIT: Duration = Duration::from_secs(15);

/// Whether a daemon asked to exit still has to be killed, or why it is left
/// running
pub(crate) fn kill_needed(outcome: opad_ipc::ShutdownOutcome) -> Result<bool, String> {
    match outcome {
        opad_ipc::ShutdownOutcome::Stopped => Ok(false),
        opad_ipc::ShutdownOutcome::NotAnswered => Ok(true),
        opad_ipc::ShutdownOutcome::Refused(reason) => {
            Err(format!("opad-daemon was not restarted: {reason}"))
        }
    }
}

/// Restarts the daemon as the binary on disk. It is asked to exit over IPC
/// first, so it saves what waits, lets go of the pad and stops tosu, and is
/// killed only if it did not take that request (D5-04).
pub(crate) async fn restart_daemon_process() -> Result<(), String> {
    let exe = find_daemon_executable();
    let kill = if platform::restarts_daemon_itself() {
        false
    } else {
        kill_needed(opad_ipc::request_shutdown(DAEMON_EXIT_WAIT).await)?
    };
    tokio::task::spawn_blocking(move || platform::restart_daemon(&exe, kill))
        .await
        .map_err(|e| format!("Failed to restart opad-daemon: {}", e))??;
    Ok(())
}

pub(crate) fn find_daemon_executable() -> std::path::PathBuf {
    find_sibling_executable("opad-daemon")
}

pub(crate) async fn start_daemon_process() -> Result<(), String> {
    let exe = find_daemon_executable();
    tokio::task::spawn_blocking(move || platform::start_daemon(&exe))
        .await
        .map_err(|e| format!("Failed to start opad-daemon: {}", e))??;
    tokio::time::sleep(Duration::from_millis(300)).await;
    Ok(())
}

pub(crate) async fn start_tosu_process(
    override_path: Option<std::path::PathBuf>,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || opad_tosu::launch_tosu_process(override_path.as_deref()))
        .await
        .map_err(|e| format!("Failed to run tosu spawn task: {}", e))?
}

/// Opens `url` in the default browser, without waiting for it
pub(crate) fn open_in_browser(url: &str) {
    #[cfg(windows)]
    let spawned = std::process::Command::new("explorer").arg(url).spawn();
    #[cfg(not(windows))]
    let spawned = std::process::Command::new("xdg-open").arg(url).spawn();
    if let Err(e) = spawned {
        tracing::warn!("Could not open {}: {}", url, e);
    }
}

impl App {
    /// Starting the daemon and tosu, restarting for an update, and what starts them at login
    pub(crate) fn update_daemon(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::StartDaemon => {
                self.notify(Tone::Info, "Starting the OPad service…");
                self.log_event(
                    LogSource::Program,
                    LogLevel::Info,
                    "gui",
                    "Launching opad-daemon process",
                );
                return Task::perform(start_daemon_process(), Message::DaemonStarted);
            }
            Message::RestartForUpdate => {
                self.notify(Tone::Info, "Restarting OPad…");
                self.log_event(
                    LogSource::Program,
                    LogLevel::Info,
                    "gui",
                    "Restarting OPad to run the installed update",
                );
                leave_restart_marker();
                // The daemon that starts is the new version. On Linux this
                // app then sees the versions differ and restarts itself; on
                // Windows the new daemon runs the waiting installer, which
                // stops this app and starts the new one
                self.link.allow_version_fix();
                return Task::perform(restart_daemon_process(), Message::DaemonStarted);
            }
            Message::DaemonStarted(res) => match res {
                Ok(()) => {
                    self.log_event(
                        LogSource::Program,
                        LogLevel::Info,
                        "gui",
                        "opad-daemon launched successfully",
                    );
                    return self.poll();
                }
                Err(e) => {
                    self.fail(
                        "The OPad service did not start. Try again, or restart your computer.",
                        &e,
                    );
                    self.log_event(
                        LogSource::Program,
                        LogLevel::Error,
                        "gui",
                        format!("Failed to start daemon: {}", e),
                    );
                }
            },
            Message::InstallUdevRule =>
            {
                #[cfg(target_os = "linux")]
                if let Some(appimage) = self.appimage_udev.clone() {
                    return Task::perform(
                        async move {
                            tokio::task::spawn_blocking(move || {
                                platform_linux::install_udev_rule_from_appimage(&appimage)
                            })
                            .await
                            .map_err(|e| e.to_string())?
                        },
                        Message::UdevRuleInstalled,
                    );
                }
            }
            Message::UdevRuleInstalled(res) => match res {
                Ok(()) => {
                    self.appimage_udev = None;
                    self.notify(
                        Tone::Good,
                        "Permissions installed. Unplug the pad and plug it back in if it is not found.",
                    );
                }
                Err(e) => self.fail("The permissions were not installed.", e),
            },
            Message::StartTosu => {
                self.notify(Tone::Info, "Starting tosu…");
                self.log_event(
                    LogSource::Program,
                    LogLevel::Info,
                    "gui",
                    "Launching tosu process",
                );
                let custom = self.tosu_source.as_ref().and_then(|s| s.custom.clone());
                return Task::perform(start_tosu_process(custom), Message::TosuStarted);
            }
            Message::TosuStarted(res) => match res {
                Ok(()) => {
                    self.notify(Tone::Good, "tosu started. Open osu! to connect.");
                    self.log_event(
                        LogSource::Program,
                        LogLevel::Info,
                        "gui",
                        "tosu launched successfully",
                    );
                    return self.poll();
                }
                Err(e) => {
                    self.fail("tosu did not start.", &e);
                    self.log_event(
                        LogSource::Program,
                        LogLevel::Error,
                        "gui",
                        format!("Failed to start tosu: {}", e),
                    );
                }
            },
            Message::InstallSystemdService => {
                let bin = find_daemon_executable();
                return Task::perform(
                    async move { platform::install_daemon_autostart(&bin) },
                    Message::SystemdServiceInstalled,
                );
            }
            Message::SystemdServiceInstalled(res) => match res {
                Ok(()) => {
                    #[cfg(windows)]
                    {
                        self.notify(Tone::Good, "The OPad service now starts when you sign in.");
                    }
                    #[cfg(not(windows))]
                    {
                        self.notify(Tone::Good, "The OPad service now starts with your session.");
                    }
                    return self.poll();
                }
                Err(e) => {
                    self.fail("The OPad service could not be set to start at login.", e);
                }
            },
            _ => {}
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_restart_marker_opens_the_window_once_and_only_while_fresh() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("show-after-restart");
        assert!(!take_restart_marker_at(&path), "no marker, no window");

        std::fs::write(&path, b"").unwrap();
        assert!(take_restart_marker_at(&path));
        assert!(!path.exists(), "taken once");
        assert!(!take_restart_marker_at(&path));

        std::fs::write(&path, b"").unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(10 * 60);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert!(!take_restart_marker_at(&path), "a restart that never came");
        assert!(!path.exists());
    }

    /// The restart asks the daemon to exit first: killing is only for one
    /// that did not take the request, and a refusal is reported (D5-04)
    #[test]
    fn a_daemon_is_killed_only_when_it_did_not_take_the_exit_request() {
        use opad_ipc::ShutdownOutcome;
        assert_eq!(kill_needed(ShutdownOutcome::Stopped), Ok(false));
        assert_eq!(kill_needed(ShutdownOutcome::NotAnswered), Ok(true));
        let refused = kill_needed(ShutdownOutcome::Refused("flashing".into()));
        assert!(refused.is_err_and(|e| e.contains("flashing")));
    }

    /// Restarting for a version fix keeps the window the person had open,
    /// and keeps a window-less copy in the tray (D4-13)
    #[test]
    fn a_restart_starts_in_the_tray_only_without_a_window() {
        let args = |v: &[&str]| v.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
        assert_eq!(
            restart_args(args(&["--page", "keys"]), false),
            args(&["--page", "keys", "--tray"])
        );
        assert_eq!(restart_args(args(&["--tray"]), false), args(&["--tray"]));
        assert_eq!(
            restart_args(args(&["--tray", "--page", "keys"]), true),
            args(&["--page", "keys"])
        );
    }

    #[test]
    fn the_daemons_refusal_names_both_versions() {
        let e = "daemon unreachable: Protocol error: Handshake rejected (daemon protocol v1, \
                 client v1): Version mismatch: this client is 1.0.0-rc.7 but the running \
                 daemon is 1.0.0-rc.6. The app was updated; restart opad-daemon to finish.";
        let (gui, daemon) = version_mismatch(e).unwrap();
        assert_eq!(
            (gui.as_str(), daemon.as_str()),
            ("1.0.0-rc.7", "1.0.0-rc.6")
        );
        assert!(
            opad_update::version::is_newer(&gui, &daemon),
            "the GUI restarts the daemon"
        );
        assert_eq!(
            version_mismatch("daemon unreachable: connection refused"),
            None
        );
    }

    /// The typed error, as `ipc::request` shows it
    #[test]
    fn the_typed_refusal_names_both_versions() {
        let e = format!(
            "daemon unreachable: {}",
            opad_ipc::IpcError::VersionMismatch {
                client: "1.0.0-rc.9".into(),
                daemon: "1.0.0-rc.8".into(),
            }
        );
        assert_eq!(
            version_mismatch(&e),
            Some(("1.0.0-rc.9".to_string(), "1.0.0-rc.8".to_string()))
        );
    }
}
