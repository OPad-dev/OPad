//! The Logs tab's model: the daemon's entries and the app's own, what Clear
//! and the filters leave, and the cursor the daemon is read from

use crate::*;

/// What tells two log entries apart: the daemon numbers each run from 1
pub(crate) type LogKey = (LogSource, u64, jiff::Timestamp);

pub(crate) fn log_key(entry: &LogEntry) -> LogKey {
    (entry.source, entry.seq, entry.ts)
}

/// The daemon log cursor after a GetLogEntries reply. The daemon returns the
/// first `limit` entries after the cursor, so the cursor moves to the last
/// one received, never to `latest_seq`, which would skip the rest of a capped
/// reply. An empty reply means nothing newer is left: `latest_seq` is adopted,
/// which also follows a restarted daemon numbering from 1 again.
pub(crate) fn next_log_cursor(cursor: u64, entries: &[LogEntry], latest_seq: u64) -> u64 {
    match entries.last() {
        Some(last) => last.seq,
        None if latest_seq > 0 => latest_seq,
        None => cursor,
    }
}

pub(crate) async fn save_logs_dialog(content: String) -> Result<String, String> {
    let file = rfd::AsyncFileDialog::new()
        .set_file_name("opad.log")
        .add_filter("Log file", &["log", "txt"])
        .save_file()
        .await
        .ok_or_else(String::new)?;
    std::fs::write(file.path(), content).map_err(|e| format!("Save failed: {}", e))?;
    Ok(file.path().display().to_string())
}

impl App {
    pub(crate) fn log_event(
        &mut self,
        source: LogSource,
        level: LogLevel,
        target: impl Into<String>,
        message: impl Into<String>,
    ) {
        self.local_log_seq = self.local_log_seq.saturating_add(1);
        let entry = LogEntry::new(self.local_log_seq, source, level, target, message);
        self.log_keys.insert(log_key(&entry));
        self.logs.push(entry);
        self.prune_logs();
    }

    /// The logs watch starts after what is shown, each time Logs opens
    pub(crate) fn start_log_watch(&mut self) {
        if self.page == Page::Troubleshooting
            && self.diagnostics.active_tab == troubleshooting::Tab::Logs
        {
            self.log_watch_since = (self.latest_log_seq > 0).then_some(self.latest_log_seq);
        }
    }

    pub(crate) fn forget_log_cursor(&mut self) {
        self.latest_log_seq = 0;
        self.log_watch_since = None;
    }

    /// Whether Clear left this entry visible
    pub(crate) fn log_visible_after_clear(&self, entry: &LogEntry) -> bool {
        self.log_cleared_at.is_none_or(|t| entry.ts > t)
    }

    pub(crate) fn prune_logs(&mut self) {
        let cutoff = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(24);
        let before = self.logs.len();
        self.logs.retain(|e| e.ts >= cutoff);
        if self.logs.len() > 5000 {
            let excess = self.logs.len() - 5000;
            self.logs.drain(0..excess);
        }
        if self.logs.len() != before {
            self.log_keys = self.logs.iter().map(log_key).collect();
        }
    }

    /// The entries Logs shows, oldest first: after Clear, and through the
    /// level and source filters. Copy and Save take the same ones.
    pub(crate) fn visible_logs(&self) -> impl Iterator<Item = &LogEntry> {
        self.logs
            .iter()
            .filter(|e| self.log_visible_after_clear(e))
            .filter(|e| self.log_filter_level.is_none_or(|l| e.level >= l))
            .filter(|e| self.log_filter_source.is_none_or(|s| e.source == s))
    }

    pub(crate) fn formatted_visible_logs(&self) -> Vec<String> {
        self.visible_logs().map(|e| e.format_line()).collect()
    }
}

impl App {
    /// The Logs tab: entries from the daemon, filters, Clear, Copy and Save
    pub(crate) fn update_logs(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Logs(Ok(IpcResponse::LogEntries {
                entries,
                latest_seq,
            })) => {
                self.latest_log_seq = next_log_cursor(self.latest_log_seq, &entries, latest_seq);
                for entry in entries {
                    if self.log_keys.insert(log_key(&entry)) {
                        self.logs.push(entry);
                    }
                }
                self.prune_logs();
            }
            Message::FilterLogLevel(lvl) => {
                self.log_filter_level = lvl;
            }
            Message::FilterLogSource(src) => {
                self.log_filter_source = src;
            }
            Message::ClearLogs => {
                self.log_cleared_at = Some(jiff::Timestamp::now());
            }
            Message::CopyLogs => {
                let text = self.formatted_visible_logs().join("\n");
                return iced::clipboard::write(text);
            }
            Message::SaveLogs => {
                let text = self.formatted_visible_logs().join("\n");
                return Task::perform(save_logs_dialog(text), Message::LogsSaved);
            }
            Message::LogsSaved(res) => match res {
                Ok(path) => self.notify(Tone::Good, format!("Log saved to {path}")),
                Err(e) if e.is_empty() => {}
                Err(e) => self.fail("The log could not be saved.", e),
            },
            Message::ToggleAutoScroll => {
                self.log_auto_scroll = !self.log_auto_scroll;
            }
            _ => {}
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(seq: u64) -> LogEntry {
        LogEntry::new(seq, LogSource::Host, LogLevel::Info, "daemon", "x")
    }

    /// Daemon entries numbered `seqs`, logged at `at` minutes past the hour
    /// before the tests started
    fn logged(seqs: std::ops::RangeInclusive<u64>, at: i64) -> Vec<LogEntry> {
        static BASE: std::sync::LazyLock<jiff::Timestamp> = std::sync::LazyLock::new(|| {
            jiff::Timestamp::now() - jiff::SignedDuration::from_hours(1)
        });
        let base = *BASE;
        seqs.map(|seq| LogEntry {
            ts: base
                + jiff::SignedDuration::from_mins(at)
                + jiff::SignedDuration::from_millis(seq as i64),
            ..entry(seq)
        })
        .collect()
    }

    fn log_reply(entries: Vec<LogEntry>, latest_seq: u64) -> Message {
        Message::Logs(Ok(IpcResponse::LogEntries {
            entries,
            latest_seq,
        }))
    }

    #[tokio::test]
    async fn a_restarted_daemons_logs_are_all_shown() {
        let (mut app, _) = App::new(true, None);
        app.logs.clear();
        let _ = app.update(log_reply(logged(1..=5, 0), 5));
        assert_eq!(app.logs.len(), 5);
        // The same entries again (a new subscription's first answer): shown once
        let _ = app.update(log_reply(logged(1..=5, 0), 5));
        assert_eq!(app.logs.len(), 5);

        // A daemon that started again numbers from 1
        let _ = app.update(log_reply(vec![], 3));
        assert_eq!(app.latest_log_seq, 3);
        let _ = app.update(log_reply(logged(1..=3, 10), 3));
        assert_eq!(
            app.logs.len(),
            8,
            "the new run's entries are not duplicates"
        );
    }

    #[tokio::test]
    async fn a_lost_feed_fetches_the_log_again_from_the_newest() {
        let (mut app, _) = App::new(true, None);
        app.link.set_start_tried();
        let _ = app.update(log_reply(logged(1..=50, 0), 50));
        assert_eq!(app.latest_log_seq, 50);
        // A daemon that started again and logged past the old cursor would
        // have its first 50 entries skipped
        let _ = app.update(Message::Feed(feed::Event::Lost("gone".into())));
        assert_eq!(app.latest_log_seq, 0);
    }

    #[tokio::test]
    async fn the_log_watch_starts_after_what_is_shown() {
        let (mut app, _) = App::new(true, None);
        let since = |app: &App| {
            app.watches().into_iter().find_map(|w| match w.request {
                IpcRequest::GetLogEntries { since_seq, .. } => Some(since_seq),
                _ => None,
            })
        };
        let _ = app.update(log_reply(logged(1..=7, 0), 7));
        app.window = Some(window::Id::unique());
        let _ = app.update(Message::Open(Target::LOGS));
        assert_eq!(since(&app), Some(Some(7)));
        // Stays put while the tab is open: the daemon moves its own cursor
        let _ = app.update(log_reply(logged(8..=9, 0), 9));
        assert_eq!(since(&app), Some(Some(7)));
    }

    #[test]
    fn the_log_cursor_follows_what_was_received() {
        // A reply capped at `limit`: the rest must still be fetched
        let capped: Vec<_> = (11..=13).map(entry).collect();
        assert_eq!(next_log_cursor(10, &capped, 500), 13);
        // Nothing newer: adopt the daemon's latest
        assert_eq!(next_log_cursor(13, &[], 13), 13);
        assert_eq!(next_log_cursor(0, &[], 0), 0);
        // A restarted daemon numbers from 1 again
        assert_eq!(next_log_cursor(900, &[], 4), 4);
    }
}
