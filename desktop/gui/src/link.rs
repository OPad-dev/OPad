//! The app's link to the daemon: whether it answers, whether its feed is
//! live, and when to start it (D4-31)

use std::time::Duration;

/// Whether the daemon answers
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkState {
    /// Nothing asked yet
    Unknown,
    /// The last status came back. `hold_start`: its feed ended while it was
    /// sending, so the first status that fails does not start it again.
    /// Whatever stops the daemon on purpose (an installer, the uninstaller)
    /// stops this app next, and a daemon started in between would outlive
    /// both.
    Online {
        hold_start: bool,
    },
    Offline {
        start: StartPolicy,
    },
}

/// What a failed status does about starting the daemon
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartPolicy {
    /// Nothing this time; the next failure starts it
    Hold,
    /// Start it now
    Now,
    /// Started once already; not again until it has answered
    Tried,
}

/// Where the daemon's answers come from
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedState {
    /// A connection is being made; the timer asks for the status meanwhile
    Starting,
    /// The daemon sends them as they change; the timer is off
    Live,
    /// The connection failed or ended; the timer asks for the status, and a
    /// new one is made once the daemon answers again
    Lost,
}

#[derive(Debug)]
pub struct DaemonLink {
    state: LinkState,
    feed: FeedState,
    /// Counts the connections made for the feed: raising it makes a new one
    feed_attempt: u32,
    /// The poll's status request has not come back yet: the next poll waits
    /// for it, so a daemon that stalls does not collect one request per tick
    /// (D4-05). Every request ends, answered or timed out.
    status_in_flight: bool,
    /// The GUI and the daemon were different versions after an update, and
    /// this run already restarted one of them to match
    version_fixed: bool,
}

impl Default for DaemonLink {
    fn default() -> Self {
        Self {
            state: LinkState::Unknown,
            feed: FeedState::Starting,
            feed_attempt: 0,
            status_in_flight: false,
            version_fixed: false,
        }
    }
}

impl DaemonLink {
    /// The daemon answered the last status
    pub fn online(&self) -> bool {
        matches!(self.state, LinkState::Online { .. })
    }

    pub fn feed(&self) -> FeedState {
        self.feed
    }

    pub fn feed_attempt(&self) -> u32 {
        self.feed_attempt
    }

    /// Fetch what the page shows, now. `true`: ask for the status. With the
    /// feed live a new connection is made instead, on which the daemon sends
    /// every answer afresh; a status already on its way is not asked again.
    pub fn poll(&mut self) -> bool {
        if self.feed == FeedState::Live {
            self.feed_attempt = self.feed_attempt.wrapping_add(1);
            return false;
        }
        if self.status_in_flight {
            return false;
        }
        self.status_in_flight = true;
        true
    }

    /// A status came back, answered or not
    pub fn status_returned(&mut self) {
        self.status_in_flight = false;
    }

    /// The daemon answered; `true` if it was not answering before. A lost
    /// feed is tried again.
    pub fn answered(&mut self) -> bool {
        let was_offline = !self.online();
        if self.feed == FeedState::Lost {
            self.feed = FeedState::Starting;
            self.feed_attempt = self.feed_attempt.wrapping_add(1);
        }
        self.state = LinkState::Online { hold_start: false };
        was_offline
    }

    /// The daemon did not answer; `true`: start it now
    pub fn unanswered(&mut self) -> bool {
        let start = match self.state {
            LinkState::Online { hold_start: true }
            | LinkState::Offline {
                start: StartPolicy::Hold,
            } => StartPolicy::Now,
            LinkState::Offline {
                start: StartPolicy::Tried,
            } => StartPolicy::Tried,
            LinkState::Unknown
            | LinkState::Online { hold_start: false }
            | LinkState::Offline {
                start: StartPolicy::Now,
            } => {
                self.state = LinkState::Offline {
                    start: StartPolicy::Tried,
                };
                return true;
            }
        };
        self.state = LinkState::Offline { start };
        false
    }

    pub fn feed_live(&mut self) {
        self.feed = FeedState::Live;
    }

    /// The feed's connection ended. Ask at once: this is how a daemon that
    /// went away shows. If it was sending, starting it again waits for the
    /// timer's next status.
    pub fn feed_lost(&mut self) {
        let hold = self.feed == FeedState::Live;
        self.state = match self.state {
            LinkState::Online { .. } => LinkState::Online { hold_start: hold },
            LinkState::Offline {
                start: StartPolicy::Tried,
            } => self.state,
            LinkState::Unknown if !hold => LinkState::Unknown,
            LinkState::Unknown | LinkState::Offline { .. } => LinkState::Offline {
                start: if hold {
                    StartPolicy::Hold
                } else {
                    StartPolicy::Now
                },
            },
        };
        self.feed = FeedState::Lost;
    }

    /// The versions differ after an update: `true` the first time in this
    /// run, when one of the two programs restarts to match
    pub fn take_version_fix(&mut self) -> bool {
        !std::mem::replace(&mut self.version_fixed, true)
    }

    /// Restart OPad: the versions are matched again after it
    pub fn allow_version_fix(&mut self) {
        self.version_fixed = false;
    }

    /// How often the timer asks for the status; `None` while the feed
    /// brings it
    pub fn poll_every(&self, window_open: bool) -> Option<Duration> {
        if self.feed == FeedState::Live {
            return None;
        }
        Some(Duration::from_millis(if !self.online() {
            2000
        } else if window_open {
            1000
        } else {
            3000
        }))
    }

    /// Tests: the daemon was started already, so a failed status does not
    /// start one
    #[cfg(test)]
    pub fn start_tried(&self) -> bool {
        self.state
            == LinkState::Offline {
                start: StartPolicy::Tried,
            }
    }

    #[cfg(test)]
    pub fn set_start_tried(&mut self) {
        self.state = LinkState::Offline {
            start: StartPolicy::Tried,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_daemon_at_start_is_started_once() {
        let mut link = DaemonLink::default();
        assert!(link.unanswered());
        assert!(!link.unanswered());
        assert!(!link.online());
        assert!(link.answered(), "back");
        assert!(!link.answered());
    }

    #[test]
    fn a_daemon_that_stops_sending_is_started_at_the_next_failure() {
        let mut link = DaemonLink::default();
        link.answered();
        link.feed_live();
        link.feed_lost();
        assert!(!link.unanswered(), "held: maybe an uninstaller");
        assert!(link.unanswered());
        assert!(!link.unanswered());
    }

    #[test]
    fn a_feed_that_never_was_live_does_not_hold_the_start() {
        let mut link = DaemonLink::default();
        link.feed_lost();
        assert!(link.unanswered());
    }

    #[test]
    fn the_timer_asks_only_while_the_feed_is_not_live() {
        let mut link = DaemonLink::default();
        assert_eq!(link.poll_every(true), Some(Duration::from_secs(2)));
        link.answered();
        assert_eq!(link.poll_every(true), Some(Duration::from_secs(1)));
        assert_eq!(link.poll_every(false), Some(Duration::from_secs(3)));
        link.feed_live();
        assert_eq!(link.poll_every(true), None);
        let attempt = link.feed_attempt();
        assert!(!link.poll(), "a new connection, not a request");
        assert_eq!(link.feed_attempt(), attempt + 1);
    }

    #[test]
    fn one_status_at_a_time() {
        let mut link = DaemonLink::default();
        assert!(link.poll());
        assert!(!link.poll());
        link.status_returned();
        assert!(link.poll());
    }

    #[test]
    fn a_lost_feed_is_tried_again_once_the_daemon_answers() {
        let mut link = DaemonLink::default();
        link.feed_live();
        link.feed_lost();
        let attempt = link.feed_attempt();
        link.unanswered();
        assert_eq!(
            (link.feed(), link.feed_attempt()),
            (FeedState::Lost, attempt)
        );
        link.answered();
        assert_eq!(link.feed(), FeedState::Starting);
        assert_eq!(link.feed_attempt(), attempt + 1);
    }

    #[test]
    fn the_versions_are_matched_once_per_run() {
        let mut link = DaemonLink::default();
        assert!(link.take_version_fix());
        assert!(!link.take_version_fix());
        link.allow_version_fix();
        assert!(link.take_version_fix());
    }
}
