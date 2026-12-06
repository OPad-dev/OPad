//! Hall Effect keys: their settings, where the pad really presses for them
//! (`he_effective`, mirrored from the firmware), calibration and the live view

use serde::{Deserialize, Serialize};

use crate::pad_contract::{self, HE_PCT_FULL};

/// Rapid trigger mode on the wire
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HeRtMode {
    #[default]
    Off,
    Normal,
    Continuous,
    /// A mode from firmware newer than this app, by its wire value. Left as
    /// it is: saving sends "keep current" for it.
    Unknown(u32),
}

/// Per-key Hall Effect settings
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeKeyConfig {
    pub actuation: u32,
    pub release_hyst: u32,
    pub top_reset: u32,
    pub rt_press: u32,
    pub rt_release: u32,
    pub bottom_dead_zone: u32,
    pub rt_mode: HeRtMode,
    /// Use every setting as is, below the pad's noise floors too; the
    /// sensor's noise can then press the key by itself
    #[serde(default)]
    pub allow_below_noise_floor: bool,
}

impl Default for HeKeyConfig {
    fn default() -> Self {
        pad_contract::HE_DEFAULTS
    }
}

/// How a pad turns Hall Effect settings into thresholds: it changed twice,
/// and the app shows what the connected firmware really does
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeRules {
    /// Firmware predating the noise floors: 32-count floors, release no
    /// lower than the top reset depth, no per-key opt-out. A press point
    /// that does not leave room for them is moved deeper.
    Legacy,
    /// The pad's noise floors in counts (rest, movement). A press point that
    /// does not leave room for the release distance is moved deeper.
    Floors(u32, u32),
    /// The same floors, and the press point is kept down to the noise: the
    /// release distance (continuous rapid trigger: the top reset) is what
    /// gets shorter (`HeCalibrationStatus.actuation_kept`).
    ActuationKept(u32, u32),
}

/// Where a key really presses and releases, as the pad builds its
/// thresholds from the settings (firmware/main/input/he_params.c,
/// `he_params_build`), in shares of the calibrated span (1.0 = full press)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeEffective {
    pub press: f32,
    pub release: f32,
    pub top_reset: f32,
    /// The press point sits deeper than the setting asked: to stay out of
    /// the noise, or on older firmware to fit the release distance under it
    pub press_raised: bool,
    /// The key releases nearer the press point than the release distance
    /// set: that distance does not fit between the press point and the noise
    /// at rest (`HeRules::ActuationKept`, without continuous rapid trigger)
    pub release_shortened: bool,
    /// Continuous rapid trigger ends higher up than the top reset set, which
    /// does not fit under the press point (`HeRules::ActuationKept`)
    pub top_reset_lowered: bool,
}

/// `he_params_build` on the host, so the app shows the real press point
/// before saving. Keep in step with he_params.c (and, for the two older
/// rules, with the firmware that had them); the test vectors below match
/// firmware/test/host/test_he_rt.c.
pub fn he_effective(s: &HeKeyConfig, rest: u32, full: u32, rules: HeRules) -> Option<HeEffective> {
    if full <= rest {
        return None;
    }
    let span = (full - rest) as i64;
    let counts = |pct: u32| (span * pct.min(HE_PCT_FULL) as i64 + 500) / HE_PCT_FULL as i64;
    let (floors, legacy, kept) = match rules {
        HeRules::Legacy => {
            let legacy = pad_contract::HE_LEGACY_NOISE_FLOOR as i64;
            ((legacy, legacy), true, false)
        }
        HeRules::Floors(r, m) => ((r as i64, m as i64), false, false),
        HeRules::ActuationKept(r, m) => ((r as i64, m as i64), false, true),
    };
    let (rest_floor, move_floor) = if s.allow_below_noise_floor && !legacy {
        (1, 1)
    } else {
        (floors.0.max(1), floors.1.max(1))
    };
    let continuous = s.rt_mode == HeRtMode::Continuous;
    let mut top = counts(s.top_reset).max(rest_floor);
    let hyst = counts(s.release_hyst).max(move_floor);
    let asked = counts(s.actuation);
    let share = |c: i64| c as f32 / span as f32;
    if !kept {
        let release_min = if legacy || continuous {
            top
        } else {
            rest_floor
        };
        let press = asked.max(release_min + hyst);
        let release = press - hyst;
        return Some(HeEffective {
            press: share(press),
            release: share(release),
            top_reset: share(top.min(release)),
            press_raised: press > asked,
            release_shortened: false,
            top_reset_lowered: false,
        });
    }
    let press = asked.max(rest_floor + move_floor);
    let mut release = press - hyst;
    let (mut release_shortened, mut top_reset_lowered) = (false, false);
    if continuous {
        if top > press - move_floor {
            top_reset_lowered = true;
            top = press - move_floor;
        }
        release = release.max(top);
    } else {
        if release < rest_floor {
            release_shortened = true;
            release = rest_floor;
        }
        top = top.min(release);
    }
    Some(HeEffective {
        press: share(press),
        release: share(release),
        top_reset: share(top),
        press_raised: press > asked,
        release_shortened,
        top_reset_lowered,
    })
}

/// The lowest actuation setting (0.1 % units) the pad uses as is, without
/// raising it: below it the key would still press at the same, deeper point.
/// `None` without a usable calibration.
pub fn he_min_actuation(s: &HeKeyConfig, rest: u32, full: u32, rules: HeRules) -> Option<u32> {
    let raised = |pct: u32| {
        let k = HeKeyConfig {
            actuation: pct,
            ..*s
        };
        he_effective(&k, rest, full, rules).map(|e| e.press_raised)
    };
    raised(HE_PCT_FULL)?;
    // press_raised is monotonic in the setting: binary search the first one kept
    let (mut lo, mut hi) = (0u32, HE_PCT_FULL);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if raised(mid) == Some(true) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    Some(lo)
}

/// What the pad makes of a movement setting: a rapid trigger sensitivity or
/// the release distance (`he_movement`)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeMovement {
    /// The movement the pad uses, as a share of the calibrated span
    pub used: f32,
    /// The setting maps below the sensor's noise: the pad uses its movement
    /// floor instead
    pub raised: bool,
    /// What the pad uses is less than a hard press on another key can move
    /// this key's readings (`HeCalibrationStatus.neighbour_shake`): that
    /// press can release or press this key under rapid trigger. The share of
    /// the span from which it cannot.
    pub shaken: Option<f32>,
}

/// How the pad uses a movement setting of `pct` (0.1 % units) on a key, as
/// `he_params_build` does (firmware/main/input/he_params.c). `None` without a
/// usable calibration.
pub fn he_movement(
    pct: u32,
    allow_below_noise_floor: bool,
    rest: u32,
    full: u32,
    cal: &HeCalibrationStatus,
) -> Option<HeMovement> {
    if full <= rest {
        return None;
    }
    let span = (full - rest) as i64;
    let asked = (span * pct.min(HE_PCT_FULL) as i64 + 500) / HE_PCT_FULL as i64;
    let floor = match cal.rules() {
        HeRules::Legacy => pad_contract::HE_LEGACY_NOISE_FLOOR as i64,
        _ if allow_below_noise_floor => 1,
        HeRules::Floors(_, m) | HeRules::ActuationKept(_, m) => m as i64,
    };
    let used = asked.max(floor);
    let shake = cal.neighbour_shake as i64;
    let share = |c: i64| c as f32 / span as f32;
    Some(HeMovement {
        used: share(used),
        raised: used > asked,
        shaken: (used < shake).then(|| share(shake)),
    })
}

impl HeKeyConfig {
    /// On the wire 0 means "keep current" for every setting except the
    /// bottom dead zone, so a 0 would silently not apply: those must be
    /// 1..=HE_PCT_FULL (D7-02)
    pub fn validate(&self, name: &str) -> Result<(), String> {
        let kept = [
            self.actuation,
            self.release_hyst,
            self.top_reset,
            self.rt_press,
            self.rt_release,
        ];
        if kept.iter().any(|v| !(1..=HE_PCT_FULL).contains(v))
            || self.bottom_dead_zone > HE_PCT_FULL
        {
            return Err(format!(
                "HE settings for {name} must be 1..{HE_PCT_FULL} (0.1% steps; the bottom dead \
                 zone may be 0)"
            ));
        }
        Ok(())
    }
}

/// One live reading per key from the pad's live key view (HeLiveSample).
/// Raw counts as the pad's engine sees them; 0 = no reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct HeLiveSample {
    pub key1_raw: u32,
    pub key2_raw: u32,
    /// Hall Effect V3; 0 otherwise
    #[serde(default)]
    pub key3_raw: u32,
    #[serde(default)]
    pub key3_down: bool,
    /// What the pad reports to the PC
    pub key1_down: bool,
    pub key2_down: bool,
}

/// Hall Effect per-key calibration status from DeviceStatus
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct HeCalibrationStatus {
    pub key1_calibrated: bool,
    pub key2_calibrated: bool,
    pub key1_rest: u32,
    pub key1_full: u32,
    pub key2_rest: u32,
    pub key2_full: u32,
    #[serde(default)]
    pub is_locked: bool,
    #[serde(default)]
    pub is_calibrating: bool,
    /// The pad's noise floors in raw counts (release above rest, every
    /// movement setting); 0 from firmware predating them
    #[serde(default)]
    pub noise_floor_rest: u32,
    #[serde(default)]
    pub noise_floor_movement: u32,
    /// Key 3 (Hall Effect V3)
    #[serde(default)]
    pub key3_calibrated: bool,
    #[serde(default)]
    pub key3_rest: u32,
    #[serde(default)]
    pub key3_full: u32,
    /// The Hall Effect input's health since the pad started; `None` from
    /// firmware predating it
    #[serde(default)]
    pub health: Option<HeHealth>,
    /// The pad keeps a key's actuation point as set down to the noise and
    /// shortens what does not fit under it; false from firmware predating it
    #[serde(default)]
    pub actuation_kept: bool,
    /// Raw counts a hard press on another key can move a key's readings for
    /// a few milliseconds. No floor: the app warns about rapid trigger
    /// sensitivities below it. 0 from firmware predating it.
    #[serde(default)]
    pub neighbour_shake: u32,
}

impl HeCalibrationStatus {
    /// How this pad's firmware builds a key's thresholds
    pub fn rules(&self) -> HeRules {
        match (self.noise_floor_rest, self.noise_floor_movement) {
            (r, m) if r > 0 && m > 0 && self.actuation_kept => HeRules::ActuationKept(r, m),
            (r, m) if r > 0 && m > 0 => HeRules::Floors(r, m),
            _ => HeRules::Legacy,
        }
    }
}

/// Hall Effect input health, counted by the pad since it started
/// (`HeHealth` in opad.proto)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct HeHealth {
    /// Readings of all keys taken (20 000 a second)
    pub frames: u64,
    pub late_frames: u32,
    /// Readings that came more than the stall time (5 ms) after the one before
    pub long_gaps: u32,
    pub max_gap_us: u32,
    /// Readings dropped for a CRC mismatch on the module cable
    pub crc_errors: u32,
    pub spi_errors: u32,
    pub foreign_words: u32,
    pub railed_samples: u32,
    /// Times a key had no valid reading for the stall time and was released
    pub key_faults: u32,
    /// Times no reading came for the stall time: every key released, the ADC restarted
    pub stalls: u32,
    pub restarts: u32,
    pub max_read_us: u32,
    /// Bit k: key k+1 has no valid readings right now
    pub faulted_keys: u32,
    /// Bit k: key k+1's magnet faces the other way; the pad mirrors its readings
    pub mirrored_keys: u32,
}

impl HeHealth {
    /// What is wrong, in plain words; empty when the input is healthy. Counts
    /// are since the pad started, so one line can be an old, passing event:
    /// the keys with no readings right now come first.
    pub fn problems(&self) -> Vec<String> {
        let keys = |mask: u32| {
            (0..3)
                .filter(|k| mask & (1 << k) != 0)
                .map(|k| format!("K{}", k + 1))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut out = Vec::new();
        if self.faulted_keys != 0 {
            out.push(format!(
                "No readings from {} right now: its sensor or the module cable",
                keys(self.faulted_keys)
            ));
        }
        if self.stalls > 0 {
            out.push(format!(
                "The readings stopped {} time(s) and every key was released",
                self.stalls
            ));
        }
        if self.key_faults > 0 {
            out.push(format!(
                "A key lost its readings {} time(s) and was released",
                self.key_faults
            ));
        }
        if self.crc_errors > 0 || self.spi_errors > 0 {
            out.push(format!(
                "{} reading(s) arrived damaged over the module cable and were dropped",
                self.crc_errors + self.spi_errors
            ));
        }
        out
    }

    /// The keys whose magnet faces the other way, e.g. "K2"; empty for none
    pub fn mirrored(&self) -> String {
        (0..3)
            .filter(|k| self.mirrored_keys & (1 << k) != 0)
            .map(|k| format!("K{}", k + 1))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HeCalStage {
    #[default]
    None,
    Rest,
    Key1,
    Key2,
    Success,
    Failed,
    /// Hall Effect V3 only, after Key2
    Key3,
    /// A stage from firmware newer than this app, by its wire value. The
    /// calibration is still running: the pad's screen says what to do.
    Unknown(u32),
}

impl HeCalStage {
    /// Whether a calibration is under way (not idle and not finished)
    pub fn is_running(self) -> bool {
        !matches!(
            self,
            HeCalStage::None | HeCalStage::Success | HeCalStage::Failed
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HeCalError {
    #[default]
    None,
    RestNotStill,
    RestOutOfRange,
    RestPressed,
    SignalNotRising,
    SpanTooSmall,
    PeaksInconsistent,
    TooFewPeaks,
    TooManyPeaks,
    Timeout,
    /// An error from firmware newer than this app, by its wire value; the
    /// pad's own message says what went wrong
    Unknown(u32),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct HeCalibrationProgress {
    pub stage: HeCalStage,
    pub key_index: u32,
    pub presses_done: u32,
    pub error: HeCalError,
    pub error_message: String,
    pub raw_value: u32,
    #[serde(default)]
    pub key1_rest: u32,
    #[serde(default)]
    pub key1_full: u32,
    #[serde(default)]
    pub key2_rest: u32,
    #[serde(default)]
    pub key2_full: u32,
    #[serde(default)]
    pub key3_rest: u32,
    #[serde(default)]
    pub key3_full: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    /// D7-01: a calibration stage or error from newer firmware is kept as
    /// unknown, not read as "no calibration running"
    #[test]
    fn calibration_stages_and_errors_from_newer_firmware_stay_unknown() {
        assert_eq!(HeCalStage::from_wire(0), HeCalStage::None);
        assert_eq!(HeCalStage::from_wire(6), HeCalStage::Key3);
        assert_eq!(HeCalStage::from_wire(7), HeCalStage::Unknown(7));
        assert!(HeCalStage::Unknown(7).is_running());
        assert!(HeCalStage::Key1.is_running());
        for done in [HeCalStage::None, HeCalStage::Success, HeCalStage::Failed] {
            assert!(!done.is_running(), "{done:?}");
        }
        assert_eq!(HeCalError::from_wire(0), HeCalError::None);
        assert_eq!(HeCalError::from_wire(9), HeCalError::Timeout);
        assert_eq!(HeCalError::from_wire(10), HeCalError::Unknown(10));
    }

    /// D7-02: on the wire 0 means "keep current", so a setting of 0 would
    /// silently not apply. Only the bottom dead zone can be 0.
    #[test]
    fn he_settings_reject_zero_where_the_pad_reads_keep_current() {
        let ok = HeKeyConfig::default();
        assert!(ok.validate("Key 1").is_ok());
        let zeroed: [fn(&mut HeKeyConfig); 5] = [
            |k| k.actuation = 0,
            |k| k.release_hyst = 0,
            |k| k.top_reset = 0,
            |k| k.rt_press = 0,
            |k| k.rt_release = 0,
        ];
        for zero in zeroed {
            let mut k = ok;
            zero(&mut k);
            assert!(k.validate("Key 1").is_err(), "{k:?}");
        }
        let mut over = ok;
        over.bottom_dead_zone = HE_PCT_FULL + 1;
        assert!(over.validate("Key 1").is_err());
    }

    // Same settings and calibration as firmware/test/host/test_he_rt.c
    // (rest 2084, full 2530, floors 32/32), so both sides must agree
    fn he(actuation: u32, hyst: u32, top: u32, mode: HeRtMode, no_floor: bool) -> HeKeyConfig {
        HeKeyConfig {
            actuation,
            release_hyst: hyst,
            top_reset: top,
            rt_mode: mode,
            allow_below_noise_floor: no_floor,
            ..HeKeyConfig::default()
        }
    }

    fn counts(e: HeEffective) -> (i64, i64) {
        let c = |f: f32| (f * 446.0).round() as i64;
        (c(e.press), c(e.release))
    }

    #[test]
    fn he_health_says_what_is_wrong_in_plain_words() {
        let ok = HeHealth {
            frames: 1_200_000,
            late_frames: 4,
            long_gaps: 1,
            max_gap_us: 31_000,
            ..HeHealth::default()
        };
        // Late readings alone are not a fault: flash writes pause them
        assert!(ok.problems().is_empty());
        assert_eq!(ok.mirrored(), "");

        let bad = HeHealth {
            faulted_keys: 0b100,
            key_faults: 2,
            stalls: 1,
            crc_errors: 7,
            mirrored_keys: 0b010,
            ..ok
        };
        let p = bad.problems();
        assert_eq!(p.len(), 4);
        assert!(p[0].contains("K3"));
        assert_eq!(bad.mirrored(), "K2");
    }

    #[test]
    fn he_status_from_an_older_daemon_has_no_health() {
        let old = r#"{"key1_calibrated":true,"key2_calibrated":true,"key1_rest":2000,
            "key1_full":2500,"key2_rest":2000,"key2_full":2500}"#;
        let s: HeCalibrationStatus = serde_json::from_str(old).unwrap();
        assert!(s.health.is_none());
    }

    #[test]
    fn he_effective_matches_the_floors_of_firmware_that_moved_the_press_point() {
        let floors = HeRules::Floors(32, 32);
        let e = he_effective(&he(10, 100, 100, HeRtMode::Off, false), 2084, 2530, floors).unwrap();
        assert_eq!(counts(e), (32 + 45, 32));
        assert!(e.press_raised);
        let e = he_effective(
            &he(10, 100, 150, HeRtMode::Continuous, false),
            2084,
            2530,
            floors,
        )
        .unwrap();
        assert_eq!(counts(e), (67 + 45, 67));
        let e = he_effective(&he(10, 10, 100, HeRtMode::Off, true), 2084, 2530, floors).unwrap();
        assert_eq!(counts(e), (5, 1));
        let e = he_effective(&he(10, 10, 100, HeRtMode::Off, false), 2084, 2530, floors).unwrap();
        assert_eq!(counts(e), (64, 32));
        // Nothing raised when the setting clears the floors
        let e = he_effective(&he(500, 100, 100, HeRtMode::Off, false), 2084, 2530, floors).unwrap();
        assert_eq!(counts(e), (223, 178));
        assert!(!e.press_raised);
    }

    #[test]
    fn he_min_actuation_is_the_first_setting_used_as_is() {
        let floors = HeRules::Floors(32, 32);
        // Key 2 on the owner's pad: rest 2087, full 2611, defaults
        let k = he(10, 100, 100, HeRtMode::Normal, false);
        let min = he_min_actuation(&k, 2087, 2611, floors).unwrap();
        let at = he_effective(
            &HeKeyConfig {
                actuation: min,
                ..k
            },
            2087,
            2611,
            floors,
        )
        .unwrap();
        assert!(!at.press_raised);
        assert!(
            (at.press - 0.160).abs() < 0.002,
            "min press at {}",
            at.press
        );
        let below = HeKeyConfig {
            actuation: min - 1,
            ..k
        };
        assert!(
            he_effective(&below, 2087, 2611, floors)
                .unwrap()
                .press_raised
        );
        // A smaller release distance lowers it; the opt-out drops it to the bottom
        let small = he(10, 10, 100, HeRtMode::Normal, false);
        assert!(he_min_actuation(&small, 2087, 2611, floors).unwrap() < min);
        let open = he(10, 10, 100, HeRtMode::Normal, true);
        assert!(he_min_actuation(&open, 2087, 2611, floors).unwrap() <= 15);
    }

    #[test]
    fn he_effective_on_firmware_without_floors_uses_the_old_rule() {
        // Older firmware floored release at top reset and ignored the opt-out
        let e = he_effective(
            &he(10, 100, 100, HeRtMode::Off, true),
            2084,
            2530,
            HeRules::Legacy,
        )
        .unwrap();
        assert_eq!(counts(e), (90, 45));
    }

    // The vectors of test_low_actuation_floors in firmware/test/host/test_he_rt.c
    #[test]
    fn he_effective_keeps_the_press_point_like_the_firmware() {
        let kept = HeRules::ActuationKept(32, 32);
        let eff = |k: HeKeyConfig| he_effective(&k, 2084, 2530, kept).unwrap();
        // 20 % with a 25 % release distance: pressed where set, released at the floor
        let e = eff(he(200, 250, 100, HeRtMode::Off, false));
        assert_eq!(counts(e), (89, 32));
        assert!(e.release_shortened && !e.press_raised && !e.top_reset_lowered);
        // A release distance that fits is used whole
        let e = eff(he(200, 100, 100, HeRtMode::Off, false));
        assert_eq!(counts(e), (89, 44));
        assert!(!e.release_shortened && !e.press_raised);
        // Inside the noise the press point goes to the lowest that works
        let e = eff(he(10, 100, 100, HeRtMode::Off, false));
        assert_eq!(counts(e), (64, 32));
        assert!(e.press_raised && e.release_shortened);
        // Normal rapid trigger: as plain
        let e = eff(he(200, 250, 150, HeRtMode::Normal, false));
        assert_eq!(counts(e), (89, 32));
        assert!(e.release_shortened);
        // Continuous: the top reset is what moves
        let e = eff(he(200, 100, 250, HeRtMode::Continuous, false));
        assert_eq!(counts(e), (89, 57));
        assert_eq!((e.top_reset * 446.0).round() as i64, 57);
        assert!(e.top_reset_lowered && !e.release_shortened && !e.press_raised);
        let e = eff(he(200, 100, 100, HeRtMode::Continuous, false));
        assert_eq!((e.top_reset * 446.0).round() as i64, 45);
        assert!(!e.top_reset_lowered);
        // The opt-out: 1 % with 1 % under it
        let e = eff(he(10, 10, 100, HeRtMode::Off, true));
        assert_eq!(counts(e), (4, 1));
        // The lowest setting used as is: both floors above rest, whatever the
        // release distance
        let min =
            he_min_actuation(&he(10, 250, 250, HeRtMode::Off, false), 2084, 2530, kept).unwrap();
        assert_eq!(min, 143); // 64 counts of 446
        assert_eq!(
            he_min_actuation(
                &he(10, 10, 250, HeRtMode::Continuous, false),
                2084,
                2530,
                kept
            ),
            Some(min)
        );
    }

    #[test]
    fn he_rules_follow_what_the_firmware_reports() {
        let mut cal: HeCalibrationStatus = serde_json::from_str(
            r#"{"key1_calibrated":true,"key2_calibrated":true,"key1_rest":2000,
            "key1_full":2500,"key2_rest":2000,"key2_full":2500}"#,
        )
        .unwrap();
        assert_eq!(cal.rules(), HeRules::Legacy);
        cal.noise_floor_rest = 32;
        cal.noise_floor_movement = 32;
        assert_eq!(cal.rules(), HeRules::Floors(32, 32));
        cal.actuation_kept = true;
        assert_eq!(cal.rules(), HeRules::ActuationKept(32, 32));
        // The two floors differ on firmware that measured them apart
        cal.noise_floor_rest = 52;
        cal.noise_floor_movement = 12;
        assert_eq!(cal.rules(), HeRules::ActuationKept(52, 12));
        assert_eq!(cal.neighbour_shake, 0);
    }

    #[test]
    fn he_movement_says_what_the_pad_uses_and_what_a_neighbour_can_shake() {
        // The floors and the shake the firmware reports (HE_NOISE_LIMITS and
        // HE_NEIGHBOUR_SHAKE in he_backend.c), on a 700-count key
        let cal = HeCalibrationStatus {
            noise_floor_rest: 52,
            noise_floor_movement: 12,
            actuation_kept: true,
            neighbour_shake: 48,
            ..Default::default()
        };
        let at = |pct, allow| he_movement(pct, allow, 2200, 2900, &cal).unwrap();
        let counts = |m: HeMovement| (m.used * 700.0).round() as i64;
        // 1 % is 7 counts: under the sensor's noise, the pad uses 12
        let m = at(10, false);
        assert_eq!(counts(m), 12);
        assert!(m.raised);
        assert_eq!(m.shaken.map(|s| (s * 700.0).round() as i64), Some(48));
        // 2 % is 14 counts: used as set, and a neighbour can still shake it
        let m = at(20, false);
        assert_eq!(counts(m), 14);
        assert!(!m.raised && m.shaken.is_some());
        // 7 % is 49 counts: clear of both
        let m = at(70, false);
        assert_eq!(counts(m), 49);
        assert!(!m.raised && m.shaken.is_none());
        // The opt-out: as set down to one count
        let m = at(10, true);
        assert_eq!(counts(m), 7);
        assert!(!m.raised && m.shaken.is_some());
        assert!(he_movement(10, false, 2900, 2900, &cal).is_none());

        // Firmware predating the shake: its 32-count floor, and no warning
        let old = HeCalibrationStatus {
            noise_floor_rest: 32,
            noise_floor_movement: 32,
            actuation_kept: true,
            ..Default::default()
        };
        let m = he_movement(20, false, 2200, 2900, &old).unwrap();
        assert_eq!(counts(m), 32);
        assert!(m.raised && m.shaken.is_none());
        // Firmware predating the floors: 32 counts, the opt-out unknown to it
        let m = he_movement(20, true, 2200, 2900, &HeCalibrationStatus::default()).unwrap();
        assert_eq!(counts(m), 32);
        assert!(m.raised && m.shaken.is_none());
    }

    #[test]
    fn he_effective_matches_the_floors_this_firmware_reports() {
        // rest 52, movement 12 (test_he_rt.c, the same vectors)
        let kept = HeRules::ActuationKept(52, 12);
        let at = |c: HeKeyConfig| he_effective(&c, 2200, 2900, kept).unwrap();
        // 1 %: the press point is the two floors added, 64 counts, as before
        let e = at(he(10, 10, 10, HeRtMode::Off, false));
        assert_eq!(
            ((e.press * 700.0).round(), (e.release * 700.0).round()),
            (64.0, 52.0)
        );
        assert!(e.press_raised && !e.release_shortened);
        assert_eq!(
            he_min_actuation(&he(10, 250, 250, HeRtMode::Off, false), 2200, 2900, kept),
            Some(91) // 64 counts of 700
        );
        // A 3 % release distance is used as set: 21 counts
        let e = at(he(200, 30, 100, HeRtMode::Off, false));
        assert_eq!(
            ((e.press * 700.0).round(), (e.release * 700.0).round()),
            (140.0, 119.0)
        );
    }

    #[test]
    fn test_he_rt_mode_wire() {
        assert_eq!(HeRtMode::Off.to_wire(), 1);
        assert_eq!(HeRtMode::Normal.to_wire(), 2);
        assert_eq!(HeRtMode::Continuous.to_wire(), 3);
        assert_eq!(HeRtMode::from_wire(1), Some(HeRtMode::Off));
        assert_eq!(HeRtMode::from_wire(2), Some(HeRtMode::Normal));
        assert_eq!(HeRtMode::from_wire(3), Some(HeRtMode::Continuous));
        assert_eq!(HeRtMode::from_wire(0), None);
        // A mode from newer firmware goes back as "keep current"
        assert_eq!(HeRtMode::from_wire(4), Some(HeRtMode::Unknown(4)));
        assert_eq!(HeRtMode::Unknown(4).to_wire(), 0);
    }

    #[test]
    fn test_he_key_config_validation() {
        let mut cfg = DeviceConfig::default();
        assert!(cfg.validate().is_ok());

        cfg.key1_he = Some(HeKeyConfig::default());
        assert!(cfg.validate().is_ok());

        cfg.key1_he = Some(HeKeyConfig {
            actuation: 1001,
            ..Default::default()
        });
        assert!(cfg.validate().is_err());

        cfg.key1_he = Some(HeKeyConfig {
            actuation: 500,
            rt_press: 1001,
            ..Default::default()
        });
        assert!(cfg.validate().is_err());
    }
}
