//! The window: the sidebar, the title bar, the banners, the page, and the
//! notices and dialog over them

use crate::*;
use iced::widget::{column, row};

impl App {
    pub(crate) fn view(&self, _window: window::Id) -> Element<'_, Message> {
        let mut nav = column![].spacing(4);
        for (group, pages) in Page::GROUPS {
            nav = nav.push(container(theme::caption(group.to_uppercase())).padding(
                iced::Padding {
                    top: 10.0,
                    left: 14.0,
                    ..iced::Padding::ZERO
                },
            ));
            for (page, label) in pages {
                nav = nav.push(
                    button(text(*label).size(15))
                        .width(Length::Fill)
                        .padding([9, 14])
                        .style(theme::nav(self.page == *page))
                        .on_press(Message::Navigate(*page)),
                );
            }
        }

        // Pad, service and tosu, each with its state. A row opens the page
        // where that thing is looked after; nothing is started from here.
        let status_row = |on: bool,
                          label: &'static str,
                          state: &'static str,
                          target: Target|
         -> Element<'_, Message> {
            button(
                row![
                    container(Space::new().width(10).height(10)).style(theme::dot(on)),
                    text(label).size(13),
                    Space::new().width(Length::Fill),
                    theme::caption(state),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([5, 8])
            .style(theme::sidebar_status)
            .on_press(Message::Open(target))
            .into()
        };

        let sidebar = container(column![
            chrome::logo(),
            column![
                nav,
                Space::new().height(Length::Fill),
                if self.no_tray {
                    Element::from(
                        container(theme::caption(
                            "No system tray found: closing this window quits OPad. The pad keeps working.",
                        ))
                        .padding([6, 8]),
                    )
                } else {
                    Space::new().height(0).into()
                },
                status_row(
                    self.device_connected,
                    "Pad",
                    if self.device_connected {
                        "connected"
                    } else {
                        "offline"
                    },
                    Page::Pad.at(),
                ),
                status_row(
                    self.link.online(),
                    "Daemon",
                    if self.link.online() {
                        "running"
                    } else {
                        "offline"
                    },
                    Target {
                        page: Page::Troubleshooting,
                        section: Section::Trouble(troubleshooting::Tab::Connection),
                    },
                ),
                status_row(
                    self.tosu_connected,
                    "tosu",
                    if self.tosu_connected {
                        "connected"
                    } else {
                        "offline"
                    },
                    Target::OSU,
                ),
            ]
            .spacing(4)
            .padding(iced::Padding {
                top: 0.0,
                ..iced::Padding::new(18.0)
            }),
        ])
        .width(220)
        .height(Length::Fill)
        .style(chrome::sidebar(self.maximized));

        let page: Element<'_, Message> = match self.page {
            Page::Dashboard => pages::dashboard(self),
            Page::Stats => stats::view(self),
            Page::Keys => keys::view(self),
            Page::Screen => screen::view(self),
            Page::Designer => self.designer.view().map(Message::Designer),
            Page::Pad => pages::pad(self),
            Page::Settings => settings::view(self),
            Page::Troubleshooting => self.diagnostics.view(self),
        };

        // The window buttons' strip is above it, in the same colour
        let mut main = column![]
            .spacing(14)
            .padding(iced::Padding {
                top: 6.0,
                ..iced::Padding::new(24.0)
            })
            .width(Length::Fill)
            .height(Length::Fill);

        if !self.link.online() {
            let mut offline_actions = row![button(text("Start it").size(13))
                .padding([6, 12])
                .style(theme::primary)
                .on_press(Message::StartDaemon),]
            .spacing(8)
            .align_y(Alignment::Center);

            #[cfg(target_os = "linux")]
            {
                offline_actions = offline_actions.push(
                    button(text("Start it with my session").size(13))
                        .padding([6, 12])
                        .style(theme::secondary)
                        .on_press(Message::InstallSystemdService),
                );
            }
            // Same button, same message; on Windows it writes the Run value
            #[cfg(windows)]
            if !platform_windows::daemon_autostart_installed() {
                offline_actions = offline_actions.push(
                    button(text("Start it when I sign in").size(13))
                        .padding([6, 12])
                        .style(theme::secondary)
                        .on_press(Message::InstallSystemdService),
                );
            }

            main = main.push(
                container(
                    row![
                        text("OPad's service is not running. The pad still types; counting, its screen and its settings wait for the service.")
                            .size(14)
                            .color(theme::YELLOW)
                            .width(Length::Fill),
                        offline_actions,
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .padding([10, 16])
                .style(theme::banner),
            );
        }
        if self.storage_error.is_some() {
            main = main.push(
                container(
                    row![
                        text("OPad cannot open its data on this PC, so counters and backups are not being saved here. The pad keeps its own count. The details are in Troubleshooting, Logs.")
                            .size(14)
                            .color(theme::RED),
                    ]
                    .align_y(Alignment::Center),
                )
                .padding([10, 16])
                .style(theme::banner),
            );
        }
        if let Some(incompat) = &self.incompatible {
            let (message, fix) = incompatible_banner(incompat, self.firmware_offer.as_ref());
            let mut line = row![text(message)
                .size(14)
                .color(theme::YELLOW)
                .width(Length::Fill)]
            .spacing(12)
            .align_y(Alignment::Center);
            match fix {
                IncompatibleFix::UpdatePad => {
                    line = line.push(
                        button(text("Update the pad").size(13))
                            .style(theme::primary)
                            .on_press(Message::PromptFirmwareConsent),
                    );
                }
                IncompatibleFix::OpenUpdates => {
                    line = line.push(
                        button(text("Open Updates").size(13))
                            .style(theme::secondary)
                            .on_press(Message::Open(Target::UPDATES)),
                    );
                }
                IncompatibleFix::Wait => {}
            }
            main = main.push(container(line).padding([8, 14]).style(theme::banner));
        }
        if self.on_debug_firmware() && self.incompatible.is_none() {
            // Fixed while the pad runs the debug firmware: it costs latency,
            // and nothing else on screen says so
            let build = self.firmware_offer.as_ref().and_then(|o| o.debug.as_ref());
            let message = match build {
                Some(b) if b.leaving_by_itself => {
                    "The pad runs the debug firmware, which adds latency. Two newer firmware \
                     versions are out: OPad installs the normal one once the pad is unused."
                        .to_string()
                }
                Some(b) if b.held_back.is_some() => format!(
                    "The pad runs the debug firmware, which adds latency. Firmware {} is out; \
                     the version after it ends the debug firmware.",
                    b.held_back.as_deref().unwrap_or_default()
                ),
                _ => "The pad runs the debug firmware: it records every key press for a report \
                      and adds latency."
                    .to_string(),
            };
            let can_leave = build.is_some_and(|b| b.leave.is_some())
                && self
                    .firmware_offer
                    .as_ref()
                    .is_some_and(|o| o.blockers.is_empty());
            main = main.push(
                container(
                    row![
                        text(message)
                            .size(14)
                            .color(theme::YELLOW)
                            .width(Length::Fill),
                        button(text("Back to normal firmware").size(13))
                            .style(theme::primary)
                            .on_press_maybe(
                                can_leave
                                    .then_some(Message::PromptFirmwareBuild(FirmwareJob::Normal))
                            ),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .padding([8, 14])
                .style(theme::banner),
            );
        }
        if let Some(old_id) = &self.pending_replacement {
            main = main.push(
                container(
                    row![
                        text(format!(
                            "This looks like a new pad. Bring over the counts from your old pad ({old_id})?"
                        ))
                        .size(14)
                        .width(Length::Fill),
                        button(text("Yes, bring them over").size(13))
                            .style(theme::primary)
                            .on_press(Message::ResolveReplacement(true)),
                        Space::new().width(8),
                        button(text("Start from zero").size(13))
                            .style(theme::secondary)
                            .on_press(Message::ResolveReplacement(false)),
                    ]
                    .align_y(Alignment::Center),
                )
                .padding([8, 14])
                .style(theme::banner),
            );
        }
        if let Some(v) = self
            .updates
            .as_ref()
            .filter(|u| u.restart_required)
            .and_then(|u| u.pending_version.clone())
        {
            // §U-2: the update is installed (or, on Windows, waiting for the
            // next start) and these processes are still the old ones. Nothing
            // is restarted by itself; the button does it now.
            main = main.push(
                container(
                    row![
                        text(if cfg!(windows) {
                            format!("OPad {v} is ready and installs the next time OPad starts.")
                        } else {
                            format!("OPad {v} is installed and runs the next time OPad starts.")
                        })
                        .size(14)
                        .width(Length::Fill),
                        button(text("Restart OPad").size(13))
                            .style(theme::primary)
                            .on_press_maybe(
                                self.link.online().then_some(Message::RestartForUpdate)
                            ),
                    ]
                    .align_y(Alignment::Center),
                )
                .padding([8, 14])
                .style(theme::banner),
            );
        }
        if self.appimage_udev.is_some() {
            main = main.push(
                container(
                    row![
                        text(
                            "OPad is not allowed to talk to the pad yet: its permissions \
                             are not installed on this computer."
                        )
                        .size(14)
                        .width(Length::Fill),
                        button(text("Install (asks for your password)").size(13))
                            .style(theme::primary)
                            .on_press(Message::InstallUdevRule),
                    ]
                    .align_y(Alignment::Center),
                )
                .padding([8, 14])
                .style(theme::banner),
            );
        }
        if let Some(t) = &self.pending_takeover {
            // §W3-3: friction-light on purpose. One question, one recommended
            // answer; the other way round is one click further.
            main = main.push(
                container(
                    column![
                        text("This pad was set up on another computer. Use it here?").size(14),
                        text(format!(
                            "The pad's counts: {} / {}   ·   this computer's: {} / {}",
                            pages::grouped(t.device_key1),
                            pages::grouped(t.device_key2),
                            pages::grouped(t.pc_key1),
                            pages::grouped(t.pc_key2),
                        ))
                        .size(13)
                        .color(theme::MUTED),
                        Space::new().height(6),
                        row![
                            button(text("Use it here").size(13))
                                .style(theme::primary)
                                .on_press(Message::ResolveTakeover(true, true)),
                            Space::new().width(8),
                            button(text("Use this computer's counts instead").size(13))
                                .style(theme::secondary)
                                .on_press(Message::ResolveTakeover(true, false)),
                            Space::new().width(8),
                            button(text("Not now").size(13))
                                .style(theme::secondary)
                                .on_press(Message::ResolveTakeover(false, false)),
                        ]
                        .align_y(Alignment::Center),
                        Space::new().height(4),
                        text(
                            "Use it here keeps the pad's counts. Not now leaves the pad as it \
                             is: it still types, and OPad does not count or configure it."
                        )
                        .size(13)
                        .color(theme::MUTED),
                    ]
                    .spacing(2),
                )
                .padding([8, 14])
                .style(theme::banner),
            );
        }
        main = main.push(page);

        let body = row![
            sidebar,
            chrome::divider(),
            column![chrome::title_bar(self.maximized), main].width(Length::Fill)
        ];
        let framed = container(body)
            .padding(chrome::frame_width(self.maximized))
            .style(chrome::frame(self.maximized));
        let framed: Element<'_, Message> = if self.notices.is_empty() {
            framed.into()
        } else {
            stack![framed, notices_layer(&self.notices)].into()
        };

        if let Some(modal_box) = self.modal_box() {
            return modal_over(framed, modal_box, self.maximized);
        }

        if self.maximized {
            framed
        } else {
            stack![framed, chrome::resize_edges()].into()
        }
    }
}

/// The one thing to do about a pad the daemon left alone
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IncompatibleFix {
    /// Its firmware update is ready: ask for consent and flash it
    UpdatePad,
    /// Settings › Updates: the app is the old one, or no update is known yet
    OpenUpdates,
    /// Something is in the way right now, and the banner says what
    Wait,
}

/// The banner for a pad the daemon left alone because it speaks another pad
/// protocol than `opad_protocol::DEVICE_PROTOCOL_VERSION` (not the GUI-daemon
/// IPC version). Whichever side is the old one has to be updated before the
/// pad does anything here, so the banner says which, and offers it.
pub(crate) fn incompatible_banner(
    incompat: &opad_model::IncompatibleDevice,
    offer: Option<&opad_ipc::FirmwareOffer>,
) -> (String, IncompatibleFix) {
    let ours = opad_protocol::DEVICE_PROTOCOL_VERSION;
    let versions = format!("pad protocol {}, app {}", incompat.protocol_version, ours);
    if incompat.protocol_version > ours {
        return (
            format!(
                "This pad's firmware ({}) is newer than this OPad app understands ({versions}). \
                 Update OPad to use the pad here; it stays a working keyboard meanwhile.",
                incompat.firmware_version
            ),
            IncompatibleFix::OpenUpdates,
        );
    }
    let too_old = format!(
        "This pad's firmware ({}) is too old for this OPad app ({versions}). It stays a \
         working keyboard, but nothing else works until it is updated.",
        incompat.firmware_version
    );
    match offer {
        Some(offer) if !offer.blockers.is_empty() => (
            format!("{too_old} {}", offer.blockers.join(" ")),
            IncompatibleFix::Wait,
        ),
        Some(opad_ipc::FirmwareOffer {
            available: Some(available),
            consent_text: Some(_),
            ..
        }) => (
            format!("{too_old} Firmware {available} is ready."),
            IncompatibleFix::UpdatePad,
        ),
        _ => (
            format!("{too_old} Check for updates to get its firmware."),
            IncompatibleFix::OpenUpdates,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_incompatible_banner_offers_the_update_that_makes_the_pad_work() {
        let ours = opad_protocol::DEVICE_PROTOCOL_VERSION;
        let pad = |protocol_version| opad_model::IncompatibleDevice {
            firmware_version: "0.9.0".to_string(),
            protocol_version,
            device_id: "OPAD-OLD".to_string(),
            board_profile: String::new(),
            running_partition: None,
        };
        let offer = |available: Option<&str>, blockers: &[&str]| opad_ipc::FirmwareOffer {
            installed: Some("0.9.0".to_string()),
            available: available.map(str::to_string),
            consent_text: available.map(|_| "Do not unplug".to_string()),
            blockers: blockers.iter().map(|b| b.to_string()).collect(),
            ..Default::default()
        };

        // An old pad whose update is ready: one button flashes it
        let (text, fix) = incompatible_banner(&pad(ours - 1), Some(&offer(Some("1.1.0"), &[])));
        assert_eq!(fix, IncompatibleFix::UpdatePad);
        assert!(text.contains("too old"), "{text}");
        assert!(text.contains("1.1.0"), "{text}");
        // The pad's protocol and the one the daemon speaks, not the IPC version
        assert!(
            text.contains(&format!("pad protocol {}, app {ours}", ours - 1)),
            "{text}"
        );

        // Mid-map: said, not offered
        let (text, fix) = incompatible_banner(
            &pad(ours - 1),
            Some(&offer(Some("1.1.0"), &["Wait until the map ends."])),
        );
        assert_eq!(fix, IncompatibleFix::Wait);
        assert!(text.contains("map ends"), "{text}");

        // No update known yet: Updates is where "Check now" is
        assert_eq!(
            incompatible_banner(&pad(ours - 1), None).1,
            IncompatibleFix::OpenUpdates
        );
        assert_eq!(
            incompatible_banner(&pad(ours - 1), Some(&offer(None, &[]))).1,
            IncompatibleFix::OpenUpdates
        );

        // A pad newer than the app: it is the app that is updated, never the pad
        let (text, fix) = incompatible_banner(&pad(ours + 1), Some(&offer(Some("9.0.0"), &[])));
        assert_eq!(fix, IncompatibleFix::OpenUpdates);
        assert!(text.contains("Update OPad"), "{text}");
    }
}
