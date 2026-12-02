//! The pad's settings (`DeviceConfig`), their rules, the key pins and the
//! swipe actions

use serde::{Deserialize, Serialize};

use crate::pad_contract::{
    valid_game_keys, valid_hid_usage, BRIGHTNESS_RANGE, DEBOUNCE_US_RANGE, DEFAULT_GAME_KEYS,
    DEFAULT_KEY1_GPIO, DEFAULT_KEY2_GPIO, DEFAULT_KEY3_HID_USAGE, DEFAULT_SWIPE_DOWN,
    DEFAULT_SWIPE_LEFT, DEFAULT_SWIPE_RIGHT, DEFAULT_SWIPE_UP, DISPLAY_SLEEP_NEVER,
    DISPLAY_SLEEP_RANGE, GAMEPLAY_HZ_RANGE,
};
use crate::{hid_usage_to_char, pad_contract, result_anim, HeKeyConfig};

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

pub fn key_pin(gpio: u32) -> Option<KeyPin> {
    KEY_PINS.iter().copied().find(|p| p.gpio == gpio)
}

fn default_key3_usage() -> u32 {
    DEFAULT_KEY3_HID_USAGE
}

fn default_game_keys() -> u32 {
    DEFAULT_GAME_KEYS
}

pub(crate) fn default_key1_gpio() -> u32 {
    DEFAULT_KEY1_GPIO
}

pub(crate) fn default_key2_gpio() -> u32 {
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

pub(crate) fn default_swipe_left() -> SwipeAction {
    DEFAULT_SWIPE_LEFT
}

pub(crate) fn default_swipe_right() -> SwipeAction {
    DEFAULT_SWIPE_RIGHT
}

pub(crate) fn default_swipe_up() -> SwipeAction {
    DEFAULT_SWIPE_UP
}

pub(crate) fn default_swipe_down() -> SwipeAction {
    DEFAULT_SWIPE_DOWN
}

fn validate_swipe(side: &str, action: SwipeAction, key: u32) -> Result<(), String> {
    if key != 0 && !valid_hid_usage(key) {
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

impl Default for DeviceConfig {
    fn default() -> Self {
        Self {
            key1_hid_usage: pad_contract::DEFAULT_KEY1_HID_USAGE,
            key2_hid_usage: pad_contract::DEFAULT_KEY2_HID_USAGE,
            debounce_us: pad_contract::DEFAULT_DEBOUNCE_US,
            brightness: pad_contract::DEFAULT_BRIGHTNESS,
            display_sleep_seconds: pad_contract::DEFAULT_DISPLAY_SLEEP_SECONDS,
            gameplay_display_hz: pad_contract::DEFAULT_GAMEPLAY_DISPLAY_HZ,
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
        if !valid_hid_usage(self.key1_hid_usage) {
            return Err(format!(
                "Invalid key1 HID usage: 0x{:02X}",
                self.key1_hid_usage
            ));
        }
        if !valid_hid_usage(self.key2_hid_usage) {
            return Err(format!(
                "Invalid key2 HID usage: 0x{:02X}",
                self.key2_hid_usage
            ));
        }
        if !DEBOUNCE_US_RANGE.contains(&self.debounce_us) {
            return Err(format!(
                "Debounce lockout must be between {} and {} µs (got {})",
                DEBOUNCE_US_RANGE.start(),
                DEBOUNCE_US_RANGE.end(),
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
        if self.key3_hid_usage != 0 && !valid_hid_usage(self.key3_hid_usage) {
            return Err(format!(
                "Invalid key3 HID usage: 0x{:02X}",
                self.key3_hid_usage
            ));
        }
        if let Some(he) = &self.key3_he {
            he.validate("key 3")?;
        }
        // osu!standard plays with two keys, never three
        if !valid_game_keys(self.game_keys) {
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

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn test_game_keys_names() {
        assert_eq!(game_keys_names(0b011), "K1 + K2");
        assert_eq!(game_keys_names(0b101), "K1 + K3");
        assert_eq!(game_keys_names(0b100), "K3");
    }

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
}
