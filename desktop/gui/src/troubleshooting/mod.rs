//! The Troubleshooting page: what to open when something is wrong. Always in
//! the sidebar, last.
//!
//! 1. Logs: what the service, this app, tosu and the pad wrote
//! 2. Key test: every press as the PC receives it (bounce, repeats, held
//!    time) and, on debug firmware, the pad's own record (he_monitor.rs)
//! 3. Board test: the pad checks its wiring (`opad_model::board_test` judges),
//!    the magnet test, and restarting the pad
//! 4. Connection: what is connected, measured (ping, key speed) and the Linux
//!    permission tosu needs
//! 5. Report: everything above in one file to send with a bug report

mod beep;
mod key_source;
mod key_tester;
mod report;
mod update;

use beep::*;
pub use key_source::{iced_key_usage, switch_input_stream, watched_keys};
use key_tester::{push_line, CHATTER_MS, FLUTTER_MS};
pub use key_tester::{KeyTrackerState, Severity};
pub use report::generate_diagnostic_bundle;

use crate::he_monitor::{HeFinding, HeMonitorEvent};
use crate::theme::{self, caption, heading, muted};
use crate::widgets::{line, scrolling, tab_bar};
use crate::{App, FirmwareJob, Message};
use iced::widget::{button, checkbox, column, container, row, scrollable, text, Space};
use iced::{Alignment, Border, Element, Length};
use opad_model::board_test::{
    self, BoardCheck, BoardFix, BoardTestReport, CheckGroup, CheckStatus, MagnetKey, MagnetTest,
};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// opad_tosu::ptrace_access() runs `getcap`, and view() runs every frame
fn cached_ptrace_access() -> opad_tosu::PtraceAccess {
    static CACHE: std::sync::Mutex<Option<(Instant, opad_tosu::PtraceAccess)>> =
        std::sync::Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    match cache.as_ref() {
        Some((at, access)) if at.elapsed() < Duration::from_secs(10) => access.clone(),
        _ => {
            let access = opad_tosu::ptrace_access();
            *cache = Some((Instant::now(), access.clone()));
            access
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Logs,
    KeyTest,
    BoardTest,
    Connection,
    Report,
}

const TABS: [(Tab, &str); 5] = [
    (Tab::Logs, "Logs"),
    (Tab::KeyTest, "Key test"),
    (Tab::BoardTest, "Board test"),
    (Tab::Connection, "Connection"),
    (Tab::Report, "Report"),
];

#[derive(Debug, Clone)]
pub enum DiagnosticsMessage {
    SelectTab(Tab),
    ToggleSound(bool),
    ResetInputTester,
    /// A key changed state at `at`
    KeyEvent {
        key_idx: u8,
        is_down: bool,
        at: Instant,
    },
    PingDaemon,
    PingDone(Result<Duration, String>),
    RunBoardTest,
    BoardTestDone(Result<BoardTestReport, String>),
    /// Set Key 1 = GPIO10 and Key 2 = GPIO7, then test again
    UseCarrierKeyPins,
    /// Hall Effect V3: run the board test over and over while a magnet is
    /// moved over each key
    StartMagnetTest,
    StopMagnetTest,
    MagnetTick(Result<BoardTestReport, String>),
    RestartPad,
    RestartDone(Result<(), String>),
    /// From the HE debug log (he_monitor.rs)
    He(HeMonitorEvent),
}

/// Key `key`'s counts (1-3); none for a key the monitor does not know
fn he_counts(he: &mut [HeKeyCounts; 3], key: u8) -> Option<&mut HeKeyCounts> {
    he.get_mut(usize::from(key).checked_sub(1)?)
}

/// One count on the HE or MX monitor card: green at 0, `bad` above
fn monitor_count<'a>(label: &'static str, v: u32, bad: iced::Color) -> Element<'a, Message> {
    column![
        caption(label),
        text(v.to_string())
            .size(18)
            .font(theme::FONT_BOLD)
            .color(if v > 0 { bad } else { theme::GREEN }),
    ]
    .width(Length::FillPortion(1))
    .into()
}

/// One key's row on a monitor card: its name and how much was checked, then
/// its counts
fn monitor_row<'a, const N: usize>(
    i: usize,
    checked: String,
    counts: [Element<'a, Message>; N],
) -> Element<'a, Message> {
    let mut line = row![column![
        text(format!("Key {}", i + 1))
            .size(14)
            .font(theme::FONT_BOLD),
        muted(checked).size(12),
    ]
    .width(Length::FillPortion(1))]
    .spacing(14)
    .align_y(Alignment::Center);
    for count in counts {
        line = line.push(count);
    }
    line.into()
}

/// What the HE monitor found for one key, this session
#[derive(Debug, Clone, Default)]
pub struct HeKeyCounts {
    pub presses: u32,
    pub phantoms: u32,
    pub short: u32,
    pub repress: u32,
    /// MX: taps the pad never sent, presses sent late, releases missed
    pub missed: u32,
    pub late: u32,
    pub stuck: u32,
}

pub struct DiagnosticsState {
    pub active_tab: Tab,
    pub sound_enabled: bool,
    pub k1: KeyTrackerState,
    pub k2: KeyTrackerState,
    /// Hall Effect V3's key 3
    pub k3: KeyTrackerState,
    pub simultaneous_press_count: u32,
    pub event_log: VecDeque<(Severity, String)>,
    pub ping_in_progress: bool,
    pub last_ping_ms: Option<f64>,
    pub board_test_running: bool,
    /// The last board test: the pad's report, or why there is none
    pub board_test: Option<Result<BoardTestReport, String>>,
    /// The magnet test: what it has seen, whether it is still asking the pad,
    /// the newest report and the last error
    pub magnet: Option<MagnetTest>,
    pub magnet_running: bool,
    pub magnet_last: Option<BoardTestReport>,
    pub magnet_error: Option<String>,
    pub restart_running: bool,
    /// The last restart request: asked, or why not
    pub restart: Option<Result<(), String>>,
    pub he: [HeKeyCounts; 3],
    /// When the HE debug log last showed the pad's once-a-second line
    pub he_alive: Option<Instant>,
    /// The log is the MX module's (he.mx* lines)
    pub he_mx: bool,
    /// MX: times the module check turned the keys off, this session
    pub keys_off: u32,
}

impl Default for DiagnosticsState {
    fn default() -> Self {
        Self {
            active_tab: Tab::default(),
            sound_enabled: true,
            k1: KeyTrackerState::default(),
            k2: KeyTrackerState::default(),
            k3: KeyTrackerState::default(),
            simultaneous_press_count: 0,
            event_log: VecDeque::with_capacity(30),
            ping_in_progress: false,
            last_ping_ms: None,
            board_test_running: false,
            board_test: None,
            magnet: None,
            magnet_running: false,
            magnet_last: None,
            magnet_error: None,
            restart_running: false,
            restart: None,
            he: Default::default(),
            he_alive: None,
            he_mx: false,
            keys_off: 0,
        }
    }
}

impl DiagnosticsState {
    pub fn reset_input_tester(&mut self) {
        self.k1 = KeyTrackerState::default();
        self.k2 = KeyTrackerState::default();
        self.k3 = KeyTrackerState::default();
        self.simultaneous_press_count = 0;
        self.he = Default::default();
        self.keys_off = 0;
        self.event_log.clear();
        self.push_event(
            Severity::Normal,
            "Tester reset. Ready to monitor switch inputs.".to_string(),
        );
    }

    pub fn handle_he_event(&mut self, event: HeMonitorEvent) {
        match event {
            HeMonitorEvent::Alive { mx } => {
                self.he_alive = Some(Instant::now());
                self.he_mx = mx;
            }
            HeMonitorEvent::KeysOff { time, mv } => {
                self.keys_off += 1;
                if self.sound_enabled {
                    play_chatter_beep();
                }
                self.push_event(Severity::Bad, format!(
                    "🔴 KEYS OFF: the module check read the ID line at {mv} mV at {time}; both keys dead until it reads MX again"
                ));
            }
            HeMonitorEvent::KeysOn { time, off_ms } => {
                self.push_event(
                    Severity::Warn,
                    format!("🟡 KEYS ON at {time}, after {off_ms} ms off"),
                );
            }
            HeMonitorEvent::Press { key } => {
                if let Some(counts) = he_counts(&mut self.he, key) {
                    counts.presses += 1;
                }
            }
            HeMonitorEvent::Found { key, time, finding } => {
                let Some(counts) = he_counts(&mut self.he, key) else {
                    return;
                };
                let (severity, entry) = match finding {
                    HeFinding::Phantom { jump, frames } => {
                        counts.phantoms += 1;
                        if self.sound_enabled {
                            play_chatter_beep();
                        }
                        (Severity::Bad, format!("🔴 PHANTOM: Key {key} jumped +{jump} in one frame at {time} ({frames})"))
                    }
                    HeFinding::Short { ms } if self.he_mx => {
                        counts.short += 1;
                        if self.sound_enabled {
                            play_chatter_beep();
                        }
                        (Severity::Bad, format!("🔴 GHOST TAP: Key {key} sent a {ms} ms press at {time} (switch bounce)"))
                    }
                    HeFinding::Short { ms } => {
                        counts.short += 1;
                        (
                            Severity::Bad,
                            format!("🔴 PHANTOM: Key {key} held only {ms} ms at {time}"),
                        )
                    }
                    HeFinding::Repress { ms } => {
                        counts.repress += 1;
                        (Severity::Warn, format!("🟡 DOUBLE PRESS: Key {key} pressed again {ms} ms after its release at {time}"))
                    }
                    HeFinding::Missed { ms } => {
                        counts.missed += 1;
                        if self.sound_enabled {
                            play_chatter_beep();
                        }
                        (Severity::Bad, format!("🔴 MISSED: Key {key} was down {ms} ms at {time} and the pad sent no press"))
                    }
                    HeFinding::Late { ms } => {
                        counts.late += 1;
                        (Severity::Warn, format!("🟡 LATE: Key {key} press sent {ms} ms after the switch closed at {time}"))
                    }
                    HeFinding::Stuck { ms } => {
                        counts.stuck += 1;
                        (Severity::Bad, format!("🔴 STUCK: Key {key} reported down {ms} ms after the switch opened at {time}"))
                    }
                };
                self.push_event(severity, entry);
            }
        }
    }

    fn push_event(&mut self, severity: Severity, entry: String) {
        push_line(&mut self.event_log, severity, entry);
    }

    pub fn view<'a>(&'a self, app: &'a App) -> Element<'a, Message> {
        let content: Element<'_, Message> = match self.active_tab {
            Tab::Logs => crate::pages::logs(app),
            Tab::KeyTest => self.view_input_tester(app),
            Tab::BoardTest => self.view_board_test(app),
            Tab::Connection => self.view_connection(app),
            Tab::Report => self.view_export_bundle(app),
        };

        scrolling(
            column![
                heading("Troubleshooting"),
                muted("For when something is not working: what happened, tests, and a report to send.")
                    .size(14),
                tab_bar(&TABS, self.active_tab, |tab| {
                    Message::Diagnostics(DiagnosticsMessage::SelectTab(tab))
                }),
                content
            ]
            .spacing(16),
        )
        .into()
    }

    fn view_input_tester<'a>(&'a self, app: &'a App) -> Element<'a, Message> {
        // What the pad sends and where, as saved: the test listens for these
        let [k1_label, k2_label, k3_label] = app.saved_key_letters();

        let key_card =
            |label: String, k: &'a KeyTrackerState, pin: u32, key: u8| -> Element<'a, Message> {
                let fill = if k.is_down { theme::PINK } else { theme::CARD };
                let border_color = if k.is_down {
                    theme::WHITE
                } else if k.definite_chatter_count > 0 {
                    theme::RED
                } else {
                    theme::BORDER
                };
                let text_color = if k.is_down { theme::BG } else { theme::WHITE };

                let chatter_info = if k.definite_chatter_count > 0 {
                    text(format!(
                        "⚠ {} chatter events (<{CHATTER_MS:.0}ms)",
                        k.definite_chatter_count
                    ))
                    .size(12)
                    .color(theme::RED)
                    .font(theme::FONT_BOLD)
                } else {
                    text("0 switch bounce / chatter detected")
                        .size(12)
                        .color(theme::GREEN)
                };

                let repress_str = k
                    .shortest_repress_ms
                    .map(|ms| format!("{:.2} ms", ms))
                    .unwrap_or_else(|| "—".to_string());

                let hold_str = k
                    .last_hold_ms
                    .map(|ms| format!("{:.1} ms", ms))
                    .unwrap_or_else(|| "—".to_string());

                let key_box = container(
                    column![
                        text(label)
                            .size(42)
                            .font(theme::FONT_BOLD)
                            .color(text_color),
                        text(if k.is_down { "PRESSED" } else { "RELEASED" })
                            .size(11)
                            .font(theme::FONT_BOLD)
                            .color(if k.is_down { theme::BG } else { theme::MUTED }),
                    ]
                    .align_x(Alignment::Center)
                    .spacing(4),
                )
                .width(130)
                .height(110)
                .align_x(Alignment::Center)
                .align_y(Alignment::Center)
                .style(move |_: &iced::Theme| container::Style {
                    background: Some(fill.into()),
                    border: Border {
                        color: border_color,
                        width: 2.0,
                        radius: 12.0.into(),
                    },
                    ..Default::default()
                });

                container(
                    row![
                        key_box,
                        column![
                            row![
                                text(format!("Key {key}")).size(16).font(theme::FONT_BOLD),
                                Space::new().width(Length::Fill),
                                muted(if pin == 0 {
                                    String::new()
                                } else {
                                    format!("GPIO Pin: {}", pin)
                                })
                                .size(12),
                            ]
                            .align_y(Alignment::Center),
                            row![
                                muted("Total presses:").width(130),
                                text(k.press_count.to_string())
                                    .size(14)
                                    .font(theme::FONT_BOLD),
                            ],
                            row![muted("Last hold time:").width(130), text(hold_str).size(13),],
                            row![
                                muted("Shortest repress:").width(130),
                                text(repress_str).size(13),
                            ],
                            chatter_info,
                        ]
                        .spacing(6)
                        .width(Length::Fill)
                    ]
                    .spacing(16)
                    .align_y(Alignment::Center),
                )
                .padding(16)
                .width(Length::FillPortion(1))
                .style(theme::card)
                .into()
            };

        let card_k1 = key_card(k1_label, &self.k1, app.config.key1_gpio, 1);
        let card_k2 = key_card(k2_label, &self.k2, app.config.key2_gpio, 2);
        let three = app.device_info.as_ref().is_some_and(|i| i.key_count >= 3);
        let mut cards = row![card_k1, card_k2].spacing(14);
        if three {
            let k3_label = if k3_label.is_empty() {
                "—".to_string()
            } else {
                k3_label
            };
            // Key 3 is on the module's ADC, not a GPIO of the pad's: no pin shown
            cards = cards.push(key_card(k3_label, &self.k3, 0, 3));
        }

        let total_presses = self.k1.press_count + self.k2.press_count + self.k3.press_count;
        let total_chatter = self.k1.definite_chatter_count
            + self.k2.definite_chatter_count
            + self.k3.definite_chatter_count;
        let total_flutter =
            self.k1.fast_flutter_count + self.k2.fast_flutter_count + self.k3.fast_flutter_count;

        let summary_card = container(
            column![
                row![
                    text("Session Input Metrics")
                        .size(15)
                        .font(theme::FONT_BOLD),
                    Space::new().width(Length::Fill),
                    button(text("Reset Session").size(12))
                        .padding([6, 12])
                        .style(theme::secondary)
                        .on_press(Message::Diagnostics(DiagnosticsMessage::ResetInputTester)),
                ]
                .align_y(Alignment::Center),
                row![
                    column![
                        caption("TOTAL PRESSES"),
                        text(total_presses.to_string())
                            .size(18)
                            .font(theme::FONT_BOLD),
                    ]
                    .width(Length::FillPortion(1)),
                    column![
                        caption(format!("CHATTER BOUNCES (<{CHATTER_MS:.0}ms)")),
                        text(total_chatter.to_string())
                            .size(18)
                            .font(theme::FONT_BOLD)
                            .color(if total_chatter > 0 {
                                theme::RED
                            } else {
                                theme::GREEN
                            }),
                    ]
                    .width(Length::FillPortion(1)),
                    column![
                        caption(format!("RAPID FLUTTER ({CHATTER_MS:.0}-{FLUTTER_MS:.0}ms)")),
                        text(total_flutter.to_string())
                            .size(18)
                            .font(theme::FONT_BOLD)
                            .color(if total_flutter > 0 {
                                theme::YELLOW
                            } else {
                                theme::WHITE
                            }),
                    ]
                    .width(Length::FillPortion(1)),
                    column![
                        caption("SIMULTANEOUS PRESSES (NKRO)"),
                        text(self.simultaneous_press_count.to_string())
                            .size(18)
                            .font(theme::FONT_BOLD),
                    ]
                    .width(Length::FillPortion(1)),
                ]
                .spacing(14),
                row![
                    checkbox(self.sound_enabled)
                        .label(format!(
                            "Audio beep alert on switch chatter (<{CHATTER_MS:.0}ms)"
                        ))
                        .on_toggle(|v| Message::Diagnostics(DiagnosticsMessage::ToggleSound(v))),
                    Space::new().width(Length::Fill),
                    muted("Global detection: Works in-game while playing osu! or any song.")
                        .size(12),
                ]
                .align_y(Alignment::Center),
            ]
            .spacing(12),
        )
        .padding(16)
        .width(Length::Fill)
        .style(theme::card);

        let mut events_col = column![row![
            text("Live Switch Event Timeline")
                .size(14)
                .font(theme::FONT_BOLD),
            Space::new().width(Length::Fill),
            muted(format!("{} recent events", self.event_log.len())).size(11),
        ]
        .align_y(Alignment::Center)]
        .spacing(6);

        if self.event_log.is_empty() {
            events_col = events_col.push(
                muted("No switch activity recorded yet. Tap Key 1 or Key 2 to test.").size(12),
            );
        } else {
            for (severity, line) in self.event_log.iter().rev().take(10) {
                let color = match severity {
                    Severity::Bad => theme::RED,
                    Severity::Warn => theme::YELLOW,
                    Severity::Released => theme::MUTED,
                    Severity::Normal => theme::WHITE,
                };
                events_col = events_col.push(text(line).size(12).color(color));
            }
        }

        let event_card = container(events_col)
            .padding(14)
            .width(Length::Fill)
            .style(theme::card);

        column![
            cards,
            summary_card,
            view_he_health(app),
            self.view_he_monitor(
                app.device_info.as_ref().is_some_and(|i| i.he_calibration),
                crate::keys::key_count(app),
            ),
            event_card
        ]
        .spacing(14)
        .into()
    }

    /// The pad's own judgement of each HE press, from the HE debug log
    /// Nothing at all unless the pad runs an HE module (`he_active`) or the
    /// debug log is live: an MX pad shows no HE card
    fn view_he_monitor(&self, he_active: bool, key_count: usize) -> Element<'_, Message> {
        let live = self
            .he_alive
            .is_some_and(|at| at.elapsed() < Duration::from_secs(3));
        if live && self.he_mx {
            return self.view_mx_monitor(key_count);
        }
        if !he_active && !live {
            return Space::new().height(0).into();
        }
        let status = if live {
            text("● Following the pad's HE debug log")
                .size(12)
                .color(theme::GREEN)
        } else {
            text(
                "○ No HE debug data: needs the HE debug firmware (+hedebug) and the daemon running",
            )
            .size(12)
            .color(theme::MUTED)
        };
        let key_row = |i: usize, c: &HeKeyCounts| {
            monitor_row(
                i,
                format!("{} presses checked", c.presses),
                [
                    monitor_count("PHANTOM (JUMP)", c.phantoms, theme::RED),
                    monitor_count("PHANTOM (< 8 ms)", c.short, theme::RED),
                    monitor_count("DOUBLE PRESS (< 25 ms)", c.repress, theme::YELLOW),
                ],
            )
        };
        let rows = column(
            self.he
                .iter()
                .take(key_count.clamp(2, 3))
                .enumerate()
                .map(|(i, c)| key_row(i, c)),
        )
        .spacing(10);
        container(
            column![
                row![
                    text("HE Phantom & Double-Press Monitor")
                        .size(15)
                        .font(theme::FONT_BOLD),
                    Space::new().width(Length::Fill),
                    status,
                ]
                .align_y(Alignment::Center),
                muted(
                    "Judged on the pad from its own readings, so it catches presses too short for the \
                     tester above. A phantom is a press made by a one-frame jump from a steady reading; a \
                     double press is a key pressed again within 25 ms of its release. Works during maps."
                )
                .size(12),
                rows,
            ]
            .spacing(10),
        )
        .padding(16)
        .width(Length::Fill)
        .style(theme::card)
        .into()
    }

    /// The MX half of the same log: taps the pad dropped, from its own pin sampler
    fn view_mx_monitor(&self, key_count: usize) -> Element<'_, Message> {
        let key_row = |i: usize, c: &HeKeyCounts| {
            monitor_row(
                i,
                format!("{} taps sent", c.presses),
                [
                    monitor_count("MISSED (NOT SENT)", c.missed, theme::RED),
                    monitor_count("STUCK (RELEASE LATE)", c.stuck, theme::RED),
                    monitor_count("LATE (> 3 ms)", c.late, theme::YELLOW),
                    monitor_count("GHOST TAP (< 8 ms)", c.short, theme::RED),
                ],
            )
        };
        let rows = column(
            self.he
                .iter()
                .take(key_count.clamp(2, 3))
                .enumerate()
                .map(|(i, c)| key_row(i, c)),
        )
        .spacing(10);
        container(
            column![
                row![
                    text("MX Missed-Tap Monitor").size(15).font(theme::FONT_BOLD),
                    Space::new().width(Length::Fill),
                    text("● Following the pad's MX debug log")
                        .size(12)
                        .color(theme::GREEN),
                ]
                .align_y(Alignment::Center),
                muted(
                    "The pad reads its switch pins every millisecond and compares them with what it sent. \
                     Missed: a switch closed for 3 ms or more and no press went out. Keys off: the module \
                     check lost the MX module and turned both keys off. Works during maps."
                )
                .size(12),
                row![
                    caption("KEYS OFF (MODULE CHECK)"),
                    text(self.keys_off.to_string())
                        .size(18)
                        .font(theme::FONT_BOLD)
                        .color(if self.keys_off > 0 { theme::RED } else { theme::GREEN }),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                rows,
            ]
            .spacing(10),
        )
        .padding(16)
        .width(Length::Fill)
        .style(theme::card)
        .into()
    }

    /// What is connected and what was measured. Nothing here is a fixed
    /// claim: every line is the state now or a number taken on this machine.
    fn view_connection<'a>(&'a self, app: &'a App) -> Element<'a, Message> {
        let info = app.device_info.as_ref();
        let known = |v: Option<&str>| v.filter(|s| !s.is_empty()).unwrap_or("-").to_string();

        let ping_text = if self.ping_in_progress {
            "Measuring…".to_string()
        } else if let Some(ms) = self.last_ping_ms {
            format!("{ms:.2} ms there and back")
        } else {
            "Not measured yet".to_string()
        };

        let status_card = container(
            column![
                text("Connection").size(16).font(theme::FONT_BOLD),
                line(
                    "OPad service",
                    if app.link.online() {
                        "Running"
                    } else {
                        "Not running"
                    }
                ),
                line(
                    "Pad",
                    if app.device_connected {
                        "Connected"
                    } else if app.incompatible.is_some() {
                        "Connected, needs an update"
                    } else {
                        "Not connected"
                    }
                ),
                line(
                    "osu! (tosu)",
                    if app.tosu_connected && app.tosu_offsets_missing.is_some() {
                        "Connected, cannot read this osu! version yet"
                    } else if app.tosu_connected {
                        "Connected"
                    } else {
                        "Not connected"
                    }
                ),
                line("Pad ID", known(info.map(|i| i.device_id.as_str()))),
                line("Board", known(info.map(|i| i.board_profile.as_str()))),
                line("Firmware", known(info.map(|i| i.firmware_version.as_str()))),
                row![
                    muted("App to service").size(14).width(180),
                    text(ping_text).size(14),
                    Space::new().width(12),
                    button(text("Measure").size(13))
                        .padding([4, 12])
                        .style(theme::secondary)
                        .on_press_maybe(
                            (!self.ping_in_progress)
                                .then_some(Message::Diagnostics(DiagnosticsMessage::PingDaemon))
                        ),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(10),
        )
        .padding(16)
        .width(Length::Fill)
        .style(theme::card);

        // Linux: tosu can only read osu! if ptrace allows it
        let yama_card: Option<Element<'a, Message>> = match cached_ptrace_access() {
            opad_tosu::PtraceAccess::Blocked { scope, fix }
            | opad_tosu::PtraceAccess::Unknown { scope, fix } => Some(
                container(
                    column![
                        text("tosu may not be allowed to read osu!")
                            .size(15)
                            .font(theme::FONT_BOLD)
                            .color(theme::RED),
                        text(format!(
                            "This Linux only lets a program read its own children's memory \
                             (ptrace_scope is {scope}), and osu! is not tosu's child: the pad \
                             would get no map data."
                        ))
                        .size(13),
                        text(format!("To fix it: {fix}"))
                            .size(13)
                            .font(theme::FONT_BOLD)
                            .color(theme::YELLOW),
                    ]
                    .spacing(8),
                )
                .padding(14)
                .width(Length::Fill)
                .style(|t| {
                    let mut s = theme::card(t);
                    s.border = Border {
                        color: theme::RED,
                        width: 1.0,
                        radius: 8.0.into(),
                    };
                    s
                })
                .into(),
            ),
            _ => None,
        };

        let mut cards: Vec<Element<'a, Message>> = Vec::new();
        if let Some(y) = yama_card {
            cards.push(y);
        }
        cards.push(status_card.into());
        column(cards).spacing(14).into()
    }

    fn view_board_test<'a>(&'a self, app: &'a App) -> Element<'a, Message> {
        let can_run = app.device_connected && !self.board_test_running && !self.magnet_running;
        let run_label = if self.board_test_running {
            "Testing…"
        } else if self.board_test.is_some() {
            "Run again"
        } else {
            "Run the board test"
        };
        let run_btn = button(text(run_label).size(13))
            .padding([8, 16])
            .style(theme::primary)
            .on_press_maybe(
                can_run.then_some(Message::Diagnostics(DiagnosticsMessage::RunBoardTest)),
            );

        let intro = container(
            column![
                text("Board test").size(16).font(theme::FONT_BOLD),
                muted(
                    "The pad checks its own wiring: which module answers on the carrier's \
                     connector and which way round its cable is, whether each key line reaches \
                     the module, and whether the spare connector pins are shorted. On a Hall \
                     Effect V3 module it also tests the ADC and its SPI link (answer, register \
                     writes, signal margin, supply) and each sensor's rest level and noise, then \
                     offers a magnet test. Release every key while it runs. Not available during \
                     a map."
                )
                .size(12),
                row![
                    run_btn,
                    Space::new().width(12),
                    if app.device_connected {
                        muted("Takes a fraction of a second.").size(12)
                    } else {
                        muted("Connect the pad first.").size(12)
                    },
                ]
                .align_y(Alignment::Center),
            ]
            .spacing(10),
        )
        .padding(16)
        .width(Length::Fill)
        .style(theme::card);

        let mut page = column![intro].spacing(16);
        match &self.board_test {
            None => {}
            Some(Err(e)) => {
                page = page.push(
                    container(text(e.clone()).size(13).color(theme::RED))
                        .padding(16)
                        .width(Length::Fill)
                        .style(theme::card),
                )
            }
            Some(Ok(report)) => {
                page = page.push(board_test_results(report, self.magnet.as_ref()));
                if let Some(m) = board_test_measurements(report) {
                    page = page.push(m);
                }
                if has_sensors(report) {
                    page = page.push(self.view_magnet_test(app));
                }
            }
        }

        let he_v3 = matches!(&self.board_test, Some(Ok(r)) if r.he_adc.is_some());
        let press_hint = container(
            column![
                text("Then press each key").size(15).font(theme::FONT_BOLD),
                muted(if he_v3 {
                    "The magnet test proves each sensor sees its key's magnet. Press each key \
                     on the Key test tab: each must light its own card, on its own."
                } else {
                    "The test proves the lines are connected, not that the switches work. Press \
                     each key on the Key test tab: Key 1 must light the left card and Key 2 \
                     the right one, each on its own."
                })
                .size(12),
            ]
            .spacing(6),
        )
        .padding(16)
        .width(Length::Fill)
        .style(theme::card);

        page.push(press_hint).push(self.view_restart(app)).into()
    }

    fn view_magnet_test<'a>(&'a self, app: &'a App) -> Element<'a, Message> {
        let button_row: Element<'a, Message> = if self.magnet_running {
            button(text("Stop").size(13))
                .padding([8, 16])
                .style(theme::secondary)
                .on_press(Message::Diagnostics(DiagnosticsMessage::StopMagnetTest))
                .into()
        } else {
            let label = if self.magnet.is_some() {
                "Start Again"
            } else {
                "Start Magnet Test"
            };
            button(text(label).size(13))
                .padding([8, 16])
                .style(theme::primary)
                .on_press_maybe(
                    (app.device_connected && !self.board_test_running)
                        .then_some(Message::Diagnostics(DiagnosticsMessage::StartMagnetTest)),
                )
                .into()
        };

        let mut body = column![
            text("Magnet test").size(15).font(theme::FONT_BOLD),
            muted(format!(
                "Hold a magnet (a key's own, or any small one) over key 1, then key 2, then key \
                 3, a few millimetres above the sensor. Each sensor must move at least {:.0} \
                 codes (about 0.2 V) while the others stay put. It stops by itself once all \
                 three have seen it.",
                board_test::MAGNET_MOVE_CODES
            ))
            .size(12),
            button_row,
        ]
        .spacing(10);

        if let (Some(test), Some(report)) = (&self.magnet, &self.magnet_last) {
            if let Some(adc) = &report.he_adc {
                let base = test.baseline().unwrap_or(&[]);
                for (i, c) in adc.channels.iter().enumerate().take(3) {
                    let start = base.get(i).copied().unwrap_or(c.mean());
                    body = body.push(sensor_bar(i, c.mean(), start, test.key(i)));
                }
            }
            if test.done() {
                body = body.push(text("All three sensors see the magnet.").size(12).color(
                    if test.checks().iter().all(|c| c.status == CheckStatus::Pass) {
                        theme::GREEN
                    } else {
                        theme::YELLOW
                    },
                ));
            }
        }
        if let Some(e) = &self.magnet_error {
            body = body.push(text(e.clone()).size(12).color(theme::RED));
        }

        container(body)
            .padding(16)
            .width(Length::Fill)
            .style(theme::card)
            .into()
    }

    fn view_restart<'a>(&'a self, app: &'a App) -> Element<'a, Message> {
        let can_run = app.device_connected && !self.restart_running;
        let restart_btn = button(text("Restart pad").size(13))
            .padding([8, 16])
            .style(theme::secondary)
            .on_press_maybe(
                can_run.then_some(Message::Diagnostics(DiagnosticsMessage::RestartPad)),
            );
        let status: Element<'a, Message> = match &self.restart {
            _ if !app.device_connected => muted("Connect the pad first.").size(12).into(),
            None => Space::new().width(0).into(),
            Some(Ok(())) => muted("Restarting; it reconnects in a few seconds.")
                .size(12)
                .into(),
            Some(Err(e)) => text(e.clone()).size(12).color(theme::RED).into(),
        };
        container(
            column![
                text("Restart the pad").size(15).font(theme::FONT_BOLD),
                muted(
                    "The pad picks its key input (MX or Hall Effect) when it starts. After \
                     swapping the input module, restart it here or replug its USB cable. It \
                     saves its counters first, and waits until no map is being played."
                )
                .size(12),
                row![restart_btn, Space::new().width(12), status].align_y(Alignment::Center),
            ]
            .spacing(10),
        )
        .padding(16)
        .width(Length::Fill)
        .style(theme::card)
        .into()
    }

    fn view_export_bundle<'a>(&'a self, app: &'a App) -> Element<'a, Message> {
        let bundle_json = generate_diagnostic_bundle(app, self);

        let preview_snippet: String = bundle_json
            .lines()
            .take(22)
            .collect::<Vec<&str>>()
            .join("\n");

        let log_bytes = opad_model::paths::data_dir()
            .map(|dir| crate::report::debug_log_bytes(&dir))
            .unwrap_or(0);
        let log_line = if log_bytes > 0 {
            format!(
                "The debug firmware's recording is added to it: {} on this PC{}.",
                crate::report::human_size(log_bytes),
                if log_bytes > crate::report::DEBUG_LOG_MAX {
                    ", the newest 40 MB of it"
                } else {
                    ""
                }
            )
        } else {
            "With the debug firmware below, what the pad records is added to it.".to_string()
        };

        let export_card = container(
            column![
                text("Report").size(16).font(theme::FONT_BOLD),
                muted(
                    "One .zip with the pad's version and board, its settings and counters, the \
                     key test's numbers and the latest log lines. Attach it to a bug report: \
                     GitHub takes it as it is."
                )
                .size(14),
                muted(log_line).size(13),
                row![
                    button(text("Save report…").size(14).font(theme::FONT_BOLD))
                        .padding([10, 20])
                        .style(theme::primary)
                        .on_press(Message::SaveDiagnosticBundle),
                    Space::new().width(12),
                    button(text("Copy summary").size(14))
                        .padding([10, 20])
                        .style(theme::secondary)
                        .on_press(Message::CopyDiagnosticBundle),
                    Space::new().width(12),
                    button(text("Report a bug on GitHub").size(14))
                        .padding([10, 20])
                        .style(theme::secondary)
                        .on_press(Message::OpenBugForm),
                ]
                .align_y(Alignment::Center),
                muted(
                    "The bug form opens with the summary filled in. Drag the saved .zip into \
                     its \"Report file\" box. An issue is public, and so is what you attach."
                )
                .size(12),
                Space::new().height(8),
                caption("WHAT IS IN IT"),
                container(
                    scrollable(
                        text(format!("{}\n...", preview_snippet))
                            .size(11)
                            .color(theme::MUTED)
                    )
                    .width(Length::Fill)
                )
                .padding(12)
                .width(Length::Fill)
                .height(240)
                .style(theme::card),
            ]
            .spacing(12),
        )
        .padding(20)
        .width(Length::Fill)
        .style(theme::card);

        column![export_card, view_debug_firmware(app)]
            .spacing(14)
            .into()
    }
}

/// The debug build of the pad's firmware: install it, reproduce the problem,
/// save the report, go back (`opad_update::firmware::plan_switch`)
fn view_debug_firmware(app: &App) -> Element<'_, Message> {
    let offer = app.firmware_offer.as_ref();
    let build = offer.and_then(|o| o.debug.as_ref());
    let blocked = offer.is_some_and(|o| !o.blockers.is_empty());
    let on_debug = build.is_some_and(|b| b.installed) || app.on_debug_firmware();

    let state = if on_debug {
        text("● Installed: the pad is recording")
            .size(12)
            .color(theme::YELLOW)
    } else {
        text("○ Not installed").size(12).color(theme::MUTED)
    };
    let mut col = column![
        row![
            text("Debug Firmware").size(16).font(theme::FONT_BOLD),
            Space::new().width(Length::Fill),
            state,
        ]
        .align_y(Alignment::Center),
        muted(
            "For a problem with the keys that a report alone does not explain: a wrong press, \
             a missed one, a key that lets go. The debug firmware records every press with \
             what the pad read just before it. It adds latency, so it is for finding the \
             problem, not for playing."
        )
        .size(14),
        muted(
            "1. Install it.  2. Use the pad until the problem happens again.  \
             3. Save the report above.  4. Go back to the normal firmware."
        )
        .size(13),
    ]
    .spacing(10);

    let (label, job, version) = if on_debug {
        (
            "Back to normal firmware…",
            FirmwareJob::Normal,
            build.and_then(|b| b.leave.as_ref()),
        )
    } else {
        (
            "Install debug firmware…",
            FirmwareJob::Debug,
            build.and_then(|b| b.install.as_ref()),
        )
    };
    let ready = version.is_some() && !blocked;
    col = col.push(
        row![
            button(text(label).size(14).font(theme::FONT_BOLD))
                .padding([10, 20])
                .style(if on_debug {
                    theme::primary
                } else {
                    theme::secondary
                })
                .on_press_maybe(ready.then_some(Message::PromptFirmwareBuild(job))),
            Space::new().width(12),
            muted(match version {
                Some(v) => format!("Installs {v}"),
                None => String::new(),
            })
            .size(13),
        ]
        .align_y(Alignment::Center),
    );
    // Why the button is off, in the service's own words
    let why_not: Vec<String> = match (offer, build) {
        (None, _) => vec!["Waiting for the OPad service.".to_string()],
        (Some(_), None) => {
            vec!["The OPad service is older than this window; restart OPad.".to_string()]
        }
        // The blockers already say "not during a map" and "no pad"
        (Some(o), Some(b)) if version.is_none() && o.blockers.is_empty() => {
            b.unavailable.iter().cloned().collect()
        }
        (Some(o), Some(_)) => o.blockers.clone(),
    };
    for line in why_not {
        col = col.push(text(line).size(12).color(theme::YELLOW));
    }
    if let Some(b) = build.filter(|b| b.installed) {
        if b.leaving_by_itself {
            col = col.push(
                muted(
                    "Two newer firmware versions are out: OPad installs the normal firmware \
                     by itself once the pad is unused.",
                )
                .size(12),
            );
        } else if let Some(newer) = &b.held_back {
            col = col.push(
                muted(format!(
                    "Firmware {newer} is out and was left alone. The version after it ends \
                     the debug firmware."
                ))
                .size(12),
            );
        }
    }
    container(col)
        .padding(20)
        .width(Length::Fill)
        .style(theme::card)
        .into()
}

/// The facts a bug report starts from (report.rs)
pub fn report_summary(app: &App) -> crate::report::Summary {
    let info = app.device_info.as_ref();
    let mut notes = Vec::new();
    let he_pad = info.is_some_and(|i| i.he_calibration);
    if let Some(cal) = app.he_calibration.as_ref().filter(|_| he_pad) {
        let keys = [
            ("K1", cal.key1_calibrated),
            ("K2", cal.key2_calibrated),
            ("K3", cal.key3_calibrated),
        ];
        let done: Vec<&str> = keys.iter().filter(|k| k.1).map(|k| k.0).collect();
        notes.push(format!(
            "Hall Effect calibrated: {}",
            if done.is_empty() {
                "no key".to_string()
            } else {
                done.join(" ")
            }
        ));
        if let Some(h) = &cal.health {
            let problems = h.problems();
            if problems.is_empty() {
                notes.push("Hall Effect readings: every reading arrived".to_string());
            }
            notes.extend(problems.into_iter().map(|p| format!("Hall Effect: {p}")));
        }
    }
    crate::report::Summary {
        app: env!("CARGO_PKG_VERSION").to_string(),
        os: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        service_running: app.link.online(),
        pad_connected: app.device_connected,
        firmware: info.map(|i| i.firmware_version.clone()),
        slot: info.and_then(|i| i.running_partition.clone()),
        board: info.map(|i| i.board_profile.clone()),
        module: info.map(|i| i.input_module.label().to_string()),
        keys: info.map_or(0, |i| i.key_count),
        notes,
    }
}

/// How the Hall Effect input has been doing since the pad started, from the
/// pad's own counters. Nothing on an MX pad or on firmware without them.
fn view_he_health(app: &App) -> Element<'_, Message> {
    let Some(h) = app.he_calibration.as_ref().and_then(|c| c.health) else {
        return Space::new().height(0).into();
    };
    let problems = h.problems();
    let verdict = if problems.is_empty() {
        text("● Every reading arrived").size(12).color(theme::GREEN)
    } else {
        text("● The pad lost readings").size(12).color(theme::RED)
    };
    let mut col = column![row![
        text("Hall Effect Readings").size(15).font(theme::FONT_BOLD),
        Space::new().width(Length::Fill),
        verdict,
    ]
    .align_y(Alignment::Center),]
    .spacing(8);
    for p in problems {
        col = col.push(text(p).size(12).color(theme::RED));
    }
    if h.mirrored_keys != 0 {
        col = col.push(
            muted(format!(
                "{}: the magnet faces the other way. The pad mirrors its readings, so it plays the same.",
                h.mirrored()
            ))
            .size(12),
        );
    }
    col = col.push(
        muted(format!(
            "Since the pad started: {} readings, {} damaged on the cable, {} key faults, {} stalls, \
             longest pause {:.1} ms.",
            h.frames,
            h.crc_errors + h.spi_errors,
            h.key_faults,
            h.stalls,
            h.max_gap_us as f32 / 1000.0
        ))
        .size(12),
    );
    container(col)
        .padding(16)
        .width(Length::Fill)
        .style(theme::card)
        .into()
}

fn status_color(s: CheckStatus) -> iced::Color {
    match s {
        CheckStatus::Pass => theme::GREEN,
        CheckStatus::Warn => theme::YELLOW,
        CheckStatus::Fail => theme::RED,
        CheckStatus::Skip => theme::MUTED,
    }
}

fn has_sensors(report: &BoardTestReport) -> bool {
    report
        .he_adc
        .as_ref()
        .is_some_and(|a| a.ran && !a.channels.is_empty())
}

/// Every check, the magnet test's too, under one heading per part of the board
fn board_test_results<'a>(
    report: &'a BoardTestReport,
    magnet: Option<&MagnetTest>,
) -> Element<'a, Message> {
    let mut checks = board_test::evaluate(report);
    if let Some(m) = magnet.filter(|_| has_sensors(report)) {
        checks.extend(m.checks());
    }
    let overall = board_test::overall(&checks);

    let mut rows = column![row![
        text("Result").size(15).font(theme::FONT_BOLD),
        Space::new().width(Length::Fill),
        text(overall.label().to_uppercase())
            .size(13)
            .font(theme::FONT_BOLD)
            .color(status_color(overall)),
    ]
    .align_y(Alignment::Center)]
    .spacing(12);

    let mut groups: Vec<CheckGroup> = checks.iter().map(|c| c.group).collect();
    groups.sort();
    groups.dedup();
    for group in groups {
        let in_group: Vec<&BoardCheck> = checks.iter().filter(|c| c.group == group).collect();
        let worst = in_group
            .iter()
            .map(|c| c.status)
            .max()
            .unwrap_or(CheckStatus::Skip);
        let passed = in_group
            .iter()
            .filter(|c| c.status == CheckStatus::Pass)
            .count();
        rows = rows.push(
            row![
                caption(group.label().to_uppercase()),
                Space::new().width(Length::Fill),
                text(format!("{passed}/{} passed", in_group.len()))
                    .size(11)
                    .color(status_color(worst)),
            ]
            .align_y(Alignment::Center),
        );
        for c in in_group {
            let mut detail = column![
                text(c.name).size(13).font(theme::FONT_BOLD),
                muted(c.detail.clone()).size(12),
            ]
            .spacing(2)
            .width(Length::Fill);
            if c.fix == Some(BoardFix::UseCarrierKeyPins) {
                detail = detail.push(
                    button(text("Set Key 1 = GPIO10, Key 2 = GPIO7").size(12))
                        .padding([4, 10])
                        .style(theme::secondary)
                        .on_press(Message::Diagnostics(DiagnosticsMessage::UseCarrierKeyPins)),
                );
            }
            rows = rows.push(
                row![
                    text(c.status.label().to_uppercase())
                        .size(12)
                        .font(theme::FONT_BOLD)
                        .color(status_color(c.status))
                        .width(48),
                    detail,
                ]
                .spacing(12),
            );
        }
    }

    if report.ran {
        let mv = |v: Option<u32>| v.map_or("—".to_string(), |v| format!("{v} mV"));
        rows = rows.push(
            caption(format!(
                "Measured: {} (at boot: {}) · ID {} / {} loaded · keys GPIO{} / GPIO{}{}",
                report.module.label(),
                report.boot_module.label(),
                mv(report.id_mv),
                mv(report.id_loaded_mv),
                report.key1_gpio,
                report.key2_gpio,
                if report.cable_reversed {
                    " · cable turned over"
                } else {
                    ""
                }
            ))
            .size(11),
        );
    }

    container(rows)
        .padding(16)
        .width(Length::Fill)
        .style(theme::card)
        .into()
}

/// The raw numbers behind the Hall Effect V3 checks: the SPI sweep and each sensor
fn board_test_measurements(report: &BoardTestReport) -> Option<Element<'_, Message>> {
    let adc = report.he_adc.as_ref().filter(|a| a.ran)?;
    let hex = |v: Option<u8>| v.map_or("—".to_string(), |v| format!("0x{v:02X}"));
    let mut body = column![
        text("Measurements").size(15).font(theme::FONT_BOLD),
        muted(format!(
            "ADC status {} after reset, {} after clearing, {} at the end · {} of {} register \
             writes wrong · offset calibration {}",
            hex(adc.status_after_reset),
            hex(adc.status_after_clear),
            hex(adc.status_end),
            adc.walk_mismatches,
            adc.walk_writes,
            if adc.cal_done { "done" } else { "not done" }
        ))
        .size(12),
        caption("SPI SIGNAL MARGIN (FIXED PATTERN 0xA5A)"),
    ]
    .spacing(8);

    let mut sweep = row![].spacing(8);
    for sp in &adc.speeds {
        let (label, color) = if sp.frames == 0 {
            ("not tried".to_string(), theme::MUTED)
        } else if sp.errors == 0 {
            (format!("0 / {}", sp.frames), theme::GREEN)
        } else {
            (format!("{} / {}", sp.errors, sp.frames), theme::RED)
        };
        sweep = sweep.push(
            container(
                column![
                    text(format!("{:.0} MHz", sp.sclk_hz as f64 / 1e6))
                        .size(13)
                        .font(theme::FONT_BOLD),
                    text(label).size(11).color(color),
                ]
                .spacing(2)
                .align_x(Alignment::Center),
            )
            .padding([6, 10])
            .width(Length::Fill)
            .style(theme::outlined_card),
        );
    }
    body = body.push(sweep).push(caption("SENSORS AT REST"));

    for (i, c) in adc.channels.iter().enumerate() {
        body = body.push(
            row![
                text(format!("Key {}", i + 1))
                    .size(13)
                    .font(theme::FONT_BOLD)
                    .width(60),
                muted(format!("AIN{}", c.ain)).size(12).width(50),
                text(format!("{:.3} V", c.volts())).size(13).width(80),
                muted(format!("{:.0} codes", c.mean())).size(12).width(90),
                muted(format!("noise {:.2} rms", c.noise()))
                    .size(12)
                    .width(120),
                muted(format!(
                    "{}–{} ({} p-p)",
                    c.min,
                    c.max,
                    c.max.saturating_sub(c.min)
                ))
                .size(12),
            ]
            .align_y(Alignment::Center),
        );
    }

    Some(
        container(body)
            .padding(16)
            .width(Length::Fill)
            .style(theme::card)
            .into(),
    )
}

/// One sensor in the magnet test: where it reads now across the ADC's range,
/// how far it moved from rest, and whether it passed
fn sensor_bar<'a>(i: usize, now: f64, start: f64, state: MagnetKey) -> Element<'a, Message> {
    let full = board_test::HE_V3_FULL_SCALE;
    let filled = now.clamp(1.0, full - 1.0) as u16;
    let (mark, color) = match state {
        MagnetKey::Waiting { .. } => ("waiting", theme::MUTED),
        MagnetKey::Seen { .. } => ("seen", theme::GREEN),
        MagnetKey::Crosstalk { .. } => ("crosstalk", theme::YELLOW),
    };
    let bar_color = match state {
        MagnetKey::Waiting { .. } => theme::CYAN,
        _ => color,
    };
    let track = container(
        row![
            container(Space::new().height(10))
                .width(Length::FillPortion(filled))
                .style(move |_| container::Style {
                    background: Some(bar_color.into()),
                    border: Border {
                        radius: 3.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
            Space::new().width(Length::FillPortion(full as u16 - filled)),
        ]
        .width(Length::Fill),
    )
    .padding(2)
    .width(Length::Fill)
    .style(theme::outlined_card);
    row![
        text(format!("Key {}", i + 1))
            .size(13)
            .font(theme::FONT_BOLD)
            .width(60),
        track,
        text(format!("{:.3} V", now * board_test::HE_V3_AVDD_V / full))
            .size(12)
            .width(70),
        muted(format!("{:+.0}", now - start)).size(12).width(60),
        text(mark).size(12).color(color).width(80),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// Each log line carries its severity from where it is made: the MX
    /// monitor's findings are coloured like chatter, not like a press (D5-05)
    #[test]
    fn the_key_test_log_keeps_each_lines_severity() {
        let mut d = DiagnosticsState {
            sound_enabled: false,
            ..Default::default()
        };
        let last = |d: &DiagnosticsState| d.event_log.back().unwrap().0;
        d.handle_he_event(HeMonitorEvent::KeysOff {
            time: "t".into(),
            mv: 150,
        });
        assert_eq!(last(&d), Severity::Bad);
        d.handle_he_event(HeMonitorEvent::KeysOn {
            time: "t".into(),
            off_ms: 20,
        });
        assert_eq!(last(&d), Severity::Warn);
        for (finding, severity) in [
            (HeFinding::Missed { ms: 5 }, Severity::Bad),
            (HeFinding::Stuck { ms: 5 }, Severity::Bad),
            (HeFinding::Late { ms: 5 }, Severity::Warn),
        ] {
            d.handle_he_event(HeMonitorEvent::Found {
                key: 1,
                time: "t".into(),
                finding,
            });
            assert_eq!(last(&d), severity);
        }
        let t0 = Instant::now();
        d.handle_key_event_at(1, true, t0);
        assert_eq!(last(&d), Severity::Normal);
        d.handle_key_event_at(1, false, t0 + std::time::Duration::from_millis(50));
        assert_eq!(last(&d), Severity::Released);
        d.handle_key_event_at(1, true, t0 + std::time::Duration::from_millis(55));
        assert_eq!(last(&d), Severity::Bad, "chatter");
    }

    #[test]
    fn the_he_monitor_counts_key_three_apart() {
        let mut d = DiagnosticsState::default();
        d.handle_he_event(HeMonitorEvent::Press { key: 3 });
        d.handle_he_event(HeMonitorEvent::Found {
            key: 3,
            time: "t".into(),
            finding: HeFinding::Short { ms: 3 },
        });
        assert_eq!((d.he[2].presses, d.he[2].short), (1, 1));
        assert_eq!((d.he[1].presses, d.he[1].short), (0, 0));
    }
}
