//! The key test: each press and release as the PC receives it, judged
//! for chatter, flutter, simultaneous presses and hold time

use super::*;

/// A key pressed again sooner than this after its release bounced: the
/// switch chattered (ms)
pub(super) const CHATTER_MS: f64 = 15.0;
/// Up to this, a press after a release is a flutter: a twitch or a wobble
/// rather than a new press (ms)
pub(super) const FLUTTER_MS: f64 = 35.0;
/// Two keys pressed within this of each other were pressed together (ms)
const SIMULTANEOUS_MS: f64 = 10.0;

#[derive(Debug, Clone, Default)]
pub struct KeyTrackerState {
    pub is_down: bool,
    pub press_count: u32,
    pub last_hold_ms: Option<f64>,
    pub shortest_repress_ms: Option<f64>,
    pub definite_chatter_count: u32,
    pub fast_flutter_count: u32,
    pub last_press_time: Option<Instant>,
    pub last_release_time: Option<Instant>,
}

/// How a key test log line is coloured, set where the line is made (D5-05)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// Chatter, phantoms, missed or stuck presses, keys off
    Bad,
    /// Flutter, double presses, late presses, keys back on
    Warn,
    /// A key let go
    Released,
    Normal,
}

/// Lines the key test log keeps
pub(super) const EVENT_LOG_LINES: usize = 25;

pub(super) fn push_line(log: &mut VecDeque<(Severity, String)>, severity: Severity, entry: String) {
    if log.len() >= EVENT_LOG_LINES {
        log.pop_front();
    }
    log.push_back((severity, entry));
}

impl DiagnosticsState {
    pub fn handle_key_event(&mut self, key_idx: u8, is_down: bool) {
        self.handle_key_event_at(key_idx, is_down, Instant::now());
    }

    /// Edge-triggered: a repeat of the key's current state changes nothing.
    /// Chatter beeps, when the sound is on.
    pub fn handle_key_event_at(&mut self, key_idx: u8, is_down: bool, now: Instant) {
        if self.track_key(key_idx, is_down, now) && self.sound_enabled {
            play_chatter_beep();
        }
    }

    /// Count and log one key change; `true` for chatter, which beeps
    fn track_key(&mut self, key_idx: u8, is_down: bool, now: Instant) -> bool {
        let mut chatter = false;
        let key_name = match key_idx {
            1 => "Key 1",
            3 => "Key 3",
            _ => "Key 2",
        };

        // The key itself, and the press times of the others that are down
        let (target, others) = match key_idx {
            1 => (&mut self.k1, [&self.k2, &self.k3]),
            3 => (&mut self.k3, [&self.k1, &self.k2]),
            _ => (&mut self.k2, [&self.k1, &self.k3]),
        };
        let other_presses: Vec<Instant> = others
            .iter()
            .filter(|o| o.is_down)
            .filter_map(|o| o.last_press_time)
            .collect();

        if is_down && !target.is_down {
            target.is_down = true;
            target.press_count += 1;

            if let Some(rel) = target.last_release_time {
                let delta_ms = (now - rel).as_secs_f64() * 1000.0;
                match target.shortest_repress_ms {
                    Some(curr) if delta_ms < curr => target.shortest_repress_ms = Some(delta_ms),
                    None => target.shortest_repress_ms = Some(delta_ms),
                    _ => {}
                }

                if delta_ms < CHATTER_MS {
                    target.definite_chatter_count += 1;
                    chatter = true;
                    let entry = format!(
                        "🔴 CHATTER: {} bounced after only {:.2} ms!",
                        key_name, delta_ms
                    );
                    push_line(&mut self.event_log, Severity::Bad, entry);
                } else if delta_ms <= FLUTTER_MS {
                    target.fast_flutter_count += 1;
                    let entry = format!(
                        "🟡 FLUTTER: {} re-pressed in {:.2} ms (rapid twitch / wobble)",
                        key_name, delta_ms
                    );
                    push_line(&mut self.event_log, Severity::Warn, entry);
                } else {
                    let entry = format!("{} pressed (interval: {:.1} ms)", key_name, delta_ms);
                    push_line(&mut self.event_log, Severity::Normal, entry);
                }
            } else {
                let entry = format!("{} pressed", key_name);
                push_line(&mut self.event_log, Severity::Normal, entry);
            }

            // Pressed together with another key
            if other_presses
                .iter()
                .any(|&p| (now - p).as_secs_f64() * 1000.0 <= SIMULTANEOUS_MS)
            {
                self.simultaneous_press_count += 1;
            }

            target.last_press_time = Some(now);
        } else if !is_down && target.is_down {
            target.is_down = false;
            if let Some(press) = target.last_press_time {
                let hold_ms = (now - press).as_secs_f64() * 1000.0;
                target.last_hold_ms = Some(hold_ms);
                let entry = format!("{} released (held {:.1} ms)", key_name, hold_ms);
                push_line(&mut self.event_log, Severity::Released, entry);
            }
            target.last_release_time = Some(now);
        }
        chatter
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn tester() -> DiagnosticsState {
        DiagnosticsState {
            sound_enabled: false,
            ..Default::default()
        }
    }

    /// Press, release, and press again `gap_ms` after the release; whether
    /// that last press asked for a beep
    fn repress(d: &mut DiagnosticsState, gap_ms: u64) -> bool {
        let t0 = Instant::now();
        d.track_key(1, true, t0);
        d.track_key(1, false, t0 + Duration::from_millis(50));
        d.track_key(1, true, t0 + Duration::from_millis(50 + gap_ms))
    }

    #[test]
    fn a_press_10_ms_after_the_release_is_chatter_and_beeps() {
        let mut d = tester();
        assert!(repress(&mut d, 10));
        assert_eq!(
            (d.k1.definite_chatter_count, d.k1.fast_flutter_count),
            (1, 0)
        );
        assert_eq!(d.event_log.back().unwrap().0, Severity::Bad);
    }

    #[test]
    fn a_press_20_ms_after_the_release_is_flutter() {
        let mut d = tester();
        assert!(!repress(&mut d, 20));
        assert_eq!(
            (d.k1.definite_chatter_count, d.k1.fast_flutter_count),
            (0, 1)
        );
        assert_eq!(d.event_log.back().unwrap().0, Severity::Warn);
    }

    #[test]
    fn a_press_40_ms_after_the_release_is_a_new_press() {
        let mut d = tester();
        assert!(!repress(&mut d, 40));
        assert_eq!(
            (d.k1.definite_chatter_count, d.k1.fast_flutter_count),
            (0, 0)
        );
        assert_eq!(d.k1.press_count, 2);
        let shortest = d.k1.shortest_repress_ms.unwrap();
        assert!((shortest - 40.0).abs() < 1.0, "{shortest}");
    }

    #[test]
    fn the_thresholds_are_where_the_page_says() {
        let mut d = tester();
        assert!(!repress(&mut d, CHATTER_MS as u64), "15 ms is flutter");
        let mut d = tester();
        repress(&mut d, FLUTTER_MS as u64);
        assert_eq!(d.k1.fast_flutter_count, 1, "35 ms is still flutter");
    }

    #[test]
    fn two_keys_8_ms_apart_are_simultaneous_and_12_ms_apart_are_not() {
        for (gap, together) in [(8, 1), (12, 0)] {
            let mut d = tester();
            let t0 = Instant::now();
            d.track_key(1, true, t0);
            d.track_key(2, true, t0 + Duration::from_millis(gap));
            assert_eq!(d.simultaneous_press_count, together, "{gap} ms");
        }
    }

    #[test]
    fn a_repeated_down_while_down_changes_nothing() {
        let mut d = tester();
        let t0 = Instant::now();
        d.track_key(1, true, t0);
        let lines = d.event_log.len();
        assert!(!d.track_key(1, true, t0 + Duration::from_millis(5)));
        assert_eq!(d.k1.press_count, 1);
        assert_eq!(d.event_log.len(), lines);
        assert_eq!(d.k1.definite_chatter_count, 0);
    }

    #[test]
    fn a_release_records_how_long_the_key_was_held() {
        let mut d = tester();
        let t0 = Instant::now();
        d.track_key(3, true, t0);
        d.track_key(3, false, t0 + Duration::from_millis(80));
        let held = d.k3.last_hold_ms.unwrap();
        assert!((held - 80.0).abs() < 1.0, "{held}");
        assert_eq!(d.event_log.back().unwrap().0, Severity::Released);
    }
}
