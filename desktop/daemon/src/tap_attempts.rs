use std::time::{Duration, Instant};

use opad_ipc::TapStatsSnapshot;
use opad_model::tap_rate::{self, AttemptStats, AttemptTracker, BeatmapRef, SongClock, TapHistory};
use opad_model::{DeviceConfig, KeyCounts};
use tracing::{info, warn};

use crate::telemetry::DataSync;

/// Ended attempts kept in memory while they cannot be saved (storage down).
/// The oldest are dropped past this; each is a few hundred bytes.
pub const MAX_UNSAVED_ATTEMPTS: usize = 500;

/// Where an attempt's key-downs come from. The pad's own timestamps are exact
/// (µs, taken where the press is accepted); tosu's are when its message
/// arrived, which bunches up when tosu is busy, so they are only used for a
/// pad that does not time its presses (older firmware), and with peaks over
/// at least COARSE_PEAK_MIN_SPAN_MS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum PressSource {
    /// No press yet: the first source to deliver one decides
    #[default]
    Undecided,
    Pad,
    Tosu,
}

/// tosu presses seen before a pad that times its own sends any, after which
/// the attempt is not the pad's (a replay, or another keyboard): shown from
/// tosu and not saved
const TOSU_ONLY_PRESSES: u32 = 8;

/// Where an attempt's tap rate is shown: the pad's screen sources, and what
/// `GetTapStats` answers
pub struct TapDisplay<'a> {
    pub data_sync: &'a mut DataSync,
    pub snapshot: &'a mut TapStatsSnapshot,
}

/// The tap rate of the attempt being played and of the ones that ended: where
/// its presses come from, what is shown of it, and what still waits to be
/// saved (issue #2)
#[derive(Default)]
pub struct TapAttempts {
    /// The attempt being played; None outside gameplay and after a fail
    attempt: Option<AttemptTracker>,
    /// The last key counters tosu reported, in any mode, so an attempt's
    /// first press is measured against the count before it
    last_keys: Option<(u32, u32)>,
    /// tosu's fail flag on the previous frame: an attempt ends on the edge
    last_failed: bool,
    /// Ended attempts waiting for IDLE to be saved
    unsaved: Vec<AttemptStats>,
    /// The history last put into `data_sync`, to notice a new one
    published_history: Option<TapHistory>,
    /// The connected pad sends its key-down times (KeyPressBatch)
    pad_press_times: bool,
    /// This host's Instant for the pad's clock zero, the earliest seen: the
    /// batch that arrived quickest. Fixed per connection, so the gaps between
    /// pad presses keep the pad's precision.
    pad_epoch: Option<Instant>,
    press_source: PressSource,
    /// tosu presses held while the source is undecided
    tosu_pending: Vec<(u32, u32, Instant)>,
}

impl TapAttempts {
    /// Whether this attempt's presses should come from the pad. `pad_is_ours`:
    /// one is connected and it is not another install's.
    fn pad_times_presses(&self, pad_is_ours: bool) -> bool {
        self.pad_press_times && pad_is_ours
    }

    /// Whether the connecting pad times its key-downs itself
    pub fn pad_press_times(&mut self, on: bool) {
        self.pad_press_times = on;
        // A new connection: the pad's clock may have restarted
        self.pad_epoch = None;
    }

    pub fn pad_disconnected(&mut self) {
        self.pad_press_times = false;
        self.pad_epoch = None;
    }

    /// Someone else's play (tosu's player is not the profile): measured from
    /// tosu's counters, which run from the replay, shown, never saved
    pub fn watch_replay(&mut self, shown: &mut TapDisplay) {
        let Some(tracker) = self.attempt.as_mut() else {
            return;
        };
        if tracker.is_replay() {
            return;
        }
        info!("Another player's play (a replay?): its tap rate is shown but not saved");
        tracker.mark_replay();
        if self.press_source != PressSource::Tosu {
            tracker.coarse_timing();
            self.press_source = PressSource::Tosu;
            for (d1, d2, at) in std::mem::take(&mut self.tosu_pending) {
                tracker.presses(d1, d2, at);
            }
        }
        self.publish(shown);
    }

    /// osu!'s key-down counters changed (`playing`: a map is being played)
    pub fn tosu_keys(
        &mut self,
        keys: KeyCounts,
        playing: bool,
        pad_is_ours: bool,
        shown: &mut TapDisplay,
    ) {
        let prev = self.last_keys.replace((keys.k1, keys.k2));
        // Only presses during a play count; menus, song select and
        // anything after a fail never reach the statistics
        if playing && self.attempt.is_some() {
            if let Some((k1, k2)) = prev {
                // osu! restarts its counters with every play: a count
                // that went down started again from zero
                let delta = |new: u32, old: u32| if new >= old { new - old } else { new };
                let (d1, d2) = (delta(keys.k1, k1), delta(keys.k2, k2));
                if d1 > 0 || d2 > 0 {
                    self.tosu_presses(d1, d2, keys.at, pad_is_ours, shown);
                }
            }
        }
    }

    /// tosu counted `d1`/`d2` new presses at `at`. A pad that times its own
    /// presses is the source while it sends them; tosu's counters, which also
    /// run during a replay, only stand in when it does not.
    fn tosu_presses(
        &mut self,
        d1: u32,
        d2: u32,
        at: Instant,
        pad_is_ours: bool,
        shown: &mut TapDisplay,
    ) {
        match self.press_source {
            PressSource::Pad => return,
            PressSource::Tosu => {}
            PressSource::Undecided if !self.pad_times_presses(pad_is_ours) => {
                self.press_source = PressSource::Tosu;
                info!("Tap rate for this attempt from tosu (this pad does not time its presses)");
                if let Some(tracker) = self.attempt.as_mut() {
                    tracker.coarse_timing();
                }
            }
            PressSource::Undecided => {
                self.tosu_pending.push((d1, d2, at));
                let seen: u32 = self.tosu_pending.iter().map(|(a, b, _)| a + b).sum();
                if seen < TOSU_ONLY_PRESSES {
                    return;
                }
                // tosu counts presses the pad does not: your own replay, or
                // another keyboard. Shown from tosu, not saved as yours.
                info!("tosu counts presses the pad does not (a replay?): shown but not saved");
                self.press_source = PressSource::Tosu;
                if let Some(tracker) = self.attempt.as_mut() {
                    tracker.coarse_timing();
                    tracker.mark_replay();
                    for (d1, d2, at) in self.tosu_pending.drain(..) {
                        tracker.presses(d1, d2, at);
                    }
                }
                self.publish(shown);
                return;
            }
        }
        if let Some(tracker) = self.attempt.as_mut() {
            tracker.presses(d1, d2, at);
            self.publish(shown);
        }
    }

    /// Key-downs timed on the pad (`playing`: a map is being played; `config`
    /// says which of the pad's keys are the game keys)
    pub fn pad_presses(
        &mut self,
        now_us: u64,
        presses: &[(u8, u64)],
        received: Instant,
        playing: bool,
        config: &DeviceConfig,
        shown: &mut TapDisplay,
    ) {
        let Some(zero) = received.checked_sub(Duration::from_micros(now_us)) else {
            return;
        };
        let epoch = *self.pad_epoch.get_or_insert(zero);
        let epoch = epoch.min(zero);
        self.pad_epoch = Some(epoch);
        if !playing || self.press_source == PressSource::Tosu {
            return;
        }
        let Some(tracker) = self.attempt.as_mut() else {
            return;
        };
        let origin = tracker.origin();
        let mut fed = false;
        for &(key, t_us) in presses {
            let at = epoch + Duration::from_micros(t_us);
            // Pressed before this attempt began (a retry's last presses)
            if at < origin {
                continue;
            }
            // The pad sends game keys only; the lowest is the first finger
            // whichever keys they are (Z/C plays key 3 as the second)
            let (k1, k2) = match config.game_key_slot(key) {
                Some(0) => (1, 0),
                Some(_) => (0, 1),
                // Firmware predating game keys sends keys 1 and 2
                None if key == 1 => (1, 0),
                None => (0, 1),
            };
            tracker.presses(k1, k2, at);
            fed = true;
        }
        if fed {
            if self.press_source != PressSource::Pad {
                info!("Tap rate for this attempt from the pad's own key timestamps");
            }
            self.press_source = PressSource::Pad;
            self.tosu_pending.clear();
            self.publish(shown);
        }
    }

    /// Whether ended attempts wait to be saved
    pub fn has_unsaved(&self) -> bool {
        !self.unsaved.is_empty()
    }

    pub fn unsaved_len(&self) -> usize {
        self.unsaved.len()
    }

    /// The ended attempts to save now; none wait afterwards
    pub fn take_unsaved(&mut self) -> Vec<AttemptStats> {
        std::mem::take(&mut self.unsaved)
    }

    /// Attempts that could not be saved go back in the queue, ahead of
    /// anything that ended since
    pub fn requeue(&mut self, mut attempts: Vec<AttemptStats>) {
        attempts.append(&mut self.unsaved);
        self.unsaved = attempts;
        self.cap_unsaved();
    }

    fn cap_unsaved(&mut self) {
        let excess = self.unsaved.len().saturating_sub(MAX_UNSAVED_ATTEMPTS);
        if excess > 0 {
            warn!(
                "Dropping {} unsaved tap rate attempts: storage has been unavailable",
                excess
            );
            self.unsaved.drain(..excess);
        }
    }

    /// A new attempt begins: a map started, or a retry. `failed` is tosu's
    /// fail flag on that frame.
    pub fn start(
        &mut self,
        beatmap: BeatmapRef,
        failed: bool,
        now: Instant,
        shown: &mut TapDisplay,
    ) {
        // A fail flag still up from the attempt before is
        // not this one failing
        self.last_failed = failed;
        self.finish(shown);
        self.press_source = PressSource::Undecided;
        self.tosu_pending.clear();
        self.attempt = Some(AttemptTracker::new(beatmap, now, jiff::Timestamp::now()));
        self.publish(shown);
    }

    /// Another tosu frame of the map being played, with its fail flag
    pub fn frame(&mut self, beatmap: BeatmapRef, failed: bool, shown: &mut TapDisplay) {
        if failed && !self.last_failed {
            // Failed: the attempt is over, though osu! stays in
            // its play state until the retry or the exit
            self.last_failed = true;
            self.finish(shown);
        } else if let Some(tracker) = self.attempt.as_mut() {
            tracker.update_beatmap(beatmap);
        }
    }

    pub fn song_clock(&mut self, clock: Option<SongClock>, now: Instant) {
        if let (Some(tracker), Some(clock)) = (self.attempt.as_mut(), clock) {
            tracker.song_clock(clock, now);
        }
    }

    /// tosu is gone: the attempt ends, and its key counters are forgotten
    pub fn tosu_disconnected(&mut self, shown: &mut TapDisplay) {
        self.finish(shown);
        self.last_keys = None;
    }

    /// Ends the attempt being played, if any: it becomes `last`, keeps its
    /// average and peak on the pad until the next one starts, and is queued
    /// for the history if it has enough presses
    pub fn finish(&mut self, shown: &mut TapDisplay) {
        let Some(tracker) = self.attempt.take() else {
            return;
        };
        let stats = tracker.finish(jiff::Timestamp::now());
        shown
            .data_sync
            .ingest(tap_rate::attempt_ui_values(Some(&stats)));
        if stats.is_recordable() {
            self.unsaved.push(stats.clone());
            self.cap_unsaved();
        }
        let snapshot = &mut *shown.snapshot;
        snapshot.current = None;
        snapshot.last = Some(stats);
        snapshot.unsaved_attempts = self.unsaved.len();
    }

    /// Brings the attempt's rates up to `now` (a rate ends when the tapping
    /// stops) and shows them
    pub fn advance(&mut self, now: Instant, shown: &mut TapDisplay) {
        if let Some(tracker) = self.attempt.as_mut() {
            tracker.advance(now);
            self.publish(shown);
        }
    }

    fn publish(&mut self, shown: &mut TapDisplay) {
        let snapshot = self.attempt.as_ref().map(AttemptTracker::snapshot);
        shown
            .data_sync
            .ingest(tap_rate::attempt_ui_values(snapshot.as_ref()));
        shown.snapshot.current = snapshot;
    }

    /// Puts the history into `data_sync` when it changed (IPC and the action
    /// handlers write it into the shared state), or after `data_sync` lost it
    pub fn publish_history(&mut self, force: bool, shown: &mut TapDisplay) {
        let history = &shown.snapshot.history;
        if force || *history != self.published_history {
            shown
                .data_sync
                .ingest(tap_rate::history_ui_values(history.as_ref()));
            self.published_history = history.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `TapDisplay` a test owns
    #[derive(Default)]
    struct Shown {
        data_sync: DataSync,
        snapshot: TapStatsSnapshot,
    }

    impl Shown {
        fn display(&mut self) -> TapDisplay<'_> {
            TapDisplay {
                data_sync: &mut self.data_sync,
                snapshot: &mut self.snapshot,
            }
        }
    }

    fn beatmap() -> BeatmapRef {
        BeatmapRef {
            title: "Map".into(),
            checksum: Some("md5".into()),
            ..Default::default()
        }
    }

    /// An attempt started at `t0`, with tosu's key counters at zero
    fn playing(t0: Instant, pad_times_presses: bool) -> (TapAttempts, Shown) {
        let mut tap = TapAttempts::default();
        let mut shown = Shown::default();
        tap.pad_press_times(pad_times_presses);
        let zero = KeyCounts {
            k1: 0,
            k2: 0,
            at: t0,
        };
        tap.tosu_keys(zero, false, true, &mut shown.display());
        tap.start(beatmap(), false, t0, &mut shown.display());
        (tap, shown)
    }

    /// tosu counts `presses` presses, alternating keys every 300 ms after
    /// `t0`, on top of the `before` it had counted
    fn tosu_taps(tap: &mut TapAttempts, shown: &mut Shown, t0: Instant, before: u32, presses: u32) {
        for i in before + 1..=before + presses {
            let keys = KeyCounts {
                k1: i.div_ceil(2),
                k2: i / 2,
                at: t0 + Duration::from_millis(300 * u64::from(i)),
            };
            tap.tosu_keys(keys, true, true, &mut shown.display());
        }
    }

    fn ended(presses: u32) -> AttemptStats {
        let mut stats = AttemptTracker::new(beatmap(), Instant::now(), jiff::Timestamp::now())
            .finish(jiff::Timestamp::now());
        stats.combined.presses = presses;
        stats
    }

    #[test]
    fn an_ended_attempt_with_enough_presses_waits_to_be_saved() {
        let t0 = Instant::now();
        let (mut tap, mut shown) = playing(t0, false);
        tosu_taps(&mut tap, &mut shown, t0, 0, 12);
        assert_eq!(tap.press_source, PressSource::Tosu);
        let live = shown.snapshot.current.clone().expect("shown while played");
        assert_eq!(live.combined.presses, 12);
        assert!(!tap.has_unsaved());

        tap.finish(&mut shown.display());
        assert!(shown.snapshot.current.is_none());
        assert_eq!(shown.snapshot.last.as_ref().unwrap().combined.presses, 12);
        assert_eq!(shown.snapshot.unsaved_attempts, 1);
        assert_eq!(tap.unsaved_len(), 1);
        // Ending it again changes nothing
        tap.finish(&mut shown.display());
        assert_eq!(tap.take_unsaved().len(), 1);
        assert!(!tap.has_unsaved());
    }

    #[test]
    fn a_short_attempt_is_shown_but_does_not_wait_to_be_saved() {
        let t0 = Instant::now();
        let (mut tap, mut shown) = playing(t0, false);
        tosu_taps(&mut tap, &mut shown, t0, 0, 3);
        tap.finish(&mut shown.display());
        assert_eq!(shown.snapshot.last.as_ref().unwrap().combined.presses, 3);
        assert!(!tap.has_unsaved());
        assert_eq!(shown.snapshot.unsaved_attempts, 0);
    }

    #[test]
    fn presses_outside_a_map_are_not_counted() {
        let t0 = Instant::now();
        let (mut tap, mut shown) = playing(t0, false);
        let keys = KeyCounts {
            k1: 4,
            k2: 4,
            at: t0 + Duration::from_secs(1),
        };
        tap.tosu_keys(keys, false, true, &mut shown.display());
        assert_eq!(tap.press_source, PressSource::Undecided);
        assert_eq!(shown.snapshot.current.unwrap().combined.presses, 0);
    }

    #[test]
    fn tosu_presses_are_held_until_a_pad_that_times_its_own_sends_some() {
        let t0 = Instant::now();
        let (mut tap, mut shown) = playing(t0, true);
        tosu_taps(&mut tap, &mut shown, t0, 0, TOSU_ONLY_PRESSES - 1);
        assert_eq!(tap.press_source, PressSource::Undecided);
        assert_eq!(shown.snapshot.current.as_ref().unwrap().combined.presses, 0);

        // The pad's clock reads 1 s at t0; it sends one press of each key
        let received = t0 + Duration::from_secs(3);
        tap.pad_presses(
            4_000_000,
            &[(1, 3_000_000), (2, 3_100_000)],
            received,
            true,
            &DeviceConfig::default(),
            &mut shown.display(),
        );
        assert_eq!(tap.press_source, PressSource::Pad);
        assert!(tap.tosu_pending.is_empty());
        let live = shown.snapshot.current.clone().unwrap();
        assert_eq!((live.k1.presses, live.k2.presses), (1, 1));
        assert!(!live.replay);

        // What tosu counts from here on is the same presses again
        tosu_taps(&mut tap, &mut shown, t0, TOSU_ONLY_PRESSES - 1, 4);
        assert_eq!(shown.snapshot.current.unwrap().combined.presses, 2);
    }

    #[test]
    fn pad_presses_outside_a_map_only_set_the_pads_clock() {
        let t0 = Instant::now();
        let (mut tap, mut shown) = playing(t0, true);
        tap.pad_presses(
            2_000_000,
            &[(1, 1_500_000)],
            t0 + Duration::from_secs(1),
            false,
            &DeviceConfig::default(),
            &mut shown.display(),
        );
        assert_eq!(tap.pad_epoch, Some(t0 - Duration::from_secs(1)));
        assert_eq!(tap.press_source, PressSource::Undecided);
        tap.pad_disconnected();
        assert_eq!(tap.pad_epoch, None);
    }

    #[test]
    fn presses_only_tosu_counts_are_a_replay_and_are_not_saved() {
        let t0 = Instant::now();
        let (mut tap, mut shown) = playing(t0, true);
        tosu_taps(&mut tap, &mut shown, t0, 0, 12);
        assert_eq!(tap.press_source, PressSource::Tosu);
        let live = shown.snapshot.current.clone().unwrap();
        assert!(live.replay);
        assert_eq!(live.combined.presses, 12);
        tap.finish(&mut shown.display());
        assert!(!tap.has_unsaved());
    }

    #[test]
    fn another_players_play_is_a_replay_from_its_first_frame() {
        let t0 = Instant::now();
        let (mut tap, mut shown) = playing(t0, true);
        tap.watch_replay(&mut shown.display());
        assert_eq!(tap.press_source, PressSource::Tosu);
        assert!(shown.snapshot.current.as_ref().unwrap().replay);
        tosu_taps(&mut tap, &mut shown, t0, 0, 12);
        tap.finish(&mut shown.display());
        assert_eq!(shown.snapshot.last.unwrap().combined.presses, 12);
        assert!(!tap.has_unsaved());
    }

    #[test]
    fn a_fail_ends_the_attempt_on_its_edge_only() {
        let t0 = Instant::now();
        let (mut tap, mut shown) = playing(t0, false);
        tap.frame(beatmap(), false, &mut shown.display());
        assert!(shown.snapshot.current.is_some());
        tap.frame(beatmap(), true, &mut shown.display());
        assert!(shown.snapshot.current.is_none());
        assert!(shown.snapshot.last.is_some());

        // The retry starts with the flag still up: that is not a fail of the
        // new attempt
        tap.start(beatmap(), true, t0, &mut shown.display());
        tap.frame(beatmap(), true, &mut shown.display());
        assert!(shown.snapshot.current.is_some());
        // Down and up again is
        tap.frame(beatmap(), false, &mut shown.display());
        assert!(shown.snapshot.current.is_some());
    }

    #[test]
    fn losing_tosu_ends_the_attempt_and_forgets_its_counters() {
        let t0 = Instant::now();
        let (mut tap, mut shown) = playing(t0, false);
        tosu_taps(&mut tap, &mut shown, t0, 0, 2);
        tap.tosu_disconnected(&mut shown.display());
        assert!(shown.snapshot.current.is_none());
        assert_eq!(tap.last_keys, None);
    }

    #[test]
    fn requeued_attempts_go_first_and_the_oldest_are_dropped_past_the_cap() {
        let mut tap = TapAttempts::default();
        tap.requeue(vec![ended(3)]);
        tap.requeue(vec![ended(1), ended(2)]);
        let presses = |attempts: &[AttemptStats]| -> Vec<u32> {
            attempts.iter().map(|a| a.combined.presses).collect()
        };
        assert_eq!(presses(&tap.take_unsaved()), vec![1, 2, 3]);

        let many = (0..MAX_UNSAVED_ATTEMPTS as u32 + 5).map(ended).collect();
        tap.requeue(many);
        assert_eq!(tap.unsaved_len(), MAX_UNSAVED_ATTEMPTS);
        assert_eq!(tap.take_unsaved()[0].combined.presses, 5);
    }

    #[test]
    fn the_history_goes_to_the_pad_when_it_changed_or_was_lost() {
        let mut tap = TapAttempts::default();
        let mut shown = Shown::default();
        shown.snapshot.history = Some(TapHistory {
            attempts: 3,
            ..Default::default()
        });
        tap.publish_history(false, &mut shown.display());
        assert_eq!(tap.published_history, shown.snapshot.history);
        assert!(!shown.data_sync.take_changes(false, 10, true).is_empty());

        // Unchanged: nothing more to send
        tap.publish_history(false, &mut shown.display());
        assert!(shown.data_sync.take_changes(false, 10, true).is_empty());

        // tosu went away and took the pad's values with it
        shown.data_sync.clear();
        tap.publish_history(false, &mut shown.display());
        assert!(shown.data_sync.take_changes(false, 10, true).is_empty());
        tap.publish_history(true, &mut shown.display());
        assert!(!shown.data_sync.take_changes(false, 10, true).is_empty());
    }
}
