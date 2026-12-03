//! The window and the tray: the app lives in the tray, and opens a window
//! when asked or when there is no tray to live in

use crate::*;

/// The window's height when it opens
pub(crate) const WINDOW_HEIGHT: f32 = 860.0;

impl App {
    /// Opens the window because there is no tray to live in. A --tray start
    /// hides it again if a tray turns up later.
    pub(crate) fn open_fallback_window(&mut self) -> Task<Message> {
        let task = self.open_window();
        self.fallback_window = self.start_hidden;
        task
    }

    pub(crate) fn open_window(&mut self) -> Task<Message> {
        // Shown again (e.g. by a second launch): closing decides anew, and
        // the window is the user's now, not a stand-in for a missing tray
        self.exit_if_no_tray = false;
        self.fallback_window = false;
        if let Some(id) = self.window {
            return window::gain_focus(id);
        }
        let (id, open) = window::open(window::Settings {
            size: Size::new(1360.0, WINDOW_HEIGHT),
            min_size: Some(Size::new(1100.0, 700.0)),
            position: window::Position::Centered,
            exit_on_close_request: false,
            // Our own frame, title bar and resize edges (chrome.rs)
            decorations: false,
            transparent: true,
            #[cfg(target_os = "linux")]
            platform_specific: window::settings::PlatformSpecific {
                application_id: "opad".to_string(),
                ..Default::default()
            },
            #[cfg(not(target_os = "linux"))]
            platform_specific: Default::default(),
            ..Default::default()
        });
        self.window = Some(id);
        self.minimized = false;
        open.map(Message::WindowOpened)
    }

    pub(crate) fn tray_status(&self) -> tray::TrayStatus {
        tray::TrayStatus {
            daemon_online: self.link.online(),
            device_connected: self.device_connected,
            incompatible: self.incompatible.is_some(),
            last_sync_error: self.last_sync_error.clone(),
            is_playing_or_cooldown: matches!(
                self.mode,
                RuntimeMode::Playing | RuntimeMode::Cooldown
            ),
            tosu_connected: self.tosu_connected,
            total_presses: pages::total_presses(self),
            mode: pages::mode_words(self.mode).to_string(),
        }
    }

    /// The tray's status if it differs from what the tray shows, now noted
    /// as shown
    pub(crate) fn tray_status_changed(&mut self) -> Option<tray::TrayStatus> {
        let status = self.tray_status();
        if self.tray_shown.as_ref() == Some(&status) {
            return None;
        }
        self.tray_shown = Some(status.clone());
        Some(status)
    }

    pub(crate) fn update_tray(&mut self) {
        if self.tray.is_none() {
            return;
        }
        if let (Some(status), Some(handle)) = (self.tray_status_changed(), &self.tray) {
            tray::update(handle, status);
        }
    }
}

impl App {
    /// The window and the tray: opening, closing, resizing, and what the tray asks for
    pub(crate) fn update_shell(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::WindowOpened(_) => return self.poll(),
            Message::CloseRequested(id) => {
                // With no tray (or none found yet) closing may quit the app
                if self.tray_available != Some(true) && self.pad_dirty() {
                    // Asked over the dialog up, or not at all while a
                    // firmware update shows: the window stays either way
                    self.open_modal(Modal::Leave(Leave::Quit));
                    return Task::none();
                }
                match self.tray_available {
                    Some(true) => {}
                    // Nowhere to live without a window; exit cleanly to avoid zombie background process
                    Some(false) => return iced::exit(),
                    // Still probing: hide now, and exit only once it is known
                    // there is no tray to live in
                    None => self.exit_if_no_tray = true,
                }
                self.window = None;
                self.minimized = false;
                return window::close(id);
            }
            Message::TrayTimeout => {
                if self.tray_available.is_none() {
                    tracing::warn!("Tray host not detected within 2 seconds; showing the window while it is still probed");
                    // tray_available stays unknown: the tray stream may still
                    // start it, and its Started or Unavailable decides what
                    // closing the window does (D4-13)
                    if self.exit_if_no_tray {
                        // Closed during the probe: the tray stream's own
                        // verdict (Started or Unavailable, a few seconds at
                        // most) decides between hiding and exiting
                        return Task::none();
                    }
                    self.no_tray = true;
                    if self.window.is_none() {
                        return self.open_fallback_window();
                    }
                }
            }
            Message::ShowRequested(target) => {
                let open = self.open_window();
                return match target.as_deref().and_then(Target::from_token) {
                    Some(target) => Task::batch([open, self.go(target)]),
                    None => open,
                };
            }
            Message::Window(action) => {
                let Some(id) = self.window else {
                    return Task::none();
                };
                return match action {
                    chrome::WindowAction::Drag => window::drag(id),
                    chrome::WindowAction::ToggleMaximize => window::toggle_maximize(id),
                    chrome::WindowAction::Minimize => {
                        self.minimized = true;
                        window::minimize(id, true)
                    }
                    chrome::WindowAction::Close => self.update(Message::CloseRequested(id)),
                    chrome::WindowAction::Resize(direction) if !self.maximized => {
                        window::drag_resize(id, direction)
                    }
                    chrome::WindowAction::Resize(_) => Task::none(),
                };
            }
            Message::Resized(size) => {
                self.window_height = size.height;
                if let Some(id) = self.window {
                    return window::is_maximized(id).map(Message::Maximized);
                }
            }
            Message::Maximized(maximized) => self.maximized = maximized,
            Message::Focused(true) => self.minimized = false,
            // Minimised by the taskbar or a shortcut, not the title bar
            Message::Focused(false) => {
                if let Some(id) = self.window {
                    return window::is_minimized(id).map(Message::Minimized);
                }
            }
            Message::Minimized(Some(minimized)) => self.minimized = minimized,
            Message::Minimized(None) => {}
            Message::Tray(event) => match event {
                tray::TrayEvent::Started(handle) => {
                    self.tray = Some(handle);
                    // A new tray shows nothing yet
                    self.tray_shown = None;
                    self.tray_available = Some(true);
                    self.exit_if_no_tray = false;
                    // A late tray (retried in tray::stream): a --tray start
                    // goes back to living there
                    let hide = if self.fallback_window {
                        self.fallback_window = false;
                        self.window.take().map(window::close)
                    } else {
                        None
                    };
                    // The tray can come up after the 2 s fallback already fired
                    self.no_tray = false;
                    self.update_tray();
                    if let Some(hide) = hide {
                        return hide;
                    }
                }
                tray::TrayEvent::Unavailable => {
                    self.tray_available = Some(false);
                    if self.exit_if_no_tray {
                        return iced::exit();
                    }
                    self.no_tray = true;
                    if self.window.is_none() {
                        return self.open_fallback_window();
                    }
                }
                tray::TrayEvent::Action(tray::TrayAction::ShowWindow) => return self.open_window(),
                tray::TrayEvent::Action(tray::TrayAction::Open(page)) => {
                    let open = self.open_window();
                    return Task::batch([open, self.go(page.at())]);
                }
                tray::TrayEvent::Action(tray::TrayAction::StartDaemon) => {
                    return self.update(Message::StartDaemon)
                }
                tray::TrayEvent::Action(tray::TrayAction::SyncNow) => {
                    return self.update(Message::Sync)
                }
                tray::TrayEvent::Action(tray::TrayAction::Quit) => {
                    if !self.pad_dirty() {
                        return iced::exit();
                    }
                    self.open_modal(Modal::Leave(Leave::Quit));
                    return self.open_window();
                }
            },
            _ => {}
        }
        Task::none()
    }
}
