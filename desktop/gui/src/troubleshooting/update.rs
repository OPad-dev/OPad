//! What the Troubleshooting page's messages do

use super::*;
use crate::notices::pad_action_failure;
use crate::{diagnostics, ipc, keys, Tone};
use iced::Task;
use opad_ipc::{IpcRequest, IpcResponse};
use opad_model::DeviceConfig;

impl App {
    /// The Troubleshooting page: tabs, the key test, ping, board and magnet tests, restart, the report
    pub(crate) fn update_troubleshooting(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Diagnostics(msg) => match msg {
                diagnostics::DiagnosticsMessage::SelectTab(tab) => {
                    self.diagnostics.active_tab = tab;
                    self.start_log_watch();
                    return self.poll();
                }
                diagnostics::DiagnosticsMessage::ToggleSound(s) => {
                    self.diagnostics.sound_enabled = s;
                }
                diagnostics::DiagnosticsMessage::ResetInputTester => {
                    self.diagnostics.reset_input_tester();
                }
                diagnostics::DiagnosticsMessage::KeyEvent {
                    key_idx,
                    is_down,
                    at,
                } => {
                    self.diagnostics.handle_key_event_at(key_idx, is_down, at);
                }
                diagnostics::DiagnosticsMessage::He(event) => {
                    self.diagnostics.handle_he_event(event);
                }
                diagnostics::DiagnosticsMessage::PingDaemon => {
                    self.diagnostics.ping_in_progress = true;
                    let start = std::time::Instant::now();
                    return Task::perform(
                        async move {
                            match ipc::request(IpcRequest::GetStatus).await {
                                Ok(_) => Ok(start.elapsed()),
                                Err(e) => Err(e.to_string()),
                            }
                        },
                        |res| Message::Diagnostics(diagnostics::DiagnosticsMessage::PingDone(res)),
                    );
                }
                diagnostics::DiagnosticsMessage::RunBoardTest => {
                    self.diagnostics.board_test_running = true;
                    return Task::perform(
                        async {
                            match ipc::request(IpcRequest::RunBoardTest).await {
                                Ok(IpcResponse::BoardTest(report)) => Ok(report),
                                other => Err(pad_action_failure("Board test", other)),
                            }
                        },
                        |res| {
                            Message::Diagnostics(diagnostics::DiagnosticsMessage::BoardTestDone(
                                res,
                            ))
                        },
                    );
                }
                diagnostics::DiagnosticsMessage::RestartPad => {
                    self.diagnostics.restart_running = true;
                    return Task::perform(
                        async {
                            match ipc::request(IpcRequest::RestartPad).await {
                                Ok(IpcResponse::PadRestarting) => Ok(()),
                                other => Err(pad_action_failure("Restart pad", other)),
                            }
                        },
                        |res| {
                            Message::Diagnostics(diagnostics::DiagnosticsMessage::RestartDone(res))
                        },
                    );
                }
                diagnostics::DiagnosticsMessage::RestartDone(res) => {
                    self.diagnostics.restart_running = false;
                    self.diagnostics.restart = Some(res);
                }
                diagnostics::DiagnosticsMessage::BoardTestDone(res) => {
                    self.diagnostics.board_test_running = false;
                    self.diagnostics.board_test = Some(res);
                }
                diagnostics::DiagnosticsMessage::StartMagnetTest => {
                    self.diagnostics.magnet = Some(opad_model::board_test::MagnetTest::new());
                    self.diagnostics.magnet_running = true;
                    self.diagnostics.magnet_last = None;
                    self.diagnostics.magnet_error = None;
                    return magnet_tick();
                }
                diagnostics::DiagnosticsMessage::StopMagnetTest => {
                    self.diagnostics.magnet_running = false;
                }
                diagnostics::DiagnosticsMessage::MagnetTick(res) => match res {
                    Ok(report) => {
                        if let Some(test) = self.diagnostics.magnet.as_mut() {
                            test.update(&report);
                            if test.done() {
                                self.diagnostics.magnet_running = false;
                            }
                        }
                        self.diagnostics.magnet_last = Some(report);
                        if self.diagnostics.magnet_running {
                            return magnet_tick();
                        }
                    }
                    Err(e) => {
                        self.diagnostics.magnet_running = false;
                        self.diagnostics.magnet_error = Some(e);
                    }
                },
                diagnostics::DiagnosticsMessage::UseCarrierKeyPins => {
                    // Sent as it is, leaving the Keys draft alone: the next
                    // status brings the pad's new pins into the form (D4-12)
                    let config = DeviceConfig {
                        key1_gpio: opad_model::board_test::CARRIER_KEY1_GPIO,
                        key2_gpio: opad_model::board_test::CARRIER_KEY2_GPIO,
                        ..self.config.clone()
                    };
                    self.diagnostics.board_test_running = true;
                    return Task::perform(
                        async move {
                            match ipc::request(IpcRequest::UpdateConfig(config)).await {
                                Ok(IpcResponse::ConfigUpdated { .. }) => {}
                                Ok(IpcResponse::Error(e)) | Err(e) => {
                                    return Err(format!("Could not set the key pins: {e}"))
                                }
                                Ok(other) => {
                                    return Err(format!("Unexpected response: {:?}", other))
                                }
                            }
                            // The pad moves the pins once both keys are released
                            tokio::time::sleep(Duration::from_millis(300)).await;
                            match ipc::request(IpcRequest::RunBoardTest).await {
                                Ok(IpcResponse::BoardTest(report)) => Ok(report),
                                Ok(IpcResponse::Error(e)) | Err(e) => Err(e),
                                Ok(other) => Err(format!("Unexpected response: {:?}", other)),
                            }
                        },
                        |res| {
                            Message::Diagnostics(diagnostics::DiagnosticsMessage::BoardTestDone(
                                res,
                            ))
                        },
                    );
                }
                diagnostics::DiagnosticsMessage::PingDone(res) => {
                    self.diagnostics.ping_in_progress = false;
                    match res {
                        Ok(dur) => {
                            self.diagnostics.last_ping_ms = Some(dur.as_secs_f64() * 1000.0);
                        }
                        Err(e) => {
                            self.diagnostics.last_ping_ms = None;
                            self.fail("The OPad service did not answer.", e);
                        }
                    }
                }
            },
            Message::DiagnosticsKeyEvent { key, is_down } => {
                // What the pad sends, not the Keys page's unsaved letters
                // (D4-12); keys::key_count leaves out Key 3 on a two-key pad
                let bound =
                    diagnostics::watched_keys(self.saved_key_usages(), keys::key_count(self));
                if let Some(usage) = diagnostics::iced_key_usage(&key) {
                    for (k, bound) in (1u8..).zip(bound) {
                        if bound != 0 && bound == usage {
                            self.diagnostics.handle_key_event(k, is_down);
                        }
                    }
                }
            }
            Message::CopyDiagnosticBundle => {
                let summary = diagnostics::report_summary(self).text();
                self.notify(Tone::Good, "Summary copied.");
                return iced::clipboard::write(summary);
            }
            Message::SaveDiagnosticBundle => {
                let bundle = diagnostics::generate_diagnostic_bundle(self, &self.diagnostics);
                return Task::perform(
                    save_diagnostic_dialog(bundle, diagnostics::report_summary(self)),
                    Message::DiagnosticBundleSaved,
                );
            }
            Message::OpenBugForm => {
                crate::daemon::open_in_browser(&diagnostics::report_summary(self).issue_url());
            }
            Message::DiagnosticBundleSaved(res) => match res {
                Ok(path) => self.notify(Tone::Good, format!("Report saved to {path}")),
                Err(e) if e.is_empty() => {}
                Err(e) => self.fail("The report could not be saved.", e),
            },
            _ => {}
        }
        Task::none()
    }
}

/// One step of the PCB tab's magnet test: a board test, a short pause so the
/// pad's protocol task is not kept busy, then its report
pub(super) fn magnet_tick() -> Task<Message> {
    Task::perform(
        async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            match ipc::request(IpcRequest::RunBoardTest).await {
                Ok(IpcResponse::BoardTest(report)) => Ok(report),
                Ok(IpcResponse::Error(e)) | Err(e) => Err(e),
                Ok(other) => Err(format!("Unexpected response: {:?}", other)),
            }
        },
        |res| Message::Diagnostics(diagnostics::DiagnosticsMessage::MagnetTick(res)),
    )
}

/// Saves the report archive (report.rs): the report, its summary and what
/// the daemon kept of the debug firmware's log
pub(super) async fn save_diagnostic_dialog(
    content: String,
    summary: crate::report::Summary,
) -> Result<String, String> {
    let filename = format!(
        "opad-report-{}.zip",
        jiff::ZonedDateTime::now().strftime("%Y%m%d-%H%M%S")
    );
    let file = rfd::AsyncFileDialog::new()
        .set_file_name(filename)
        .add_filter("OPad report", &["zip"])
        .save_file()
        .await
        .ok_or_else(String::new)?;
    let path = file.path().to_path_buf();
    // Up to 40 MB of log to read and deflate: off the interface's thread
    tokio::task::spawn_blocking(move || {
        let log = opad_model::paths::data_dir()
            .ok()
            .and_then(|dir| crate::report::debug_log(&dir, crate::report::DEBUG_LOG_MAX));
        let archive = crate::report::archive(&content, &summary, log.as_deref());
        std::fs::write(&path, archive).map_err(|e| format!("Save failed: {}", e))?;
        Ok(path.display().to_string())
    })
    .await
    .map_err(|e| format!("Save failed: {}", e))?
}
