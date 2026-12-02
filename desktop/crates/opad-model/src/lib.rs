use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub mod board_test;
pub mod diag;
pub mod log;
pub mod paths;
pub mod result_anim;
pub mod swipe;
pub mod tap_rate;
pub mod tosu_source;
pub mod ui_source;

pub use log::{LogEntry, LogLevel, LogSource};

/// Key edge to HID report submit latency, measured on the device
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LatencyStats {
    pub samples: u32,
    pub p50_us: u32,
    pub p99_us: u32,
    pub p999_us: u32,
    pub max_us: u32,
    /// Key changes that waited for the next USB poll (endpoint busy) and were resent
    pub deferred_reports: u32,
}

/// Operational mode of the system (§11)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeMode {
    #[default]
    Idle,
    Playing,
    Cooldown,
    Sync,
}

/// Source of active counters (§31)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CounterSource {
    #[default]
    Device,
    Pc,
}

/// Information when a connected device has an incompatible protocol version
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncompatibleDevice {
    pub firmware_version: String,
    pub protocol_version: u32,
    /// What its HelloAck said besides, which is all a firmware update needs:
    /// that is the one thing still done to such a pad
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub board_profile: String,
    #[serde(default)]
    pub running_partition: Option<String>,
}

/// Device hardware & firmware metadata
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DeviceInfo {
    pub device_id: String,
    pub board_profile: String,
    pub firmware_version: String,
    pub protocol_version: u32,
    /// Which app partition the running image booted from (§U-3a): `ota_0`,
    /// `ota_1`, or `factory` on a pad still using the pre-OTA single-app
    /// table. `None` for firmware that predates the field, which is the same
    /// thing as "this pad needs a serial reflash before OTA is possible".
    #[serde(default)]
    pub running_partition: Option<String>,
    /// The pad has Hall Effect key input hardware available
    #[serde(default)]
    pub he_input: bool,
    /// The pad supports Hall Effect calibration storage
    #[serde(default)]
    pub he_calibration: bool,
    /// Keys the pad reads now: 3 with a Hall Effect V3 module, otherwise 2
    /// (also from firmware that predates key 3)
    #[serde(default = "default_key_count")]
    pub key_count: u32,
    /// The module the pad found at boot. `Unknown` from firmware that
    /// predates it (and then the key pin settings stay offered)
    #[serde(default)]
    pub input_module: board_test::InputModule,
}

impl DeviceInfo {
    /// Whether to offer the key pin settings: only for switches wired to the
    /// header by hand. A module fixes its pins (the carrier routes them).
    pub fn key_pins_configurable(&self) -> bool {
        matches!(
            self.input_module,
            board_test::InputModule::None | board_test::InputModule::Unknown
        )
        // Not Other: a module newer than this app has routed pins of its own (D7-I5)
    }
}

fn default_key_count() -> u32 {
    2
}

/// Key 3 (Hall Effect V3): its own counters, apart from keys 1 and 2 and
/// never part of their reconciliation
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Key3Counters {
    pub lifetime: u64,
    pub map: u32,
}

/// Press counters maintained on both device and host (§12, §13)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CounterState {
    pub device_id: String,
    pub counter_generation: u32,
    pub lifetime_key1: u64,
    pub lifetime_key2: u64,
    #[serde(default)]
    pub map_key1: u32,
    #[serde(default)]
    pub map_key2: u32,
}

impl CounterState {
    pub fn total_lifetime_presses(&self) -> u64 {
        self.lifetime_key1.saturating_add(self.lifetime_key2)
    }
}

/// A header GPIO a key switch can be wired to (switch to GND, internal pull-up)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyPin {
    pub gpio: u32,
    /// Waveshare header (P1 / P2) and pin number
    pub header: &'static str,
    pub pin: u8,
}

impl std::fmt::Display for KeyPin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "GPIO{} ({} pin {})", self.gpio, self.header, self.pin)
    }
}

/// Key switch pins supported on the Waveshare ESP32-S3-Touch-LCD-2, from its schematic.
/// Mirrors KEY_GPIO_ALLOWED in firmware/main/config/config_validate.c.
/// Left out: GPIO19/20 (USB D-/D+), GPIO43/44 (UART0 console), GPIO47/48 (touch and IMU I2C),
/// GPIO17 (CAM_PWDN, pulled down on the board). The rest are camera pins, free with no camera.
pub const KEY_PINS: &[KeyPin] = &[
    KeyPin {
        gpio: 2,
        header: "P1",
        pin: 1,
    },
    KeyPin {
        gpio: 4,
        header: "P1",
        pin: 2,
    },
    KeyPin {
        gpio: 6,
        header: "P1",
        pin: 3,
    },
    KeyPin {
        gpio: 7,
        header: "P1",
        pin: 9,
    },
    KeyPin {
        gpio: 9,
        header: "P2",
        pin: 12,
    },
    KeyPin {
        gpio: 10,
        header: "P1",
        pin: 10,
    },
    KeyPin {
        gpio: 11,
        header: "P2",
        pin: 9,
    },
    KeyPin {
        gpio: 12,
        header: "P2",
        pin: 10,
    },
    KeyPin {
        gpio: 13,
        header: "P2",
        pin: 8,
    },
    KeyPin {
        gpio: 14,
        header: "P2",
        pin: 11,
    },
    KeyPin {
        gpio: 15,
        header: "P2",
        pin: 7,
    },
    KeyPin {
        gpio: 16,
        header: "P1",
        pin: 4,
    },
    KeyPin {
        gpio: 18,
        header: "P1",
        pin: 6,
    },
    KeyPin {
        gpio: 21,
        header: "P1",
        pin: 7,
    },
];

pub const DEFAULT_KEY1_GPIO: u32 = 14;
pub const DEFAULT_KEY2_GPIO: u32 = 9;

pub fn key_pin(gpio: u32) -> Option<KeyPin> {
    KEY_PINS.iter().copied().find(|p| p.gpio == gpio)
}

/// Key 3's default: 'C', after Z and X
pub const DEFAULT_KEY3_HID_USAGE: u32 = 0x06;
/// Keys 1 and 2 count toward totals and the tap rate
pub const DEFAULT_GAME_KEYS: u32 = 0b011;

/// Screen brightness the pad accepts, in percent
pub const BRIGHTNESS_RANGE: std::ops::RangeInclusive<u32> = 0..=100;
/// `display_sleep_seconds` for a screen that never turns off
pub const DISPLAY_SLEEP_NEVER: u32 = 0;
/// Screen sleep times the pad accepts besides `DISPLAY_SLEEP_NEVER`, in
/// seconds (firmware/main/config/config_validate.c)
pub const DISPLAY_SLEEP_RANGE: std::ops::RangeInclusive<u32> = 10..=86400;
/// Screen updates per second during a map
pub const GAMEPLAY_HZ_RANGE: std::ops::RangeInclusive<u32> = 1..=30;

fn default_key3_usage() -> u32 {
    DEFAULT_KEY3_HID_USAGE
}

fn default_game_keys() -> u32 {
    DEFAULT_GAME_KEYS
}

fn default_key1_gpio() -> u32 {
    DEFAULT_KEY1_GPIO
}

fn default_key2_gpio() -> u32 {
    DEFAULT_KEY2_GPIO
}

/// A key may be given a pin from [`KEY_PINS`], or keep the one it already
/// has (`current`). Firmware from before 26f5159 accepted pins it no longer
/// does (GPIO 8, the carrier's module-ID line), and a pad still set to one
/// must be able to change its other settings.
fn validate_key_gpios(
    key1_gpio: u32,
    key2_gpio: u32,
    current: Option<(u32, u32)>,
) -> Result<(), String> {
    let kept = |gpio: u32, now: Option<u32>| now == Some(gpio);
    if key_pin(key1_gpio).is_none() && !kept(key1_gpio, current.map(|c| c.0)) {
        return Err(format!("Unsupported key 1 pin: GPIO{}", key1_gpio));
    }
    if key_pin(key2_gpio).is_none() && !kept(key2_gpio, current.map(|c| c.1)) {
        return Err(format!("Unsupported key 2 pin: GPIO{}", key2_gpio));
    }
    if key1_gpio == key2_gpio {
        return Err(format!("Key 1 and key 2 cannot share GPIO{}", key1_gpio));
    }
    Ok(())
}

/// What a swipe on the pad's touchscreen does. Volume steps repeat along a
/// long drag; everything else fires once per touch. The wire values are
/// opad.proto's `SwipeAction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwipeAction {
    None,
    /// osu!'s volume while osu! is active, otherwise the system volume
    VolumeUp,
    VolumeDown,
    PrevTrack,
    NextTrack,
    PlayPause,
    Mute,
    /// The configured keyboard key (`swipe_*_key`). Never sent during a map.
    Key,
    /// An action from firmware newer than this app, by its wire value. It is
    /// shown as such and left as it is: saving sends "keep current" for it,
    /// never this app's default in its place.
    Unknown(u32),
}

impl SwipeAction {
    pub const ALL: [SwipeAction; 8] = [
        SwipeAction::None,
        SwipeAction::VolumeUp,
        SwipeAction::VolumeDown,
        SwipeAction::PrevTrack,
        SwipeAction::NextTrack,
        SwipeAction::PlayPause,
        SwipeAction::Mute,
        SwipeAction::Key,
    ];

    /// What a SetConfig carries: 0, "keep current", for an action this app
    /// does not know
    pub fn to_wire(self) -> u32 {
        match self {
            SwipeAction::Unknown(_) => 0,
            known => known.stored(),
        }
    }

    /// The pad's own value, as the PC keeps it
    pub fn stored(self) -> u32 {
        match self {
            SwipeAction::None => 1,
            SwipeAction::PrevTrack => 2,
            SwipeAction::NextTrack => 3,
            SwipeAction::PlayPause => 4,
            SwipeAction::Mute => 5,
            SwipeAction::Key => 6,
            SwipeAction::VolumeUp => 7,
            SwipeAction::VolumeDown => 8,
            SwipeAction::Unknown(value) => value,
        }
    }

    /// `None` for 0 (keep current, or firmware without swipes). A value this
    /// app has no name for is kept as [`SwipeAction::Unknown`].
    pub fn from_wire(value: u32) -> Option<SwipeAction> {
        if value == 0 {
            return None;
        }
        Some(
            SwipeAction::ALL
                .into_iter()
                .find(|a| a.stored() == value)
                .unwrap_or(SwipeAction::Unknown(value)),
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            SwipeAction::None => "Nothing",
            SwipeAction::VolumeUp => "Volume up",
            SwipeAction::VolumeDown => "Volume down",
            SwipeAction::PrevTrack => "Previous track",
            SwipeAction::NextTrack => "Next track",
            SwipeAction::PlayPause => "Play / pause",
            SwipeAction::Mute => "Mute",
            SwipeAction::Key => "Keyboard key",
            SwipeAction::Unknown(_) => "Set by newer pad firmware",
        }
    }
}

impl std::fmt::Display for SwipeAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

pub const DEFAULT_SWIPE_LEFT: SwipeAction = SwipeAction::PrevTrack;
pub const DEFAULT_SWIPE_RIGHT: SwipeAction = SwipeAction::NextTrack;
pub const DEFAULT_SWIPE_UP: SwipeAction = SwipeAction::VolumeUp;
pub const DEFAULT_SWIPE_DOWN: SwipeAction = SwipeAction::VolumeDown;

fn default_swipe_left() -> SwipeAction {
    DEFAULT_SWIPE_LEFT
}

fn default_swipe_right() -> SwipeAction {
    DEFAULT_SWIPE_RIGHT
}

fn default_swipe_up() -> SwipeAction {
    DEFAULT_SWIPE_UP
}

fn default_swipe_down() -> SwipeAction {
    DEFAULT_SWIPE_DOWN
}

fn validate_swipe(side: &str, action: SwipeAction, key: u32) -> Result<(), String> {
    if key != 0 && !(0x04..=0xE7).contains(&key) {
        return Err(format!("Invalid {} swipe key: 0x{:02X}", side, key));
    }
    if action == SwipeAction::Key && key == 0 {
        return Err(format!("The {} swipe needs a key to send", side));
    }
    Ok(())
}

/// Device configuration parameters (§37)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceConfig {
    pub key1_hid_usage: u32,        // Default: 0x1D ('Z')
    pub key2_hid_usage: u32,        // Default: 0x1B ('X')
    pub debounce_us: u32,           // Default: 5000 (5ms)
    pub brightness: u32,            // 0..100, default: 100
    pub display_sleep_seconds: u32, // Default: 600 (10 min)
    pub gameplay_display_hz: u32,   // Default: 10
    pub tosu_endpoint: String,      // Default: "ws://127.0.0.1:24050/websocket/v2"
    #[serde(default = "default_key1_gpio")]
    pub key1_gpio: u32, // Default: 14
    #[serde(default = "default_key2_gpio")]
    pub key2_gpio: u32, // Default: 9
    #[serde(default = "default_swipe_left")]
    pub swipe_left_action: SwipeAction,
    #[serde(default = "default_swipe_right")]
    pub swipe_right_action: SwipeAction,
    /// HID usage for [`SwipeAction::Key`], 0 = none
    #[serde(default)]
    pub swipe_left_key: u32,
    #[serde(default)]
    pub swipe_right_key: u32,
    #[serde(default = "default_swipe_up")]
    pub swipe_up_action: SwipeAction,
    #[serde(default = "default_swipe_down")]
    pub swipe_down_action: SwipeAction,
    #[serde(default)]
    pub swipe_up_key: u32,
    #[serde(default)]
    pub swipe_down_key: u32,
    /// HID modifier bits held with each swipe's key ([`swipe::MOD_CTRL`]...)
    #[serde(default)]
    pub swipe_up_modifiers: u32,
    #[serde(default)]
    pub swipe_down_modifiers: u32,
    #[serde(default)]
    pub swipe_left_modifiers: u32,
    #[serde(default)]
    pub swipe_right_modifiers: u32,
    /// What the pad plays on osu!'s results screen, per grade. Kept on the
    /// PC: the daemon picks the animation and sends `PlayAnimation`.
    #[serde(default)]
    pub result_animations: result_anim::ResultAnimations,
    /// Per-key Hall Effect settings (None = not configured/default factory)
    #[serde(default)]
    pub key1_he: Option<HeKeyConfig>,
    #[serde(default)]
    pub key2_he: Option<HeKeyConfig>,
    /// Key 3 (Hall Effect V3) HID usage; 0 sends nothing
    #[serde(default = "default_key3_usage")]
    pub key3_hid_usage: u32,
    #[serde(default)]
    pub key3_he: Option<HeKeyConfig>,
    /// The keys whose presses count toward the total, tap rate and map stats:
    /// bit k = key k+1. Every key keeps its own lifetime counter.
    #[serde(default = "default_game_keys")]
    pub game_keys: u32,
}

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

impl HeRtMode {
    /// What a SetConfig carries: 0, "keep current", for a mode this app does
    /// not know
    pub fn to_wire(self) -> u32 {
        match self {
            HeRtMode::Off => 1,
            HeRtMode::Normal => 2,
            HeRtMode::Continuous => 3,
            HeRtMode::Unknown(_) => 0,
        }
    }

    /// `None` for 0 (keep current, or firmware without rapid trigger)
    pub fn from_wire(value: u32) -> Option<Self> {
        match value {
            0 => None,
            1 => Some(HeRtMode::Off),
            2 => Some(HeRtMode::Normal),
            3 => Some(HeRtMode::Continuous),
            other => Some(HeRtMode::Unknown(other)),
        }
    }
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
        Self {
            actuation: 500,
            release_hyst: 250,
            top_reset: 250,
            rt_press: 250,
            rt_release: 250,
            bottom_dead_zone: 150,
            rt_mode: HeRtMode::Off,
            allow_below_noise_floor: false,
        }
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

/// A Hall Effect setting's full scale: settings are in 0.1 % of the travel
pub const HE_PCT_FULL: u32 = 1000;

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
        HeRules::Legacy => ((32, 32), true, false),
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
    pub fn from_wire(value: u32) -> Self {
        match value {
            0 => HeCalStage::None,
            1 => HeCalStage::Rest,
            2 => HeCalStage::Key1,
            3 => HeCalStage::Key2,
            4 => HeCalStage::Success,
            5 => HeCalStage::Failed,
            6 => HeCalStage::Key3,
            other => HeCalStage::Unknown(other),
        }
    }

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

impl HeCalError {
    pub fn from_wire(value: u32) -> Self {
        match value {
            0 => HeCalError::None,
            1 => HeCalError::RestNotStill,
            2 => HeCalError::RestOutOfRange,
            3 => HeCalError::RestPressed,
            4 => HeCalError::SignalNotRising,
            5 => HeCalError::SpanTooSmall,
            6 => HeCalError::PeaksInconsistent,
            7 => HeCalError::TooFewPeaks,
            8 => HeCalError::TooManyPeaks,
            9 => HeCalError::Timeout,
            other => HeCalError::Unknown(other),
        }
    }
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

impl Default for DeviceConfig {
    fn default() -> Self {
        Self {
            key1_hid_usage: 0x1D, // 'Z'
            key2_hid_usage: 0x1B, // 'X'
            debounce_us: 5000,
            brightness: 100,
            display_sleep_seconds: 600,
            gameplay_display_hz: 10,
            tosu_endpoint: "ws://127.0.0.1:24050/websocket/v2".to_string(),
            key1_gpio: DEFAULT_KEY1_GPIO,
            key2_gpio: DEFAULT_KEY2_GPIO,
            swipe_left_action: DEFAULT_SWIPE_LEFT,
            swipe_right_action: DEFAULT_SWIPE_RIGHT,
            swipe_left_key: 0,
            swipe_right_key: 0,
            swipe_up_action: DEFAULT_SWIPE_UP,
            swipe_down_action: DEFAULT_SWIPE_DOWN,
            swipe_up_key: 0,
            swipe_down_key: 0,
            swipe_up_modifiers: 0,
            swipe_down_modifiers: 0,
            swipe_left_modifiers: 0,
            swipe_right_modifiers: 0,
            result_animations: result_anim::ResultAnimations::default(),
            key1_he: None,
            key2_he: None,
            key3_hid_usage: DEFAULT_KEY3_HID_USAGE,
            key3_he: None,
            game_keys: DEFAULT_GAME_KEYS,
        }
    }
}

impl DeviceConfig {
    /// Every rule, with both key pins from [`KEY_PINS`]
    pub fn validate(&self) -> Result<(), String> {
        self.validate_settings()?;
        validate_key_gpios(self.key1_gpio, self.key2_gpio, None)
    }

    /// [`validate`](Self::validate) for a change to the pad's `current`
    /// config: a key may keep a pin outside [`KEY_PINS`] that it already has
    /// (set by older firmware), but a new pin must be one of them
    pub fn validate_update(&self, current: &DeviceConfig) -> Result<(), String> {
        self.validate_settings()?;
        validate_key_gpios(
            self.key1_gpio,
            self.key2_gpio,
            Some((current.key1_gpio, current.key2_gpio)),
        )
    }

    fn validate_settings(&self) -> Result<(), String> {
        if self.key1_hid_usage < 0x04 || self.key1_hid_usage > 0xE7 {
            return Err(format!(
                "Invalid key1 HID usage: 0x{:02X}",
                self.key1_hid_usage
            ));
        }
        if self.key2_hid_usage < 0x04 || self.key2_hid_usage > 0xE7 {
            return Err(format!(
                "Invalid key2 HID usage: 0x{:02X}",
                self.key2_hid_usage
            ));
        }
        if self.debounce_us < 500 || self.debounce_us > 20000 {
            return Err(format!(
                "Debounce lockout must be between 500 and 20000 µs (got {})",
                self.debounce_us
            ));
        }
        if !BRIGHTNESS_RANGE.contains(&self.brightness) {
            return Err(format!(
                "Brightness must be between {} and {} (got {})",
                BRIGHTNESS_RANGE.start(),
                BRIGHTNESS_RANGE.end(),
                self.brightness
            ));
        }
        if self.display_sleep_seconds != DISPLAY_SLEEP_NEVER
            && !DISPLAY_SLEEP_RANGE.contains(&self.display_sleep_seconds)
        {
            return Err(format!(
                "Display sleep must be {} or {}..={} seconds (got {})",
                DISPLAY_SLEEP_NEVER,
                DISPLAY_SLEEP_RANGE.start(),
                DISPLAY_SLEEP_RANGE.end(),
                self.display_sleep_seconds
            ));
        }
        if !GAMEPLAY_HZ_RANGE.contains(&self.gameplay_display_hz) {
            return Err(format!(
                "Gameplay display Hz must be between {} and {} (got {})",
                GAMEPLAY_HZ_RANGE.start(),
                GAMEPLAY_HZ_RANGE.end(),
                self.gameplay_display_hz
            ));
        }
        validate_swipe("left", self.swipe_left_action, self.swipe_left_key)?;
        validate_swipe("right", self.swipe_right_action, self.swipe_right_key)?;
        validate_swipe("up", self.swipe_up_action, self.swipe_up_key)?;
        validate_swipe("down", self.swipe_down_action, self.swipe_down_key)?;
        for (side, mods) in [
            ("up", self.swipe_up_modifiers),
            ("down", self.swipe_down_modifiers),
            ("left", self.swipe_left_modifiers),
            ("right", self.swipe_right_modifiers),
        ] {
            if mods > 0xFF {
                return Err(format!("Invalid {} swipe modifiers: 0x{:X}", side, mods));
            }
        }
        if let Some(he) = &self.key1_he {
            he.validate("key 1")?;
        }
        if let Some(he) = &self.key2_he {
            he.validate("key 2")?;
        }
        if self.key3_hid_usage != 0 && !(0x04..=0xE7).contains(&self.key3_hid_usage) {
            return Err(format!(
                "Invalid key3 HID usage: 0x{:02X}",
                self.key3_hid_usage
            ));
        }
        if let Some(he) = &self.key3_he {
            he.validate("key 3")?;
        }
        // osu!standard plays with two keys, never three
        if self.game_keys == 0 || self.game_keys > 0b111 || self.game_keys.count_ones() > 2 {
            return Err(format!(
                "Game keys must name one or two of keys 1-3 (got 0b{:b})",
                self.game_keys
            ));
        }
        Ok(())
    }

    pub fn key1_char(&self) -> String {
        hid_usage_to_char(self.key1_hid_usage)
    }

    pub fn key2_char(&self) -> String {
        hid_usage_to_char(self.key2_hid_usage)
    }

    pub fn key3_char(&self) -> String {
        if self.key3_hid_usage == 0 {
            "none".to_string()
        } else {
            hid_usage_to_char(self.key3_hid_usage)
        }
    }

    /// Whether key `key` (1-3) is a game key
    pub fn is_game_key(&self, key: u8) -> bool {
        (1..=3).contains(&key) && self.game_keys & (1 << (key - 1)) != 0
    }

    /// Which tap-rate finger a game key's press goes to: the lowest game key
    /// is the first (0), the other the second (1). `None` for other keys.
    pub fn game_key_slot(&self, key: u8) -> Option<usize> {
        if !self.is_game_key(key) {
            return None;
        }
        let lowest = (1..=3u8).find(|&k| self.is_game_key(k))?;
        Some(if key == lowest { 0 } else { 1 })
    }
}

/// A game keys mask (`DeviceConfig::game_keys`) as "K1 + K2"
pub fn game_keys_names(game_keys: u32) -> String {
    let names: Vec<String> = (1..=3u8)
        .filter(|&k| game_keys & (1 << (k - 1)) != 0)
        .map(|k| format!("K{k}"))
        .collect();
    names.join(" + ")
}

/// Helper converting standard HID usage to character representation
pub fn hid_usage_to_char(usage: u32) -> String {
    match usage {
        0x04..=0x1D => {
            let ch = (b'A' + (usage - 0x04) as u8) as char;
            ch.to_string()
        }
        0x1E..=0x27 => {
            let num = (usage - 0x1E + 1) % 10;
            num.to_string()
        }
        _ => format!("0x{:02X}", usage),
    }
}

/// Helper converting string/character to HID keyboard usage
pub fn char_to_hid_usage(ch: &str) -> Option<u32> {
    let s = ch.trim().to_uppercase();
    if s.len() == 1 {
        let c = s.chars().next()?;
        if c.is_ascii_alphabetic() {
            return Some(0x04 + (c as u32 - 'A' as u32));
        }
        if c.is_ascii_digit() {
            if c == '0' {
                return Some(0x27);
            }
            return Some(0x1E + (c as u32 - '1' as u32));
        }
    }
    if let Some(rest) = s.strip_prefix("0X") {
        return u32::from_str_radix(rest, 16).ok();
    }
    None
}

/// Live gameplay telemetry from tosu (§15)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct GameplayTelemetry {
    pub is_playing: bool,
    pub title: String,
    #[serde(default)]
    pub live_time_ms: f64, // Song position; jumps back on retry
    /// Every UI data source this frame provides (see `ui_source`)
    #[serde(default)]
    pub values: Vec<(u8, ui_source::SourceValue)>,
    /// What is being played, recorded with each attempt's tap rate
    #[serde(default)]
    pub beatmap: tap_rate::BeatmapRef,
    /// The play has failed: the attempt is over even though osu! is still in
    /// its play state until the retry or the exit
    #[serde(default)]
    pub failed: bool,
    /// Song position and note range, for the song rate. None when tosu does
    /// not say where the notes are.
    #[serde(skip)]
    pub clock: Option<tap_rate::SongClock>,
    /// The play is someone else's: a replay, or spectating. Its presses are
    /// not the player's, so its tap rate is not measured.
    #[serde(default)]
    pub other_player: bool,
    /// osu! is on the results screen, showing this rank ("SS", "SH", "A",
    /// ...). None on every other screen.
    #[serde(default)]
    pub results_grade: Option<String>,
}

/// tosu's key counters (`/websocket/v2/precise`), sent when either changes.
/// osu! counts the player's K1/K2 key-downs during a play.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyCounts {
    pub k1: u32,
    pub k2: u32,
    /// When this daemon received the frame; the tap rate is measured on it
    pub at: std::time::Instant,
}

/// Portable JSON Backup Format (§21)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonBackup {
    pub format_version: u32,
    pub exported_at: DateTime<Utc>,
    pub device: JsonBackupDevice,
    pub stats: JsonBackupStats,
    pub config: JsonBackupConfig,
}

/// Every pad's USB serial number and HelloAck device_id start with this
pub const DEVICE_ID_PREFIX: &str = "OPAD-";
/// What firmware up to 1.0.0-rc put before the MAC. The same pad: kept only so
/// an older pad, its stored row and its backups still map to `OPAD-<MAC>`.
pub const LEGACY_DEVICE_ID_PREFIX: &str = "OSUPAD-";

/// The part after the prefix (the MAC), for either prefix
pub fn device_id_suffix(id: &str) -> Option<&str> {
    id.strip_prefix(DEVICE_ID_PREFIX)
        .or_else(|| id.strip_prefix(LEGACY_DEVICE_ID_PREFIX))
}

/// A pad's ID as the app keeps it: an older firmware's `OSUPAD-<MAC>` is the
/// same pad as `OPAD-<MAC>`. Anything else is returned unchanged.
pub fn canonical_device_id(id: &str) -> String {
    match id.strip_prefix(LEGACY_DEVICE_ID_PREFIX) {
        Some(mac) => format!("{DEVICE_ID_PREFIX}{mac}"),
        None => id.to_string(),
    }
}

fn de_canonical_device_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    String::deserialize(d).map(|id| canonical_device_id(&id))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonBackupDevice {
    /// Read in canonical form, so a backup made with older firmware matches the pad
    #[serde(deserialize_with = "de_canonical_device_id")]
    pub device_id: String,
    pub board_profile: String,
    pub counter_generation: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonBackupStats {
    pub lifetime_key1: u64,
    pub lifetime_key2: u64,
    /// Key 3's lifetime count. Only written for a three-key pad whose count
    /// is known (it is connected); absent, an import leaves the pad's as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifetime_key3: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonBackupConfig {
    pub key1: String,
    pub key2: String,
    pub debounce_us: u32,
    pub brightness: u32,
    pub display_sleep_seconds: u32,
    pub gameplay_display_hz: u32,
    #[serde(default = "default_key1_gpio")]
    pub key1_gpio: u32,
    #[serde(default = "default_key2_gpio")]
    pub key2_gpio: u32,
    // Backups from before swipes have none of these: the defaults
    #[serde(default = "default_swipe_left")]
    pub swipe_left_action: SwipeAction,
    #[serde(default = "default_swipe_right")]
    pub swipe_right_action: SwipeAction,
    #[serde(default)]
    pub swipe_left_key: u32,
    #[serde(default)]
    pub swipe_right_key: u32,
    #[serde(default = "default_swipe_up")]
    pub swipe_up_action: SwipeAction,
    #[serde(default = "default_swipe_down")]
    pub swipe_down_action: SwipeAction,
    #[serde(default)]
    pub swipe_up_key: u32,
    #[serde(default)]
    pub swipe_down_key: u32,
    #[serde(default)]
    pub swipe_up_modifiers: u32,
    #[serde(default)]
    pub swipe_down_modifiers: u32,
    #[serde(default)]
    pub swipe_left_modifiers: u32,
    #[serde(default)]
    pub swipe_right_modifiers: u32,
    /// Backups predating result animations restore the defaults
    #[serde(default)]
    pub result_animations: result_anim::ResultAnimations,
    /// What key 3 types, like key1/key2, or "none" for nothing. Only written
    /// for a three-key pad; absent (older backups, two-key pads), an import
    /// leaves key 3 and the game keys as they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key3: Option<String>,
    /// The game keys (`DeviceConfig::game_keys`), with `key3`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_keys: Option<u32>,
    /// A Hall Effect pad's key settings (actuation, rapid trigger, dead
    /// zone). Absent in older backups and for MX pads: an import leaves the
    /// pad's own as they are. Calibration is per sensor and never in a
    /// backup (D7-I4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key1_he: Option<HeKeyConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key2_he: Option<HeKeyConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key3_he: Option<HeKeyConfig>,
}

impl JsonBackupConfig {
    /// Key 3's HID usage: `None` when the backup does not set key 3, 0 for
    /// "none", an error when it names no key
    pub fn key3_hid_usage(&self) -> Result<Option<u32>, String> {
        match self.key3.as_deref() {
            None => Ok(None),
            Some(k) if k.trim().eq_ignore_ascii_case("none") => Ok(Some(0)),
            Some(k) => char_to_hid_usage(k)
                .map(Some)
                .ok_or_else(|| format!("Invalid key3 mapping: {}", k)),
        }
    }
}

impl JsonBackup {
    pub fn new(info: &DeviceInfo, counters: &CounterState, config: &DeviceConfig) -> Self {
        // Key 3 and the game keys only mean something on a three-key pad
        let three = info.key_count >= 3;
        Self {
            format_version: 1,
            exported_at: Utc::now(),
            device: JsonBackupDevice {
                device_id: info.device_id.clone(),
                board_profile: info.board_profile.clone(),
                counter_generation: counters.counter_generation,
            },
            stats: JsonBackupStats {
                lifetime_key1: counters.lifetime_key1,
                lifetime_key2: counters.lifetime_key2,
                lifetime_key3: None,
            },
            config: JsonBackupConfig {
                key1: config.key1_char(),
                key2: config.key2_char(),
                debounce_us: config.debounce_us,
                brightness: config.brightness,
                display_sleep_seconds: config.display_sleep_seconds,
                gameplay_display_hz: config.gameplay_display_hz,
                key1_gpio: config.key1_gpio,
                key2_gpio: config.key2_gpio,
                swipe_left_action: config.swipe_left_action,
                swipe_right_action: config.swipe_right_action,
                swipe_left_key: config.swipe_left_key,
                swipe_right_key: config.swipe_right_key,
                swipe_up_action: config.swipe_up_action,
                swipe_down_action: config.swipe_down_action,
                swipe_up_key: config.swipe_up_key,
                swipe_down_key: config.swipe_down_key,
                swipe_up_modifiers: config.swipe_up_modifiers,
                swipe_down_modifiers: config.swipe_down_modifiers,
                swipe_left_modifiers: config.swipe_left_modifiers,
                swipe_right_modifiers: config.swipe_right_modifiers,
                result_animations: config.result_animations,
                key3: three.then(|| config.key3_char()),
                game_keys: three.then_some(config.game_keys),
                key1_he: config.key1_he,
                key2_he: config.key2_he,
                key3_he: config.key3_he,
            },
        }
    }

    /// Records key 3's lifetime count, for a three-key pad whose count is known
    pub fn with_key3_lifetime(mut self, lifetime_key3: Option<u64>) -> Self {
        self.stats.lifetime_key3 = lifetime_key3;
        self
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.format_version != 1 {
            return Err(format!(
                "Unsupported backup format version: {}",
                self.format_version
            ));
        }
        if self.device.board_profile != "waveshare_esp32s3_touch_lcd_2" {
            return Err(format!(
                "Unsupported board profile: {}",
                self.device.board_profile
            ));
        }
        if self.stats.lifetime_key1 > i64::MAX as u64 {
            return Err("lifetime_key1 exceeds maximum integer size".to_string());
        }
        if self.stats.lifetime_key2 > i64::MAX as u64 {
            return Err("lifetime_key2 exceeds maximum integer size".to_string());
        }
        if self
            .stats
            .lifetime_key3
            .is_some_and(|k| k > i64::MAX as u64)
        {
            return Err("lifetime_key3 exceeds maximum integer size".to_string());
        }
        if self.exported_at > chrono::Utc::now() + chrono::Duration::days(1) {
            return Err("Backup timestamp is in the future".to_string());
        }
        for (name, he) in [
            ("key 1", &self.config.key1_he),
            ("key 2", &self.config.key2_he),
            ("key 3", &self.config.key3_he),
        ] {
            if let Some(he) = he {
                he.validate(name)?;
            }
        }
        let key1_hid_usage = char_to_hid_usage(&self.config.key1)
            .ok_or_else(|| format!("Invalid key1 mapping: {}", self.config.key1))?;
        let key2_hid_usage = char_to_hid_usage(&self.config.key2)
            .ok_or_else(|| format!("Invalid key2 mapping: {}", self.config.key2))?;
        let defaults = DeviceConfig::default();
        let key3_hid_usage = self
            .config
            .key3_hid_usage()?
            .unwrap_or(defaults.key3_hid_usage);
        // The config the import would apply must pass the same rules as any
        // other config (and the firmware's): one set of ranges, not two
        DeviceConfig {
            key1_hid_usage,
            key2_hid_usage,
            debounce_us: self.config.debounce_us,
            brightness: self.config.brightness,
            display_sleep_seconds: self.config.display_sleep_seconds,
            gameplay_display_hz: self.config.gameplay_display_hz,
            key1_gpio: self.config.key1_gpio,
            key2_gpio: self.config.key2_gpio,
            swipe_left_action: self.config.swipe_left_action,
            swipe_right_action: self.config.swipe_right_action,
            swipe_left_key: self.config.swipe_left_key,
            swipe_right_key: self.config.swipe_right_key,
            swipe_up_action: self.config.swipe_up_action,
            swipe_down_action: self.config.swipe_down_action,
            swipe_up_key: self.config.swipe_up_key,
            swipe_down_key: self.config.swipe_down_key,
            swipe_up_modifiers: self.config.swipe_up_modifiers,
            swipe_down_modifiers: self.config.swipe_down_modifiers,
            swipe_left_modifiers: self.config.swipe_left_modifiers,
            swipe_right_modifiers: self.config.swipe_right_modifiers,
            result_animations: self.config.result_animations,
            key3_hid_usage,
            game_keys: self.config.game_keys.unwrap_or(defaults.game_keys),
            ..defaults
        }
        .validate()
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn key_pins_are_offered_only_without_a_module() {
        use board_test::InputModule;
        let with = |m: InputModule| DeviceInfo {
            input_module: m,
            ..Default::default()
        };
        // Hand-wired, and firmware that does not say
        assert!(with(InputModule::None).key_pins_configurable());
        assert!(with(InputModule::Unknown).key_pins_configurable());
        for m in [
            InputModule::Prototype,
            InputModule::MxV3,
            InputModule::HallEffectV3,
        ] {
            assert!(!with(m).key_pins_configurable(), "{m:?}");
        }
        // A daemon predating the field sends none: Unknown
        let old: DeviceInfo = serde_json::from_str(
            r#"{"device_id":"x","board_profile":"b","firmware_version":"f","protocol_version":1}"#,
        )
        .unwrap();
        assert_eq!(old.input_module, InputModule::Unknown);
    }

    /// D7-I5: a module newer than this app has routed pins of its own, so
    /// hand-wired pin settings are not offered for it
    #[test]
    fn a_module_this_app_does_not_know_locks_the_key_pins() {
        let info = DeviceInfo {
            input_module: board_test::InputModule::Other(9),
            ..Default::default()
        };
        assert!(!info.key_pins_configurable());
    }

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

    /// D7-I4: a backup carries the Hall Effect settings, and one without
    /// them (older, or an MX pad) still reads
    #[test]
    fn a_backup_keeps_the_hall_effect_settings() {
        let he = HeKeyConfig {
            actuation: 420,
            ..Default::default()
        };
        let config = DeviceConfig {
            key1_he: Some(he),
            key2_he: Some(he),
            ..Default::default()
        };
        let info = DeviceInfo {
            device_id: "OPAD-HE".into(),
            board_profile: "waveshare_esp32s3_touch_lcd_2".into(),
            ..Default::default()
        };
        let backup = JsonBackup::new(&info, &CounterState::default(), &config);
        let json = serde_json::to_string(&backup).unwrap();
        let back: JsonBackup = serde_json::from_str(&json).unwrap();
        assert_eq!(back.config.key1_he, Some(he));
        assert_eq!(back.config.key3_he, None);
        assert!(!json.contains("key3_he"));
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
    }

    use super::*;

    fn valid_backup() -> JsonBackup {
        JsonBackup::new(
            &DeviceInfo {
                key_count: 2,
                input_module: Default::default(),
                device_id: "OPAD-TEST".to_string(),
                board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
                firmware_version: "1.0.0".to_string(),
                protocol_version: 1,
                running_partition: None,
                he_input: false,
                he_calibration: false,
            },
            &CounterState {
                device_id: "OPAD-TEST".to_string(),
                counter_generation: 1,
                lifetime_key1: 500,
                lifetime_key2: 600,
                map_key1: 0,
                map_key2: 0,
            },
            &DeviceConfig::default(),
        )
    }

    #[test]
    fn test_valid_backup_passes() {
        let b = valid_backup();
        assert!(b.validate().is_ok());
    }

    #[test]
    fn test_invalid_board_profile() {
        let mut b = valid_backup();
        b.device.board_profile = "custom_board".to_string();
        assert!(b.validate().is_err());
    }

    #[test]
    fn test_debounce_range_validation() {
        let mut b = valid_backup();
        b.config.debounce_us = 499;
        assert!(b.validate().is_err());

        b.config.debounce_us = 20001;
        assert!(b.validate().is_err());

        b.config.debounce_us = 1000;
        assert!(b.validate().is_ok());
    }

    #[test]
    fn test_sleep_seconds_validation() {
        let mut b = valid_backup();
        b.config.display_sleep_seconds = 5;
        assert!(b.validate().is_err());

        b.config.display_sleep_seconds = 0;
        assert!(b.validate().is_ok());

        b.config.display_sleep_seconds = 600;
        assert!(b.validate().is_ok());
    }

    #[test]
    fn test_display_hz_validation() {
        let mut b = valid_backup();
        b.config.gameplay_display_hz = 0;
        assert!(b.validate().is_err());

        b.config.gameplay_display_hz = 31;
        assert!(b.validate().is_err());

        b.config.gameplay_display_hz = 15;
        assert!(b.validate().is_ok());
    }

    #[test]
    fn test_key_gpio_validation() {
        let mut b = valid_backup();
        b.config.key1_gpio = 19; // USB D-
        assert!(b.validate().is_err());

        b.config.key1_gpio = 9; // Same pin as key 2
        assert!(b.validate().is_err());

        b.config.key1_gpio = 21;
        b.config.key2_gpio = 2;
        assert!(b.validate().is_ok());

        let mut c = DeviceConfig::default();
        assert!(c.validate().is_ok());
        for gpio in [0, 17, 20, 43, 44, 47, 48] {
            c.key2_gpio = gpio;
            assert!(c.validate().is_err(), "GPIO{} accepted", gpio);
        }
    }

    #[test]
    fn test_key_pins_match_firmware_list() {
        // The firmware's own list, so the two cannot drift apart again
        const SRC: &str = include_str!("../../../../firmware/main/config/config_validate.c");
        let start = SRC
            .find("KEY_GPIO_ALLOWED[] = {")
            .expect("config_validate.c defines KEY_GPIO_ALLOWED[]");
        let body = &SRC[start..];
        let body = &body[body.find('{').unwrap() + 1..body.find('}').unwrap()];
        let firmware: Vec<u32> = body
            .split(',')
            .map(|g| {
                g.trim()
                    .parse()
                    .expect("KEY_GPIO_ALLOWED holds plain numbers")
            })
            .collect();
        let gpios: Vec<u32> = KEY_PINS.iter().map(|p| p.gpio).collect();
        assert_eq!(gpios, firmware);
        assert!(key_pin(DEFAULT_KEY1_GPIO).is_some() && key_pin(DEFAULT_KEY2_GPIO).is_some());
    }

    #[test]
    fn a_pin_older_firmware_allowed_can_be_kept_but_not_chosen() {
        // A pad set to GPIO 8 before 26f5159
        let current = DeviceConfig {
            key1_gpio: 8,
            ..DeviceConfig::default()
        };
        assert!(key_pin(8).is_none());
        // Its other settings still change
        let brighter = DeviceConfig {
            brightness: 40,
            ..current.clone()
        };
        assert!(brighter.validate_update(&current).is_ok());
        // Moving to a listed pin works; choosing GPIO 8 anew does not
        let moved = DeviceConfig {
            key1_gpio: 2,
            ..current.clone()
        };
        assert!(moved.validate_update(&current).is_ok());
        let chosen = DeviceConfig {
            key2_gpio: 8,
            ..DeviceConfig::default()
        };
        let err = chosen
            .validate_update(&DeviceConfig::default())
            .unwrap_err();
        assert!(err.contains("GPIO8"), "{err}");
        // Nor on the other key, which never had it
        let swapped = DeviceConfig {
            key1_gpio: 2,
            key2_gpio: 8,
            ..current.clone()
        };
        assert!(swapped.validate_update(&current).is_err());
        // Without a current config (a backup), every pin must be listed
        assert!(current.validate().is_err());
    }

    #[test]
    fn test_backup_without_swipes_uses_defaults() {
        let mut json = serde_json::to_value(valid_backup()).unwrap();
        let cfg = json["config"].as_object_mut().unwrap();
        for field in [
            "swipe_left_action",
            "swipe_right_action",
            "swipe_left_key",
            "swipe_right_key",
            "swipe_up_action",
            "swipe_down_action",
            "swipe_up_key",
            "swipe_down_key",
        ] {
            assert!(cfg.remove(field).is_some(), "{field} is written");
        }
        let b: JsonBackup = serde_json::from_value(json).unwrap();
        assert_eq!(b.config.swipe_left_action, SwipeAction::PrevTrack);
        assert_eq!(b.config.swipe_right_action, SwipeAction::NextTrack);
        assert_eq!((b.config.swipe_left_key, b.config.swipe_right_key), (0, 0));
        assert_eq!(b.config.swipe_up_action, SwipeAction::VolumeUp);
        assert_eq!(b.config.swipe_down_action, SwipeAction::VolumeDown);
        assert!(b.validate().is_ok());
    }

    #[test]
    fn test_swipe_actions() {
        for action in SwipeAction::ALL {
            assert_eq!(SwipeAction::from_wire(action.to_wire()), Some(action));
        }
        // 0 is "keep current" on the wire
        assert_eq!(SwipeAction::from_wire(0), None);
        // An action from newer firmware is kept, never replaced by a default:
        // it goes back to the pad as "keep current" and to storage as itself
        let newer = SwipeAction::from_wire(9).unwrap();
        assert_eq!(newer, SwipeAction::Unknown(9));
        assert_eq!(newer.to_wire(), 0);
        assert_eq!(newer.stored(), 9);
        assert!(
            !SwipeAction::ALL.contains(&newer),
            "never offered as a choice"
        );

        let mut c = DeviceConfig {
            swipe_right_action: SwipeAction::Key,
            ..DeviceConfig::default()
        };
        assert!(c
            .validate()
            .unwrap_err()
            .contains("right swipe needs a key"));
        c.swipe_right_key = 0x3B; // F2
        assert!(c.validate().is_ok());
        c.swipe_left_key = 0x03;
        assert!(c.validate().unwrap_err().contains("left swipe key"));
        c.swipe_left_key = 0;
        c.swipe_up_action = SwipeAction::Key;
        assert!(c.validate().unwrap_err().contains("up swipe needs a key"));
    }

    fn three_key_backup() -> JsonBackup {
        let info = DeviceInfo {
            key_count: 3,
            input_module: Default::default(),
            device_id: "OPAD-TEST".to_string(),
            board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
            firmware_version: "1.0.0".to_string(),
            protocol_version: 1,
            running_partition: None,
            he_input: true,
            he_calibration: true,
        };
        let config = DeviceConfig {
            key3_hid_usage: 0x2C, // Space: not a letter, written as hex
            game_keys: 0b101,
            ..DeviceConfig::default()
        };
        let counters = CounterState {
            device_id: "OPAD-TEST".to_string(),
            counter_generation: 1,
            lifetime_key1: 500,
            lifetime_key2: 600,
            map_key1: 0,
            map_key2: 0,
        };
        JsonBackup::new(&info, &counters, &config).with_key3_lifetime(Some(70))
    }

    #[test]
    fn test_backup_carries_key3_and_game_keys_for_a_three_key_pad() {
        let b = three_key_backup();
        assert!(b.validate().is_ok());
        let read: JsonBackup = serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap();
        assert_eq!(read.stats.lifetime_key3, Some(70));
        assert_eq!(read.config.game_keys, Some(0b101));
        assert_eq!(read.config.key3_hid_usage(), Ok(Some(0x2C)));

        // A two-key pad's backup writes none of them
        let json = serde_json::to_value(valid_backup()).unwrap();
        assert!(json["stats"].get("lifetime_key3").is_none());
        assert!(json["config"].get("key3").is_none());
        assert!(json["config"].get("game_keys").is_none());
        let b: JsonBackup = serde_json::from_value(json).unwrap();
        assert_eq!(b.config.key3_hid_usage(), Ok(None));
    }

    #[test]
    fn test_backup_key3_and_game_keys_are_validated() {
        let mut b = three_key_backup();
        b.config.key3 = Some("none".to_string());
        assert_eq!(b.config.key3_hid_usage(), Ok(Some(0)));
        assert!(b.validate().is_ok());
        b.config.key3 = Some("??".to_string());
        assert!(b.validate().is_err());

        let mut b = three_key_backup();
        b.config.game_keys = Some(0b111); // osu!standard: never three
        assert!(b.validate().is_err());
        b.config.game_keys = Some(0);
        assert!(b.validate().is_err());
    }

    #[test]
    fn test_game_keys_names() {
        assert_eq!(game_keys_names(0b011), "K1 + K2");
        assert_eq!(game_keys_names(0b101), "K1 + K3");
        assert_eq!(game_keys_names(0b100), "K3");
    }

    #[test]
    fn test_backup_without_pins_uses_defaults() {
        let mut json = serde_json::to_value(valid_backup()).unwrap();
        let cfg = json["config"].as_object_mut().unwrap();
        cfg.remove("key1_gpio");
        cfg.remove("key2_gpio");
        let b: JsonBackup = serde_json::from_value(json).unwrap();
        assert_eq!((b.config.key1_gpio, b.config.key2_gpio), (14, 9));
        assert!(b.validate().is_ok());
    }

    #[test]
    fn test_backup_keys_outside_the_firmware_range_are_rejected() {
        // char_to_hid_usage parses any hex; only 0x04..=0xE7 is a usable key
        for key in ["0x00", "0x03", "0xE8", "0xFFFF"] {
            let mut b = valid_backup();
            b.config.key1 = key.to_string();
            assert!(b.validate().is_err(), "key1 {key} accepted");
            let mut b = valid_backup();
            b.config.key2 = key.to_string();
            assert!(b.validate().is_err(), "key2 {key} accepted");
        }
        let mut b = valid_backup();
        b.config.key1 = "0x04".to_string();
        b.config.key2 = "0xE7".to_string();
        assert!(b.validate().is_ok());

        let mut b = valid_backup();
        b.config.brightness = 101;
        assert!(b.validate().is_err());
    }

    #[test]
    fn test_future_timestamp_rejected() {
        let mut b = valid_backup();
        b.exported_at = chrono::Utc::now() + chrono::Duration::days(2);
        assert!(b.validate().is_err());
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

#[cfg(test)]
mod game_key_tests {
    use super::*;

    fn with(game_keys: u32) -> DeviceConfig {
        DeviceConfig {
            game_keys,
            ..DeviceConfig::default()
        }
    }

    #[test]
    fn default_plays_keys_1_and_2() {
        let c = DeviceConfig::default();
        assert_eq!(c.game_key_slot(1), Some(0));
        assert_eq!(c.game_key_slot(2), Some(1));
        assert_eq!(c.game_key_slot(3), None);
        assert_eq!(c.key3_char(), "C");
    }

    #[test]
    fn z_c_and_x_c_put_key_3_second() {
        let zc = with(0b101);
        assert_eq!(zc.game_key_slot(1), Some(0));
        assert_eq!(zc.game_key_slot(3), Some(1));
        assert_eq!(zc.game_key_slot(2), None);
        let xc = with(0b110);
        assert_eq!(xc.game_key_slot(2), Some(0));
        assert_eq!(xc.game_key_slot(3), Some(1));
    }

    #[test]
    fn game_keys_and_key3_are_validated() {
        assert!(with(0).validate().is_err());
        assert!(with(0b1000).validate().is_err());
        assert!(with(0b111).validate().is_err());
        for two in [0b011, 0b101, 0b110] {
            assert!(with(two).validate().is_ok());
        }
        let none = DeviceConfig {
            key3_hid_usage: 0,
            ..DeviceConfig::default()
        };
        assert!(none.validate().is_ok());
        assert_eq!(none.key3_char(), "none");
        let bad = DeviceConfig {
            key3_hid_usage: 0x02,
            ..DeviceConfig::default()
        };
        assert!(bad.validate().is_err());
    }

    #[test]
    fn config_from_an_older_app_gets_the_defaults() {
        let mut v = serde_json::to_value(DeviceConfig::default()).unwrap();
        let o = v.as_object_mut().unwrap();
        o.remove("key3_hid_usage");
        o.remove("game_keys");
        o.remove("key3_he");
        let c: DeviceConfig = serde_json::from_value(v).unwrap();
        assert_eq!(c.key3_hid_usage, DEFAULT_KEY3_HID_USAGE);
        assert_eq!(c.game_keys, DEFAULT_GAME_KEYS);
    }

    #[test]
    fn a_backup_from_older_firmware_names_the_pad_as_opad() {
        let json = r#"{"device_id":"OSUPAD-3CDC75701678","board_profile":"waveshare","counter_generation":3}"#;
        let d: JsonBackupDevice = serde_json::from_str(json).unwrap();
        assert_eq!(d.device_id, "OPAD-3CDC75701678");
    }
}
