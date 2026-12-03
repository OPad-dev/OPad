//! What was just done, floating over the page: notices and the results of
//! the actions that asked the daemon (docs/specs/app-ux-decisions.md §10)

use crate::*;

/// How a notice reads at a glance, and how long it stays
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Something started and its result follows
    Info,
    Good,
    Bad,
}

impl Tone {
    /// Long enough to read: twice as long when something went wrong
    pub(crate) fn stays(self) -> Duration {
        match self {
            Tone::Info | Tone::Good => Duration::from_secs(4),
            Tone::Bad => Duration::from_secs(8),
        }
    }
}

/// One floating notice (docs/specs/app-ux-decisions.md §10)
#[derive(Debug, Clone)]
pub struct Notice {
    pub id: u64,
    pub tone: Tone,
    pub text: String,
    pub(crate) until: std::time::Instant,
}

/// At most this many notices show at once; an older one makes room
pub(crate) const MAX_NOTICES: usize = 3;

/// How often notices are checked for having had their time
pub(crate) const NOTICE_TICK: Duration = Duration::from_millis(250);

/// What the person asked for, kept with the request so that the daemon's
/// answer is reported as the result of that action. Several requests share an
/// answer (`ConfigUpdated`, `CountersReset`), so the answer alone cannot say
/// what was done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// The save bar on Keys and Screen
    SavePad,
    PreviewAnimation,
    Sync,
    ResetCounters,
    Replacement {
        restore: bool,
    },
    Takeover {
        take_over: bool,
    },
    UpdateToggle,
    InstallUpdate,
    CheckUpdates,
    ResetLatency,
}

/// Send `request` and report its answer as the result of `action`.
pub fn act(action: Action, request: IpcRequest) -> Task<Message> {
    Task::perform(ipc::request(request), move |result| {
        Message::ActionDone(action, result)
    })
}

/// The notices, newest on top, in the window's top right corner under the
/// title bar. Only the notices themselves take clicks: the rest of the layer
/// lets them through to the page.
pub(crate) fn notices_layer(notices: &[Notice]) -> Element<'_, Message> {
    let stack = column(notices.iter().rev().map(|n| {
        let id = n.id;
        iced::widget::opaque(
            iced::widget::mouse_area(
                container(
                    row![
                        text(n.text.as_str()).size(14).width(Length::Fill),
                        button(text("Close").size(12))
                            .padding([3, 8])
                            .style(theme::secondary)
                            .on_press(Message::DismissNotice(id)),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .padding([12, 14])
                .width(380)
                .style(theme::notice(n.tone)),
            )
            .on_enter(Message::HoverNotice(Some(id)))
            .on_exit(Message::HoverNotice(None)),
        )
    }))
    .spacing(8);
    container(stack)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::End)
        .padding(iced::Padding {
            // Just under the title bar
            top: chrome::TITLE_BAR_HEIGHT + 12.0,
            right: 22.0,
            ..iced::Padding::ZERO
        })
        .into()
}

/// The notice for the daemon's answer to `action`: how it reads, what it
/// says, and the raw error for Logs when there is one. `None` when the
/// control that was used already shows the result (a switch).
pub(crate) fn action_notice(
    action: Action,
    result: Result<IpcResponse, String>,
) -> Option<(Tone, String, Option<String>)> {
    let done = |text: &str| Some((Tone::Good, text.to_string(), None));
    match (action, result) {
        // The request never got an answer
        (_, Err(e)) => Some((
            Tone::Bad,
            "OPad's service did not answer. Try again in a moment.".to_string(),
            Some(e),
        )),
        // The daemon's own sentence for why not
        (_, Ok(IpcResponse::Error(e))) => Some((Tone::Bad, e, None)),
        // Declining a takeover is answered as a refusal, but it is what was asked
        (
            Action::Takeover { take_over: false },
            Ok(IpcResponse::OperationRejected { .. } | IpcResponse::CountersRestored { .. }),
        ) => done("The pad is left as it is."),
        (_, Ok(IpcResponse::OperationDeferred { reason })) => Some((Tone::Info, reason, None)),
        (_, Ok(IpcResponse::OperationRejected { reason })) => {
            Some((Tone::Bad, format!("Not possible right now: {reason}"), None))
        }
        (Action::SavePad, Ok(IpcResponse::ConfigUpdated { .. })) => done("Saved to the pad."),
        (Action::UpdateToggle, Ok(IpcResponse::ConfigUpdated { .. })) => None,
        (Action::PreviewAnimation, Ok(IpcResponse::AnimationPlayed)) => done("Playing on the pad."),
        (Action::Sync, Ok(IpcResponse::SyncCompleted { success: true, .. })) => done("Pad synced."),
        (Action::Sync, Ok(IpcResponse::SyncCompleted { success: false, .. })) => Some((
            Tone::Bad,
            "The sync did not finish. Check the pad's USB cable and try again.".to_string(),
            None,
        )),
        (Action::ResetCounters, Ok(IpcResponse::CountersReset { .. })) => {
            done("Lifetime counters reset.")
        }
        (Action::Replacement { restore: true }, Ok(IpcResponse::CountersReset { .. })) => {
            done("Your old pad's counts are now on this pad.")
        }
        (Action::Replacement { restore: false }, Ok(IpcResponse::CountersReset { .. })) => {
            done("This pad starts from zero.")
        }
        (Action::Takeover { take_over: true }, Ok(IpcResponse::CountersRestored { .. })) => {
            done("The pad now belongs to this computer.")
        }
        (Action::InstallUpdate, Ok(IpcResponse::UpdateStarted { .. })) => {
            Some((Tone::Info, "Installing the update…".to_string(), None))
        }
        (Action::CheckUpdates, Ok(IpcResponse::UpdateCheckStarted)) => {
            Some((Tone::Info, "Checking for updates…".to_string(), None))
        }
        (Action::ResetLatency, Ok(IpcResponse::LatencyStatsReset)) => {
            done("Key speed measurements reset.")
        }
        (_, Ok(other)) => Some((
            Tone::Bad,
            "OPad got an answer it did not expect. Try again; if it keeps happening, send a \
             report from Troubleshooting."
                .to_string(),
            Some(format!("Unexpected answer to {action:?}: {other:?}")),
        )),
    }
}

/// The sentence a pad action on Troubleshooting (board test, restart) shows
/// when it did not get its answer. The daemon's own refusal is shown as it
/// is; anything else goes to the log and shows as one plain sentence. The
/// handshake lets only this app's own version of the daemon answer, so it is
/// never "an older daemon".
pub(crate) fn pad_action_failure(what: &str, result: Result<IpcResponse, String>) -> String {
    match result {
        Ok(IpcResponse::Error(e)) => e,
        Err(e) => {
            tracing::warn!("{what}: {e}");
            "OPad's service did not answer. Try again in a moment.".to_string()
        }
        Ok(other) => {
            tracing::warn!("{what}, unexpected answer: {other:?}");
            "OPad's service gave an answer this app does not expect. Restart OPad and try again."
                .to_string()
        }
    }
}

impl App {
    /// Float a notice over the page; it goes away by itself
    pub(crate) fn notify(&mut self, tone: Tone, text: impl Into<String>) {
        self.next_notice = self.next_notice.wrapping_add(1);
        self.notices.push(Notice {
            id: self.next_notice,
            tone,
            text: text.into(),
            until: std::time::Instant::now() + tone.stays(),
        });
        if self.notices.len() > MAX_NOTICES {
            let excess = self.notices.len() - MAX_NOTICES;
            self.notices.drain(..excess);
        }
    }

    /// Something did not work: say what and what to do in a notice, and put
    /// the raw error where it helps, in Logs
    pub(crate) fn fail(&mut self, text: &str, raw: impl std::fmt::Display) {
        self.log_event(
            LogSource::Program,
            LogLevel::Error,
            "gui",
            format!("{text} ({raw})"),
        );
        self.notify(Tone::Bad, text);
    }
}

impl App {
    /// The floating notices: dismissed, hovered, expired
    pub(crate) fn update_notices(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::DismissNotice(id) => self.notices.retain(|n| n.id != id),
            Message::HoverNotice(id) => self.hovered_notice = id,
            Message::NoticeTick => {
                let now = std::time::Instant::now();
                // Being read: it gets its time again once the pointer leaves
                if let Some(n) = self
                    .notices
                    .iter_mut()
                    .find(|n| Some(n.id) == self.hovered_notice)
                {
                    n.until = now + n.tone.stays();
                }
                self.notices.retain(|n| n.until > now);
                if self.notices.is_empty() {
                    self.hovered_notice = None;
                }
            }
            _ => {}
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_reported_as_the_result_of_the_action_that_asked() {
        let said =
            |action, result| action_notice(action, result).map(|(tone, text, _)| (tone, text));
        let config_updated = || {
            Ok(IpcResponse::ConfigUpdated {
                config: DeviceConfig::default(),
                deferred_persist: false,
            })
        };
        let counters = opad_model::CounterState::default;
        // The same answer, two different things done: a save announces
        // itself, a switch that was flipped does not
        assert_eq!(
            said(Action::SavePad, config_updated()),
            Some((Tone::Good, "Saved to the pad.".to_string()))
        );
        assert_eq!(said(Action::UpdateToggle, config_updated()), None);

        let reset = || {
            Ok(IpcResponse::CountersReset {
                counters: counters(),
            })
        };
        assert_eq!(
            said(Action::ResetCounters, reset()),
            Some((Tone::Good, "Lifetime counters reset.".to_string()))
        );
        let (_, restored) = said(Action::Replacement { restore: true }, reset()).unwrap();
        assert!(!restored.contains("reset"), "{restored}");

        // A takeover used to end in "Unexpected response", and leaving the pad
        // alone in "Not possible right now"
        let (tone, _) = said(
            Action::Takeover { take_over: true },
            Ok(IpcResponse::CountersRestored {
                counters: counters(),
            }),
        )
        .unwrap();
        assert_eq!(tone, Tone::Good);
        let (tone, left) = said(
            Action::Takeover { take_over: false },
            Ok(IpcResponse::OperationRejected {
                reason: "Left the pad paired with its other installation".into(),
            }),
        )
        .unwrap();
        assert_eq!(tone, Tone::Good);
        assert!(!left.contains("Not possible"), "{left}");
    }

    #[test]
    fn a_failure_says_what_to_do_and_keeps_the_raw_error_for_logs() {
        // No answer at all: a sentence for the person, the error for Logs
        let (tone, text, raw) = action_notice(
            Action::UpdateToggle,
            Err("daemon unreachable: ECONNREFUSED".into()),
        )
        .unwrap();
        assert_eq!(tone, Tone::Bad);
        assert!(!text.contains("ECONNREFUSED"), "{text}");
        assert_eq!(raw.as_deref(), Some("daemon unreachable: ECONNREFUSED"));

        // The daemon's own reason is already a sentence: it is shown
        let (tone, text, _) = action_notice(
            Action::Sync,
            Ok(IpcResponse::Error("The pad is not connected.".into())),
        )
        .unwrap();
        assert_eq!(
            (tone, text.as_str()),
            (Tone::Bad, "The pad is not connected.")
        );

        // An answer that makes no sense for the action never shows its debug form
        let (_, text, raw) = action_notice(Action::Sync, Ok(IpcResponse::PadRestarting)).unwrap();
        assert!(!text.contains("PadRestarting"), "{text}");
        assert!(raw.unwrap().contains("PadRestarting"));
    }

    #[test]
    fn a_pad_action_the_service_did_not_answer_says_so() {
        // Not "update OPad": the handshake only lets this app's own version
        // of the daemon answer, so it cannot be an older one
        let silent = pad_action_failure("Board test", Err("daemon unreachable: refused".into()));
        assert_eq!(
            silent,
            "OPad's service did not answer. Try again in a moment."
        );
        // The daemon's own refusal is its sentence, as it is
        assert_eq!(
            pad_action_failure("Board test", Ok(IpcResponse::Error("No pad".into()))),
            "No pad"
        );
        // An answer that makes no sense here shows no debug output
        let odd = pad_action_failure("Restart", Ok(IpcResponse::Subscribed));
        assert!(!odd.contains("Subscribed"), "{odd}");
    }
}
