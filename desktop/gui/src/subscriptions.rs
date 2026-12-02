//! What the app listens to: the daemon's feed and what it is asked to
//! watch, the timers, the window, the tray and the keyboard

use crate::*;

/// How often the daemon looks for a change in what it sends the app
/// (`App::watches`). The pad and its counters; slower with the window closed,
/// when only the tray shows any of it.
pub(crate) const WATCH_STATUS_MS: u32 = 100;
pub(crate) const WATCH_STATUS_HIDDEN_MS: u32 = 1000;
/// tosu's live values: fast enough to follow a map, far below a redraw each
/// frame
pub(crate) const WATCH_UI_VALUES_MS: u32 = 250;
pub(crate) const WATCH_UPDATES_MS: u32 = 500;
/// Which tosu the daemon runs changes when one is picked (answered at once)
/// or installed; the daemon looks for it on disk each time
pub(crate) const WATCH_TOSU_SOURCE_MS: u32 = 2000;
pub(crate) const WATCH_FIRMWARE_MS: u32 = 1000;
pub(crate) const WATCH_STATS_MS: u32 = 500;
pub(crate) const WATCH_LOGS_MS: u32 = 250;
/// The live key view: the pad sends ~50 samples a second
pub(crate) const WATCH_HE_LIVE_MS: u32 = 20;

impl App {
    /// What the daemon is asked to send as it changes: the status always
    /// (the tray shows it too), the rest only while the window shows
    /// something that reads it
    pub(crate) fn watches(&self) -> Vec<opad_ipc::Watch> {
        let watch = |request, every_ms| opad_ipc::Watch { request, every_ms };
        let Some(page) = self.window.is_some().then_some(self.page) else {
            // Only the tray shows anything
            return vec![watch(IpcRequest::GetStatus, WATCH_STATUS_HIDDEN_MS)];
        };
        let mut watches = vec![
            watch(IpcRequest::GetStatus, WATCH_STATUS_MS),
            // "Restart to finish updating" shows on every page
            watch(IpcRequest::GetUpdateStatus, WATCH_UPDATES_MS),
        ];
        if matches!(page, Page::Dashboard | Page::Designer) {
            watches.push(watch(IpcRequest::GetUiValues, WATCH_UI_VALUES_MS));
        }
        // The debug firmware's banner, on every page, offers the way back
        if matches!(page, Page::Settings | Page::Pad | Page::Troubleshooting)
            || self.incompatible.is_some()
            || self.on_debug_firmware()
        {
            watches.push(watch(IpcRequest::GetFirmwareUpdate, WATCH_FIRMWARE_MS));
        }
        if page == Page::Stats {
            watches.push(watch(IpcRequest::GetTapStats, WATCH_STATS_MS));
        }
        if page == Page::Troubleshooting
            && self.diagnostics.active_tab == troubleshooting::Tab::Logs
        {
            // After what is already shown, or the newest entries for a
            // daemon this app has not read yet
            let logs = IpcRequest::GetLogEntries {
                since_seq: self.log_watch_since,
                limit: 200,
                level: None,
                source: None,
            };
            watches.push(watch(logs, WATCH_LOGS_MS));
        }
        if self.live_view_shown() {
            watches.push(watch(IpcRequest::GetHeLive, WATCH_HE_LIVE_MS));
        }
        if self.shows_tosu_source() {
            watches.push(watch(IpcRequest::GetTosuSource, WATCH_TOSU_SOURCE_MS));
        }
        watches
    }

    /// Settings, osu! connection: which tosu the daemon runs
    pub(crate) fn shows_tosu_source(&self) -> bool {
        self.window.is_some()
            && self.page == Page::Settings
            && self.settings_tab == settings::Tab::Osu
    }

    /// The Keys page's live switch view is on screen
    pub(crate) fn live_view_shown(&self) -> bool {
        self.window.is_some() && !self.minimized && self.page == Page::Keys && !self.cal.is_open()
    }

    /// Display frames are asked for only while a drawn stem still moves:
    /// each one rebuilds the whole window
    pub(crate) fn wants_frames(&self) -> bool {
        self.live_view_shown() && self.keys.is_animating()
    }

    /// The message a watched answer becomes: the one the same answer to a
    /// request would
    pub(crate) fn watched(&self, answer: IpcResponse) -> Option<Message> {
        Some(match answer {
            IpcResponse::Status { .. } => Message::Status(Ok(answer)),
            IpcResponse::UiValues(_) => Message::UiValues(Ok(answer)),
            IpcResponse::UpdateStatus { .. } => Message::UpdateStatus(Ok(answer)),
            IpcResponse::FirmwareUpdateOffer(_) => Message::FirmwareOffer(Ok(answer)),
            IpcResponse::TapStats(_) => Message::TapStats(Ok(answer)),
            IpcResponse::LogEntries { .. } => Message::Logs(Ok(answer)),
            IpcResponse::HeLive { .. } => {
                Message::Keys(keys::KeysMessage::Live(Box::new(Ok(answer))))
            }
            IpcResponse::TosuSource(_) => Message::TosuSource(Ok(answer)),
            // The answer to Subscribe itself, or a watch this daemon cannot
            // serve (`Error`): nothing to show
            _ => return None,
        })
    }

    /// Fetch what the open page shows, now. With the feed live that is a new
    /// connection, on which the daemon sends every answer afresh: a request
    /// beside the feed could arrive after a newer answer and stay on screen.
    /// Without it, only the status is asked: its answer means the daemon is
    /// back and starts the feed again, which brings the rest. Navigating and
    /// opening the window poll at once, so a page never waits a tick.
    pub(crate) fn poll(&mut self) -> Task<Message> {
        if !self.link.poll() {
            return Task::none();
        }
        Task::perform(ipc::request(IpcRequest::GetStatus), Message::Status)
    }

    pub(crate) fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions = vec![
            window::close_requests().map(Message::CloseRequested),
            window::resize_events().map(|(_, size)| Message::Resized(size)),
            iced::event::listen_with(|event, _, _| match event {
                iced::Event::Window(window::Event::Focused) => Some(Message::Focused(true)),
                iced::Event::Window(window::Event::Unfocused) => Some(Message::Focused(false)),
                _ => None,
            }),
            Subscription::run(tray::stream).map(Message::Tray),
            Subscription::run(single_instance::show_requests).map(Message::ShowRequested),
        ];
        // With the feed live the daemon sends what the timer would ask for
        if let Some(every) = self.link.poll_every(self.window.is_some()) {
            subscriptions.push(iced::time::every(every).map(|_| Message::Poll));
        }
        let feed = feed::Feed {
            attempt: self.link.feed_attempt(),
            watches: self.watches(),
        };
        subscriptions.push(Subscription::run_with(feed, feed::stream).map(Message::Feed));
        if self.window.is_some() && self.page == Page::Designer {
            subscriptions.push(self.designer.subscription().map(Message::Designer));
        }
        if !self.notices.is_empty() {
            subscriptions.push(iced::time::every(NOTICE_TICK).map(|_| Message::NoticeTick));
        }
        if self.window.is_some() && self.form.capturing.is_some() {
            subscriptions.push(iced::event::listen().filter_map(|event| match event {
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { key, .. }) => {
                    Some(Message::CaptureKeyPressed(key))
                }
                _ => None,
            }));
        }
        // The key test listens to the keyboard and the pad's own record
        if self.window.is_some()
            && self.page == Page::Troubleshooting
            && self.diagnostics.active_tab == troubleshooting::Tab::KeyTest
        {
            subscriptions.push(iced::event::listen().filter_map(|event| {
                if let iced::Event::Keyboard(key_event) = event {
                    match key_event {
                        iced::keyboard::Event::KeyPressed { key, .. } => {
                            Some(Message::DiagnosticsKeyEvent { key, is_down: true })
                        }
                        iced::keyboard::Event::KeyReleased { key, .. } => {
                            Some(Message::DiagnosticsKeyEvent {
                                key,
                                is_down: false,
                            })
                        }
                        _ => None,
                    }
                } else {
                    None
                }
            }));
            subscriptions.push(
                Subscription::run_with(
                    diagnostics::watched_keys(self.saved_key_usages(), keys::key_count(self)),
                    diagnostics::switch_input_stream,
                )
                .map(Message::Diagnostics),
            );
            // The HE debug firmware's own record of each press (he_monitor.rs)
            subscriptions.push(
                Subscription::run(he_monitor::stream)
                    .map(|e| Message::Diagnostics(diagnostics::DiagnosticsMessage::He(e))),
            );
        }
        if self.live_view_shown() {
            // The live switch view: the feed brings the pad's ~50 samples/s,
            // and the stems are redrawn every display frame while they glide
            if self.wants_frames() {
                subscriptions
                    .push(window::frames().map(|at| Message::Keys(keys::KeysMessage::Frame(at))));
            }
        }
        if self.window.is_some() && self.page == Page::Keys && self.cal.is_open() {
            subscriptions.push(
                iced::time::every(Duration::from_millis(100)).map(|_| Message::PollCalibration),
            );
        }
        Subscription::batch(subscriptions)
    }
}
