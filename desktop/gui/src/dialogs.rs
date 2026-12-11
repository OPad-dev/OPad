//! The one dialog the window can show at a time (D4-10, D4-31)

use crate::*;
use iced::widget::{column, row};
use opad_ipc::CurrentBackupState;
use opad_model::JsonBackup;

/// What waits on the answer to "Save your changes?"
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leave {
    To(Target),
    Quit,
}

#[derive(Debug, Clone)]
pub struct ImportModalState {
    pub current: Option<CurrentBackupState>,
    pub incoming: JsonBackup,
    pub device_id_matches: bool,
    pub is_counter_rollback: bool,
    pub warnings: Vec<String>,
    pub rollback_confirmed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryAction {
    RestoreDeviceFromPc,
    ImportPcFromDevice,
}

#[derive(Debug, Clone)]
pub enum FirmwareModalState {
    Consent {
        consent_text: String,
        from_version: String,
        to_version: String,
        job: FirmwareJob,
    },
    Flashing {
        from_version: String,
        to_version: String,
    },
    Success {
        from: String,
        to: String,
        firmware_version: String,
        running_partition: Option<String>,
    },
    Failed {
        error: String,
    },
}

/// Which image the firmware modal is about to flash
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirmwareJob {
    /// The newer firmware
    Update,
    /// The debug build of the published firmware (Troubleshooting, Report)
    Debug,
    /// The normal firmware, from a pad on the debug build
    Normal,
}

impl FirmwareJob {
    fn request(self) -> IpcRequest {
        match self {
            FirmwareJob::Update => IpcRequest::InstallFirmwareUpdate { confirm: true },
            FirmwareJob::Debug => IpcRequest::SwitchFirmwareBuild {
                debug: true,
                confirm: true,
            },
            FirmwareJob::Normal => IpcRequest::SwitchFirmwareBuild {
                debug: false,
                confirm: true,
            },
        }
    }

    fn title(self) -> &'static str {
        match self {
            FirmwareJob::Update => "Update the pad's firmware?",
            FirmwareJob::Debug => "Install the debug firmware?",
            FirmwareJob::Normal => "Go back to the normal firmware?",
        }
    }

    /// The button that starts the flash
    fn confirm(self) -> &'static str {
        match self {
            FirmwareJob::Update => "Update the pad",
            FirmwareJob::Debug => "Install debug firmware",
            FirmwareJob::Normal => "Back to normal firmware",
        }
    }
}

/// A dialog over the page. There is one slot, so two can never be up at
/// once and one can never hide behind another.
#[derive(Debug, Clone)]
pub enum Modal {
    /// "Save your changes?" before leaving Keys or Screen, or quitting
    Leave(Leave),
    /// Reset the lifetime counters; what has been typed to confirm
    Reset(String),
    Import(Box<ImportModalState>),
    Recovery(RecoveryAction),
    Firmware(FirmwareModalState),
}

impl Modal {
    /// Whether `next` may take the place of this dialog. A question the
    /// person asks for (a prompt, a late answer) waits for the slot to be
    /// free; "Save your changes?" answers a quit or a page change and covers
    /// a plain question, but never a firmware update under way or its result.
    fn yields_to(&self, next: &Modal) -> bool {
        match (self, next) {
            (Modal::Firmware(FirmwareModalState::Consent { .. }), Modal::Leave(_)) => true,
            (Modal::Firmware(_), _) => false,
            (_, Modal::Leave(_)) => true,
            _ => false,
        }
    }
}

/// Put `next` in the dialog slot if it is free or `next` may cover what is
/// there. `false`: the slot is unchanged and `next` was dropped.
pub fn open(slot: &mut Option<Modal>, next: Modal) -> bool {
    if slot.as_ref().is_some_and(|open| !open.yields_to(&next)) {
        return false;
    }
    *slot = Some(next);
    true
}

/// Help for a pad whose update failed, in the browser
pub(crate) const RECOVERY_HELP_URL: &str =
    "https://github.com/OPad-dev/OPad/blob/main/docs/recovery.md";

/// The sentence the failed firmware update dialog shows, and the raw answer
/// for Logs. A refusal is the daemon's own sentence (a map is running, the
/// port is busy); anything else is a fault whose detail helps only in Logs.
pub(crate) fn firmware_failure(result: Result<IpcResponse, String>) -> (String, Option<String>) {
    match result {
        Ok(IpcResponse::OperationRejected { reason }) => {
            (format!("The update did not start: {reason}"), None)
        }
        Err(e) => (
            "OPad's service did not answer. Try again in a moment.".to_string(),
            Some(format!("Firmware update: {e}")),
        ),
        Ok(IpcResponse::Error(e)) => (
            "The pad could not be updated. Unplug it, plug it back in and try again.".to_string(),
            Some(format!("Firmware update: {e}")),
        ),
        Ok(other) => (
            "The pad could not be updated. Unplug it, plug it back in and try again.".to_string(),
            Some(format!("Firmware update, unexpected answer: {other:?}")),
        ),
    }
}

pub(crate) async fn export_backup_dialog(backup: JsonBackup) -> Result<String, String> {
    let filename = format!(
        "opad-backup-{}.json",
        jiff::ZonedDateTime::now().strftime("%Y%m%d")
    );
    let file = rfd::AsyncFileDialog::new()
        .set_file_name(filename)
        .add_filter("JSON Backup", &["json"])
        .save_file()
        .await
        .ok_or_else(String::new)?;
    let pretty = serde_json::to_string_pretty(&backup).map_err(|e| e.to_string())?;
    std::fs::write(file.path(), pretty).map_err(|e| format!("Export failed: {}", e))?;
    Ok(file.path().display().to_string())
}

pub(crate) async fn pick_backup_dialog() -> Result<JsonBackup, String> {
    let file = rfd::AsyncFileDialog::new()
        .add_filter("JSON Backup", &["json"])
        .pick_file()
        .await
        .ok_or_else(String::new)?;
    let content =
        std::fs::read_to_string(file.path()).map_err(|e| format!("Failed to read file: {}", e))?;
    let backup: JsonBackup =
        serde_json::from_str(&content).map_err(|e| format!("Malformed JSON backup: {}", e))?;
    backup
        .validate()
        .map_err(|e| format!("Backup validation error: {}", e))?;
    Ok(backup)
}

/// `modal_box` centred over the dimmed window. The dim layer takes every click
/// and scroll, so nothing behind an open dialog can be pressed: a plain
/// container let them through to the page, the sidebar and the title bar.
/// The resize edges go on top, so the window can still be resized.
pub(crate) fn modal_over<'a>(
    framed: Element<'a, Message>,
    modal_box: Element<'a, Message>,
    maximized: bool,
) -> Element<'a, Message> {
    let dimmed = iced::widget::opaque(
        container(modal_box)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .style(chrome::dim(maximized)),
    );
    if maximized {
        stack![framed, dimmed].into()
    } else {
        stack![framed, dimmed, chrome::resize_edges()].into()
    }
}

impl App {
    /// Show `modal` unless the dialog up now stays (`dialogs::open`)
    pub(crate) fn open_modal(&mut self, modal: Modal) -> bool {
        dialogs::open(&mut self.modal, modal)
    }

    /// Close the dialog if it is the one `is` picks
    pub(crate) fn close_modal(&mut self, is: impl Fn(&Modal) -> bool) {
        if self.modal.as_ref().is_some_and(is) {
            self.modal = None;
        }
    }
}

impl App {
    /// Backups, counter recovery, the firmware update and the counter reset: their dialogs and answers
    pub(crate) fn update_dialogs(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::ExportBackup => {
                if matches!(self.mode, RuntimeMode::Playing | RuntimeMode::Cooldown) {
                    self.notify(
                        Tone::Bad,
                        "Not during a map: export the backup once it has ended.",
                    );
                    return Task::none();
                }
                return Task::perform(
                    ipc::request(IpcRequest::ExportBackup),
                    Message::ExportBackupReceived,
                );
            }
            Message::ExportBackupReceived(result) => match result {
                Ok(IpcResponse::BackupExported(backup)) => {
                    return Task::perform(export_backup_dialog(backup), Message::ExportBackupDone);
                }
                Ok(IpcResponse::OperationRejected { reason }) => {
                    self.notify(Tone::Bad, format!("The backup was not exported: {reason}"));
                }
                Ok(IpcResponse::Error(e)) | Err(e) => {
                    self.fail("The backup could not be read. Try again.", e);
                }
                _ => {}
            },
            Message::ExportBackupDone(result) => match result {
                Ok(path) => self.notify(Tone::Good, format!("Backup saved to {path}")),
                Err(e) if e.is_empty() => {}
                Err(e) => self.fail("The backup file could not be written.", e),
            },
            Message::StartImportBackup => {
                if matches!(self.mode, RuntimeMode::Playing | RuntimeMode::Cooldown) {
                    self.notify(
                        Tone::Bad,
                        "Not during a map: import the backup once it has ended.",
                    );
                    return Task::none();
                }
                return Task::perform(pick_backup_dialog(), Message::FilePickedForImport);
            }
            Message::FilePickedForImport(result) => match result {
                Ok(backup) => {
                    return Task::perform(
                        ipc::request(IpcRequest::PreviewImport(backup)),
                        Message::ImportPreviewReady,
                    );
                }
                Err(e) if e.is_empty() => {}
                Err(e) => self.notify(Tone::Bad, e),
            },
            Message::ImportPreviewReady(result) => match result {
                Ok(IpcResponse::ImportPreview {
                    current,
                    incoming,
                    device_id_matches,
                    is_counter_rollback,
                    warnings,
                }) => {
                    let opened = self.open_modal(Modal::Import(Box::new(ImportModalState {
                        current,
                        incoming,
                        device_id_matches,
                        is_counter_rollback,
                        warnings,
                        rollback_confirmed: false,
                    })));
                    if !opened {
                        self.notify(
                            Tone::Bad,
                            "The backup was checked while another dialog was open. Import it again.",
                        );
                    }
                }
                Ok(IpcResponse::OperationRejected { reason }) => {
                    self.notify(Tone::Bad, format!("The backup was not imported: {reason}"));
                }
                Ok(IpcResponse::Error(e)) | Err(e) => {
                    self.fail("The backup could not be checked. Try again.", e);
                }
                _ => {}
            },
            Message::ToggleImportRollbackConfirm(confirmed) => {
                if let Some(Modal::Import(modal)) = &mut self.modal {
                    modal.rollback_confirmed = confirmed;
                }
            }
            Message::CancelImportModal => self.close_modal(|m| matches!(m, Modal::Import(_))),
            Message::ConfirmApplyImport => {
                if let Some(Modal::Import(modal)) = &self.modal {
                    let backup = modal.incoming.clone();
                    self.modal = None;
                    return Task::perform(
                        ipc::request(IpcRequest::ImportBackup {
                            backup,
                            confirm: true,
                        }),
                        Message::ImportCompleted,
                    );
                }
            }
            Message::ImportCompleted(result) => match result {
                Ok(IpcResponse::BackupImported {
                    success: true,
                    counters,
                    config,
                }) => {
                    self.counters = counters.clone();
                    self.form.adopt(&config);
                    self.config = config;
                    self.notify(Tone::Good, "Backup imported.");
                }
                Ok(IpcResponse::OperationRejected { reason }) => {
                    self.notify(Tone::Bad, format!("The backup was not imported: {reason}"));
                }
                Ok(IpcResponse::Error(e)) | Err(e) => {
                    self.fail("The backup could not be imported.", e);
                }
                _ => {}
            },
            Message::PromptRestoreDeviceFromPc => {
                self.open_modal(Modal::Recovery(RecoveryAction::RestoreDeviceFromPc));
            }
            Message::ConfirmRestoreDeviceFromPc => {
                self.close_modal(|m| matches!(m, Modal::Recovery(_)));
                return Task::perform(
                    ipc::request(IpcRequest::RestoreDeviceFromPc { confirm: true }),
                    Message::RecoveryCompleted,
                );
            }
            Message::PromptImportPcFromDevice => {
                self.open_modal(Modal::Recovery(RecoveryAction::ImportPcFromDevice));
            }
            Message::ConfirmImportPcFromDevice => {
                self.close_modal(|m| matches!(m, Modal::Recovery(_)));
                return Task::perform(
                    ipc::request(IpcRequest::ImportPcFromDevice { confirm: true }),
                    Message::RecoveryCompleted,
                );
            }
            Message::CancelRecoveryModal => self.close_modal(|m| matches!(m, Modal::Recovery(_))),
            Message::RecoveryCompleted(result) => match result {
                Ok(IpcResponse::CountersRestored { counters }) => {
                    self.counters = counters.clone();
                    self.pc_counters = Some(counters.clone());
                    self.esp_counters = Some(counters.clone());
                    self.notify(Tone::Good, "The PC and the pad now have the same counters.");
                }
                Ok(IpcResponse::OperationRejected { reason }) => {
                    self.notify(Tone::Bad, format!("Not done: {reason}"));
                }
                Ok(IpcResponse::Error(e)) | Err(e) => {
                    self.fail("The counters could not be changed. Try again.", e);
                }
                _ => {}
            },
            Message::FirmwareOffer(Ok(IpcResponse::FirmwareUpdateOffer(offer))) => {
                self.firmware_offer = Some(offer);
            }
            Message::PromptFirmwareConsent => {
                if let Some(offer) = &self.firmware_offer {
                    if let (Some(consent_text), Some(available)) =
                        (&offer.consent_text, &offer.available)
                    {
                        let from = offer.installed.clone().unwrap_or_else(|| "unknown".into());
                        let consent = FirmwareModalState::Consent {
                            consent_text: consent_text.clone(),
                            from_version: from,
                            to_version: available.clone(),
                            job: FirmwareJob::Update,
                        };
                        self.open_modal(Modal::Firmware(consent));
                    }
                }
            }
            Message::PromptFirmwareBuild(job) => {
                let build = self.firmware_offer.as_ref().and_then(|o| o.debug.as_ref());
                let wanted = build.and_then(|b| match job {
                    FirmwareJob::Debug => b.install.clone().zip(b.install_consent.clone()),
                    FirmwareJob::Normal => b.leave.clone().zip(b.leave_consent.clone()),
                    FirmwareJob::Update => None,
                });
                if let Some((to_version, consent_text)) = wanted {
                    let from_version = self
                        .firmware_offer
                        .as_ref()
                        .and_then(|o| o.installed.clone())
                        .unwrap_or_else(|| "unknown".into());
                    self.open_modal(Modal::Firmware(FirmwareModalState::Consent {
                        consent_text,
                        from_version,
                        to_version,
                        job,
                    }));
                }
            }
            Message::CancelFirmwareModal => {
                self.close_modal(|m| matches!(m, Modal::Firmware(_)));
                return self.poll();
            }
            Message::ConfirmFirmwareUpdate => {
                if let Some(Modal::Firmware(FirmwareModalState::Consent {
                    from_version,
                    to_version,
                    job,
                    ..
                })) = &self.modal
                {
                    let from = from_version.clone();
                    let to = to_version.clone();
                    let request = job.request();
                    self.modal = Some(Modal::Firmware(FirmwareModalState::Flashing {
                        from_version: from,
                        to_version: to,
                    }));
                    return Task::perform(ipc::request(request), Message::FirmwareUpdateResult);
                }
            }
            Message::FirmwareUpdateResult(res) => match res {
                Ok(IpcResponse::FirmwareUpdateFinished {
                    from,
                    to,
                    firmware_version,
                    running_partition,
                    ..
                }) => {
                    // The update's result always shows: nothing covers a
                    // flash under way (`dialogs::open`)
                    self.modal = Some(Modal::Firmware(FirmwareModalState::Success {
                        from,
                        to,
                        firmware_version,
                        running_partition,
                    }));
                    return self.poll();
                }
                failed => {
                    let (error, raw) = firmware_failure(failed);
                    if let Some(raw) = raw {
                        self.log_event(LogSource::Program, LogLevel::Error, "gui", raw);
                    }
                    self.modal = Some(Modal::Firmware(FirmwareModalState::Failed { error }));
                    return self.poll();
                }
            },
            Message::PromptResetCounters => {
                self.open_modal(Modal::Reset(String::new()));
            }
            Message::ResetModalInput(input) => {
                if let Some(Modal::Reset(typed)) = &mut self.modal {
                    *typed = input;
                }
            }
            Message::CancelResetModal => self.close_modal(|m| matches!(m, Modal::Reset(_))),
            Message::ConfirmResetCounters => {
                self.close_modal(|m| matches!(m, Modal::Reset(_)));
                return act(
                    Action::ResetCounters,
                    IpcRequest::ResetCounters { confirm: true },
                );
            }
            _ => {}
        }
        Task::none()
    }
}

impl App {
    /// The dialog in the slot, drawn; the window dims the page under it
    pub(crate) fn modal_box(&self) -> Option<Element<'_, Message>> {
        if let Some(Modal::Leave(leave)) = self.modal {
            let (body, discard, save) = match leave {
                Leave::To(_) => (
                    "Some settings on this page are not saved to the pad yet.",
                    "Discard",
                    "Save to pad",
                ),
                Leave::Quit => (
                    "Some settings on Keys or Screen are not saved to the pad yet.",
                    "Quit without saving",
                    "Save and quit",
                ),
            };
            let modal_box = container(
                column![
                    text("Save your changes?").size(20).font(theme::FONT_BOLD),
                    text(body).size(14).color(theme::MUTED),
                    Space::new().height(14),
                    row![
                        button(text("Stay").size(14))
                            .padding([10, 20])
                            .style(theme::secondary)
                            .on_press(Message::LeaveAnswer(None)),
                        Space::new().width(Length::Fill),
                        button(text(discard).size(14))
                            .padding([10, 20])
                            .style(theme::secondary)
                            .on_press(Message::LeaveAnswer(Some(false))),
                        Space::new().width(10),
                        button(text(save).size(14))
                            .padding([10, 20])
                            .style(theme::primary)
                            .on_press(Message::LeaveAnswer(Some(true))),
                    ]
                    .align_y(Alignment::Center),
                ]
                .spacing(8)
                .padding(24)
                .width(460),
            )
            .style(theme::card);
            return Some(modal_box.into());
        }

        if let Some(Modal::Reset(input_text)) = &self.modal {
            let modal_box = container(
                column![
                    text("Reset lifetime counters")
                        .size(20)
                        .font(theme::FONT_BOLD)
                        .color(theme::RED),
                    text("This action will permanently reset hardware and database counters to 0.")
                        .size(13)
                        .color(theme::MUTED),
                    Space::new().height(6),
                    column(
                        pages::pad_rows(self)
                            .into_iter()
                            .map(|(key, n)| text(format!("{key}: {n} presses")).size(14).into())
                    )
                    .spacing(8),
                    text(format!("Total: {} presses", pages::total_presses(self)))
                        .size(14)
                        .font(theme::FONT_BOLD),
                    Space::new().height(10),
                    text("Type RESET below to confirm:")
                        .size(13)
                        .color(theme::MUTED),
                    text_input("RESET", input_text)
                        .on_input(Message::ResetModalInput)
                        .padding(10)
                        .size(14),
                    Space::new().height(14),
                    row![
                        button(text("Cancel").size(14))
                            .padding([10, 20])
                            .style(theme::secondary)
                            .on_press(Message::CancelResetModal),
                        Space::new().width(Length::Fill),
                        // Red from the start, faded until RESET is typed,
                        // so it never looks like Cancel
                        button(text("Reset counters").size(14))
                            .padding([10, 20])
                            .style(theme::danger)
                            .on_press_maybe(
                                (input_text == "RESET").then_some(Message::ConfirmResetCounters)
                            )
                    ]
                ]
                .spacing(8)
                .padding(24)
                .width(420),
            )
            .style(theme::card);

            return Some(modal_box.into());
        }

        if let Some(Modal::Import(modal)) = &self.modal {
            let cur_dev = modal
                .current
                .as_ref()
                .map(|c| c.device_id.as_str())
                .unwrap_or("None");
            let inc_dev = modal.incoming.device.device_id.as_str();

            let mut modal_col = column![
                text("Restore a backup")
                    .size(20)
                    .font(theme::FONT_BOLD)
                    .color(theme::WHITE),
                text("Review the changes before applying this backup to your pad and host.")
                    .size(13)
                    .color(theme::MUTED),
                Space::new().height(6),
            ]
            .spacing(8);

            if !modal.device_id_matches {
                modal_col = modal_col.push(
                    container(
                        text(format!(
                            "This backup was made for another pad ({}), not this one ({}).",
                            inc_dev, cur_dev
                        ))
                        .size(13)
                        .color(theme::YELLOW),
                    )
                    .padding(8)
                    .style(theme::card),
                );
            }

            let cur_k1 = modal.current.as_ref().map(|c| c.lifetime_key1).unwrap_or(0);
            let inc_k1 = modal.incoming.stats.lifetime_key1;
            let cur_k2 = modal.current.as_ref().map(|c| c.lifetime_key2).unwrap_or(0);
            let inc_k2 = modal.incoming.stats.lifetime_key2;
            let cur_gen = modal
                .current
                .as_ref()
                .map(|c| c.counter_generation)
                .unwrap_or(0);
            let next_gen = cur_gen + 1;

            let k1_color = if inc_k1 < cur_k1 {
                theme::RED
            } else {
                theme::WHITE
            };
            let k2_color = if inc_k2 < cur_k2 {
                theme::RED
            } else {
                theme::WHITE
            };

            let cur_k1_str = modal
                .current
                .as_ref()
                .map(|c| c.config.key1_char())
                .unwrap_or_else(|| "Z".to_string());
            let cur_k2_str = modal
                .current
                .as_ref()
                .map(|c| c.config.key2_char())
                .unwrap_or_else(|| "X".to_string());

            let mut table = column![
                row![
                    text("Field")
                        .size(13)
                        .color(theme::MUTED)
                        .width(Length::FillPortion(2)),
                    text("Current")
                        .size(13)
                        .color(theme::MUTED)
                        .width(Length::FillPortion(3)),
                    text("Incoming")
                        .size(13)
                        .color(theme::MUTED)
                        .width(Length::FillPortion(3)),
                ],
                row![
                    text("Generation").size(13).width(Length::FillPortion(2)),
                    text(format!("{}", cur_gen))
                        .size(13)
                        .width(Length::FillPortion(3)),
                    text(format!("{} (+1)", next_gen))
                        .size(13)
                        .color(theme::CYAN)
                        .width(Length::FillPortion(3)),
                ],
                row![
                    text("Key 1").size(13).width(Length::FillPortion(2)),
                    text(format!("{} ({} presses)", cur_k1_str, cur_k1))
                        .size(13)
                        .width(Length::FillPortion(3)),
                    text(format!(
                        "{} ({} presses)",
                        modal.incoming.config.key1, inc_k1
                    ))
                    .size(13)
                    .color(k1_color)
                    .width(Length::FillPortion(3)),
                ],
                row![
                    text("Key 2").size(13).width(Length::FillPortion(2)),
                    text(format!("{} ({} presses)", cur_k2_str, cur_k2))
                        .size(13)
                        .width(Length::FillPortion(3)),
                    text(format!(
                        "{} ({} presses)",
                        modal.incoming.config.key2, inc_k2
                    ))
                    .size(13)
                    .color(k2_color)
                    .width(Length::FillPortion(3)),
                ],
                row![
                    text("Key pins").size(13).width(Length::FillPortion(2)),
                    text(
                        modal
                            .current
                            .as_ref()
                            .map(|c| format!(
                                "GPIO{} / GPIO{}",
                                c.config.key1_gpio, c.config.key2_gpio
                            ))
                            .unwrap_or_else(|| "-".to_string())
                    )
                    .size(13)
                    .width(Length::FillPortion(3)),
                    text(format!(
                        "GPIO{} / GPIO{}",
                        modal.incoming.config.key1_gpio, modal.incoming.config.key2_gpio
                    ))
                    .size(13)
                    .width(Length::FillPortion(3)),
                ],
                row![
                    text("Debounce").size(13).width(Length::FillPortion(2)),
                    text(format!(
                        "{} µs",
                        modal
                            .current
                            .as_ref()
                            .map(|c| c.config.debounce_us)
                            .unwrap_or(0)
                    ))
                    .size(13)
                    .width(Length::FillPortion(3)),
                    text(format!("{} µs", modal.incoming.config.debounce_us))
                        .size(13)
                        .width(Length::FillPortion(3)),
                ],
            ]
            .spacing(6);
            // Key 3 and the game keys, when the backup carries them (a three-key pad's)
            let inc = &modal.incoming;
            if inc.config.key3.is_some() || inc.stats.lifetime_key3.is_some() {
                let cur_k3 = modal.current.as_ref().and_then(|c| c.lifetime_key3);
                let k3_color = match (inc.stats.lifetime_key3, cur_k3) {
                    (Some(i), Some(c)) if i < c => theme::RED,
                    _ => theme::WHITE,
                };
                let cur_k3_str = modal
                    .current
                    .as_ref()
                    .map(|c| match cur_k3 {
                        Some(n) => format!("{} ({} presses)", c.config.key3_char(), n),
                        None => c.config.key3_char(),
                    })
                    .unwrap_or_else(|| "-".to_string());
                let inc_k3_str = format!(
                    "{} ({})",
                    inc.config.key3.as_deref().unwrap_or("kept"),
                    inc.stats
                        .lifetime_key3
                        .map_or("count kept".to_string(), |n| format!("{n} presses"))
                );
                table = table.push(row![
                    text("Key 3").size(13).width(Length::FillPortion(2)),
                    text(cur_k3_str).size(13).width(Length::FillPortion(3)),
                    text(inc_k3_str)
                        .size(13)
                        .color(k3_color)
                        .width(Length::FillPortion(3)),
                ]);
            }
            if let Some(game) = inc.config.game_keys {
                table = table.push(row![
                    text("Game keys").size(13).width(Length::FillPortion(2)),
                    text(
                        modal
                            .current
                            .as_ref()
                            .map(|c| opad_model::game_keys_names(c.config.game_keys))
                            .unwrap_or_else(|| "-".to_string())
                    )
                    .size(13)
                    .width(Length::FillPortion(3)),
                    text(opad_model::game_keys_names(game))
                        .size(13)
                        .width(Length::FillPortion(3)),
                ]);
            }

            modal_col = modal_col.push(table);

            if !modal.warnings.is_empty() {
                let mut warn_col = column![theme::caption("Warnings")].spacing(4);
                for w in &modal.warnings {
                    warn_col =
                        warn_col.push(text(format!("• {}", w)).size(13).color(theme::YELLOW));
                }
                modal_col = modal_col.push(warn_col);
            }

            if modal.is_counter_rollback {
                modal_col = modal_col.push(
                    checkbox(modal.rollback_confirmed)
                        .label("I understand this replaces my counters with lower values")
                        .on_toggle(Message::ToggleImportRollbackConfirm)
                        .size(14),
                );
            }

            let can_apply = !modal.is_counter_rollback || modal.rollback_confirmed;
            let mut apply_btn = button(text("Apply backup").size(14))
                .padding([10, 20])
                .style(if can_apply {
                    theme::primary
                } else {
                    theme::secondary
                });
            if can_apply {
                apply_btn = apply_btn.on_press(Message::ConfirmApplyImport);
            }

            let actions_row = row![
                button(text("Cancel").size(14))
                    .padding([10, 20])
                    .style(theme::secondary)
                    .on_press(Message::CancelImportModal),
                Space::new().width(Length::Fill),
                apply_btn,
            ];
            modal_col = modal_col.push(actions_row);

            let modal_box = container(modal_col)
                .padding(24)
                .width(480)
                .style(theme::card);

            return Some(modal_box.into());
        }

        if let Some(Modal::Recovery(action)) = self.modal {
            let (title, desc, confirm_msg) = match action {
                RecoveryAction::RestoreDeviceFromPc => (
                    "Restore pad from PC",
                    "This action will force-overwrite your physical pad's counters with the counters stored in this PC database. The pad's generation number will be incremented.",
                    Message::ConfirmRestoreDeviceFromPc,
                ),
                RecoveryAction::ImportPcFromDevice => (
                    "Import PC from pad",
                    "This action will overwrite this PC database with the counters currently reported by your physical pad. The database generation number will be incremented.",
                    Message::ConfirmImportPcFromDevice,
                ),
            };

            let pc = self.pc_counters.as_ref();
            let pad = self.esp_counters.as_ref().unwrap_or(&self.counters);
            // Key 3's count on this PC is not in the status: the pad's only
            let pc_keys = [
                Some(pc.map_or(0, |c| c.lifetime_key1)),
                Some(pc.map_or(0, |c| c.lifetime_key2)),
                None,
            ];
            let pad_keys = [
                Some(pad.lifetime_key1),
                Some(pad.lifetime_key2),
                self.key3.map(|k| k.lifetime),
            ];
            let presses = |n: Option<u64>| n.map_or("—".to_string(), |n| format!("{n} presses"));
            let count_row = |label: &str, pc: String, pad: String, bold: bool| {
                let font = if bold { theme::FONT_BOLD } else { theme::FONT };
                row![
                    text(label.to_string())
                        .size(13)
                        .width(Length::FillPortion(2)),
                    text(pc).size(13).font(font).width(Length::FillPortion(3)),
                    text(pad).size(13).font(font).width(Length::FillPortion(3)),
                ]
            };
            let mut counts = column![row![
                text("").width(Length::FillPortion(2)),
                text("On this PC")
                    .size(13)
                    .color(theme::MUTED)
                    .width(Length::FillPortion(3)),
                text("On the pad")
                    .size(13)
                    .color(theme::MUTED)
                    .width(Length::FillPortion(3)),
            ]]
            .spacing(6);
            for (k, label) in ["Key 1", "Key 2", "Key 3"].into_iter().enumerate() {
                if k == 2 && self.key3.is_none() {
                    continue;
                }
                counts = counts.push(count_row(
                    label,
                    presses(pc_keys[k]),
                    presses(pad_keys[k]),
                    false,
                ));
            }
            counts = counts.push(count_row(
                "Total",
                presses(Some(pages::game_total(&self.config, pc_keys))),
                presses(Some(pages::game_total(&self.config, pad_keys))),
                true,
            ));

            let modal_box = container(
                column![
                    text(title)
                        .size(20)
                        .font(theme::FONT_BOLD)
                        .color(theme::WHITE),
                    text(desc).size(13).color(theme::MUTED),
                    Space::new().height(8),
                    container(counts).padding(12).style(theme::card),
                    Space::new().height(12),
                    row![
                        button(text("Cancel").size(14))
                            .padding([10, 20])
                            .style(theme::secondary)
                            .on_press(Message::CancelRecoveryModal),
                        Space::new().width(Length::Fill),
                        button(text("Confirm").size(14))
                            .padding([10, 20])
                            .style(theme::danger)
                            .on_press(confirm_msg),
                    ]
                ]
                .spacing(10)
                .padding(24)
                .width(460),
            )
            .style(theme::card);

            return Some(modal_box.into());
        }

        if let Some(Modal::Firmware(modal)) = &self.modal {
            let modal_box = match modal {
                FirmwareModalState::Consent {
                    consent_text,
                    from_version,
                    to_version,
                    job,
                } => {
                    let header = column![
                        text(job.title())
                            .size(20)
                            .font(theme::FONT_BOLD)
                            .color(theme::YELLOW),
                        text(format!("Firmware {} → {}", from_version, to_version))
                            .size(13)
                            .color(theme::MUTED),
                    ]
                    .spacing(4);

                    let consent_lines = column(
                        consent_text
                            .lines()
                            .map(|l| text(l.to_string()).size(13).into()),
                    )
                    .spacing(4);

                    let consent_box = container(scrollable(consent_lines).height(200))
                        .padding(12)
                        .style(theme::card);

                    let actions = row![
                        button(text("Cancel").size(14))
                            .padding([10, 20])
                            .style(theme::secondary)
                            .on_press(Message::CancelFirmwareModal),
                        Space::new().width(Length::Fill),
                        button(text(job.confirm()).size(14))
                            .padding([10, 20])
                            .style(theme::danger)
                            .on_press(Message::ConfirmFirmwareUpdate),
                    ];

                    container(
                        column![header, consent_box, actions]
                            .spacing(14)
                            .padding(24)
                            .width(520),
                    )
                    .style(theme::card)
                }
                FirmwareModalState::Flashing {
                    from_version,
                    to_version,
                } => {
                    let warning_box =
                        container(
                            column![
                            text("The pad stops typing while it updates")
                                .size(14)
                                .font(theme::FONT_BOLD)
                                .color(theme::RED),
                            text("Keep the USB cable plugged in and OPad open.")
                                .size(13)
                                .color(theme::WHITE),
                            text("The pad restarts by itself when it is done, in about 30 seconds.")
                                .size(13)
                                .color(theme::MUTED),
                        ]
                            .spacing(6),
                        )
                        .padding(14)
                        .style(theme::card);

                    container(
                        column![
                            text("Updating the pad")
                                .size(20)
                                .font(theme::FONT_BOLD)
                                .color(theme::YELLOW),
                            warning_box,
                            text(format!("Firmware {} → {}", from_version, to_version))
                                .size(13)
                                .color(theme::CYAN),
                            row![button(text("Updating…").size(14))
                                .padding([10, 20])
                                .style(theme::secondary),],
                        ]
                        .spacing(12)
                        .padding(24)
                        .width(520),
                    )
                    .style(theme::card)
                }
                FirmwareModalState::Success {
                    from,
                    to,
                    firmware_version,
                    ..
                } => container(
                    column![
                        text("Firmware updated")
                            .size(20)
                            .font(theme::FONT_BOLD)
                            .color(theme::GREEN),
                        text(format!("The pad went from {} to {}.", from, to)).size(14),
                        text(format!("It now runs {}.", firmware_version))
                            .size(13)
                            .font(theme::FONT_BOLD),
                        text("It restarted and types as before.")
                            .size(13)
                            .color(theme::MUTED),
                        Space::new().height(6),
                        row![
                            Space::new().width(Length::Fill),
                            button(text("Close").size(14))
                                .padding([10, 20])
                                .style(theme::primary)
                                .on_press(Message::CancelFirmwareModal),
                        ],
                    ]
                    .spacing(10)
                    .padding(24)
                    .width(480),
                )
                .style(theme::card),
                FirmwareModalState::Failed { error } => {
                    let recovery_box = container(
                        column![
                            text(error.clone()).size(14).color(theme::WHITE),
                            text("Your lifetime counts were saved on this PC before the update began.")
                                .size(13)
                                .color(theme::MUTED),
                        ]
                        .spacing(6),
                    )
                    .padding(12)
                    .style(theme::card);

                    container(
                        column![
                            text("The update did not finish")
                                .size(20)
                                .font(theme::FONT_BOLD)
                                .color(theme::RED),
                            recovery_box,
                            Space::new().height(6),
                            row![
                                button(text("Recovery help").size(14))
                                    .padding([10, 20])
                                    .style(theme::secondary)
                                    .on_press(Message::OpenUrl(RECOVERY_HELP_URL.to_string())),
                                Space::new().width(Length::Fill),
                                button(text("Close").size(14))
                                    .padding([10, 20])
                                    .style(theme::secondary)
                                    .on_press(Message::CancelFirmwareModal),
                            ],
                        ]
                        .spacing(10)
                        .padding(24)
                        .width(520),
                    )
                    .style(theme::card)
                }
            };

            return Some(modal_box.into());
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flashing() -> Modal {
        Modal::Firmware(FirmwareModalState::Flashing {
            from_version: "1".into(),
            to_version: "2".into(),
        })
    }

    #[test]
    fn a_free_slot_takes_any_dialog() {
        let mut slot = None;
        assert!(open(&mut slot, Modal::Reset(String::new())));
        assert!(matches!(slot, Some(Modal::Reset(_))));
    }

    #[test]
    fn a_question_waits_for_the_one_on_screen() {
        let mut slot = Some(Modal::Recovery(RecoveryAction::ImportPcFromDevice));
        assert!(!open(&mut slot, Modal::Reset(String::new())));
        assert!(matches!(slot, Some(Modal::Recovery(_))));
    }

    #[test]
    fn nothing_covers_a_firmware_update_or_its_result() {
        for next in [Modal::Leave(Leave::Quit), Modal::Reset(String::new())] {
            let mut slot = Some(flashing());
            assert!(!open(&mut slot, next));
            assert!(matches!(
                slot,
                Some(Modal::Firmware(FirmwareModalState::Flashing { .. }))
            ));
        }
        let mut slot = Some(Modal::Firmware(FirmwareModalState::Failed {
            error: "x".into(),
        }));
        assert!(!open(&mut slot, Modal::Leave(Leave::Quit)));
    }

    #[test]
    fn save_your_changes_covers_a_plain_question() {
        let mut slot = Some(Modal::Reset("RES".into()));
        assert!(open(&mut slot, Modal::Leave(Leave::Quit)));
        assert!(matches!(slot, Some(Modal::Leave(Leave::Quit))));
        let mut slot = Some(Modal::Firmware(FirmwareModalState::Consent {
            consent_text: String::new(),
            from_version: "1".into(),
            to_version: "2".into(),
            job: FirmwareJob::Update,
        }));
        assert!(open(&mut slot, Modal::Leave(Leave::Quit)));
    }

    #[test]
    fn a_failed_firmware_update_says_one_plain_sentence() {
        let cases = [
            Err("daemon unreachable: ECONNREFUSED".to_string()),
            Ok(IpcResponse::Error(
                "Flash failed: espflash exited 1 at /dev/ttyACM0".into(),
            )),
            Ok(IpcResponse::PadRestarting),
        ];
        for case in cases {
            let (shown, raw) = firmware_failure(case);
            for bad in ["ECONNREFUSED", "espflash", "/dev/", "PadRestarting", "{"] {
                assert!(!shown.contains(bad), "{shown}");
            }
            assert!(raw.is_some(), "the detail goes to Logs");
        }
        // A refusal is the daemon's own sentence
        let (shown, raw) = firmware_failure(Ok(IpcResponse::OperationRejected {
            reason: "Cannot flash firmware during gameplay or cooldown".into(),
        }));
        assert!(shown.contains("during gameplay"));
        assert!(raw.is_none());
    }

    /// One dialog at a time: a backup preview that comes back while the pad
    /// is being flashed does not cover the flashing dialog (D4-10)
    #[tokio::test]
    async fn a_late_answer_does_not_open_a_dialog_over_another() {
        let (mut app, _) = App::new(true, None);
        app.modal = Some(Modal::Firmware(FirmwareModalState::Flashing {
            from_version: "1".into(),
            to_version: "2".into(),
        }));
        let preview = || {
            Message::ImportPreviewReady(Ok(IpcResponse::ImportPreview {
                current: None,
                incoming: opad_model::JsonBackup::new(
                    &DeviceInfo::default(),
                    &CounterState::default(),
                    &DeviceConfig::default(),
                ),
                device_id_matches: true,
                is_counter_rollback: false,
                warnings: Vec::new(),
            }))
        };
        let _ = app.update(preview());
        let flashing = |app: &App| {
            matches!(
                app.modal,
                Some(Modal::Firmware(FirmwareModalState::Flashing { .. }))
            )
        };
        assert!(flashing(&app));
        let _ = app.update(Message::PromptResetCounters);
        let _ = app.update(Message::PromptRestoreDeviceFromPc);
        assert!(flashing(&app));

        // With nothing else open, the preview opens as before
        app.modal = None;
        let _ = app.update(preview());
        assert!(matches!(app.modal, Some(Modal::Import(_))));
    }
}
