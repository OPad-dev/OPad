//! Every value the pad also defines, and how the model's types go to and
//! from the wire.
//!
//! The firmware is the authority for what the pad accepts; a value here is a
//! copy of it, pinned against the firmware sources at the same commit by
//! `tests/firmware_contract.rs` (and the proto enums by opad-device's tests),
//! so a firmware change that moves one fails `cargo test`. The app may be
//! stricter than the pad for its own UI, and then says so next to the value.
//!
//! The pad and the app update independently (AGENTS.md §1.3): pinning only
//! proves agreement at one commit. Every `from_wire` here therefore keeps a
//! value it does not know (`Unknown(_)`), and every "0 from older firmware"
//! default is named here, so a reader of the model sees what a read then
//! write puts back.
//!
//! The functions take plain integers, so the model stays free of prost.

use crate::{HeCalError, HeCalStage, HeKeyConfig, HeRtMode, SwipeAction};
use std::ops::RangeInclusive;

// --- Keys (firmware/main/config/device_config.h, config_validate.c) --------

/// Key 1's default: 'Z'
pub const DEFAULT_KEY1_HID_USAGE: u32 = 0x1D;
/// Key 2's default: 'X'
pub const DEFAULT_KEY2_HID_USAGE: u32 = 0x1B;
/// Key 3's default: 'C', after Z and X
pub const DEFAULT_KEY3_HID_USAGE: u32 = 0x06;
/// Keys 1 and 2 count toward totals and the tap rate
pub const DEFAULT_GAME_KEYS: u32 = 0b011;
/// Header P2, pin 11
pub const DEFAULT_KEY1_GPIO: u32 = 14;
/// Header P2, pin 12
pub const DEFAULT_KEY2_GPIO: u32 = 9;

/// The HID keyboard usages a key can send (`usage_valid`)
pub const HID_USAGE_RANGE: RangeInclusive<u32> = 0x04..=0xE7;

/// Whether a key can send `usage`
pub fn valid_hid_usage(usage: u32) -> bool {
    HID_USAGE_RANGE.contains(&usage)
}

/// Whether `game_keys` names one or two of keys 1-3: osu!standard plays with
/// two keys, never three. The pad rejects 0 and anything from 0x07 up.
pub fn valid_game_keys(game_keys: u32) -> bool {
    game_keys != 0 && game_keys <= 0b111 && game_keys.count_ones() <= 2
}

// --- Timing and screen ------------------------------------------------------

/// Debounce lockout the pad accepts (firmware/main/input/debounce.h)
pub const DEBOUNCE_US_RANGE: RangeInclusive<u32> = 500..=20_000;
pub const DEFAULT_DEBOUNCE_US: u32 = 5_000;
/// Screen brightness the pad accepts, in percent
pub const BRIGHTNESS_RANGE: RangeInclusive<u32> = 0..=100;
pub const DEFAULT_BRIGHTNESS: u32 = 100;
/// `display_sleep_seconds` for a screen that never turns off
pub const DISPLAY_SLEEP_NEVER: u32 = 0;
/// Screen sleep times the pad accepts besides `DISPLAY_SLEEP_NEVER`, in
/// seconds (firmware/main/config/config_validate.c)
pub const DISPLAY_SLEEP_RANGE: RangeInclusive<u32> = 10..=86400;
pub const DEFAULT_DISPLAY_SLEEP_SECONDS: u32 = 600;
/// Screen updates per second during a map. Stricter than the pad, which
/// takes 0 or 1..=60 (and ignores the value today): the app offers only
/// rates it has been tried at.
pub const GAMEPLAY_HZ_RANGE: RangeInclusive<u32> = 1..=30;
pub const DEFAULT_GAMEPLAY_DISPLAY_HZ: u32 = 10;

// --- Swipes -----------------------------------------------------------------

pub const DEFAULT_SWIPE_LEFT: SwipeAction = SwipeAction::PrevTrack;
pub const DEFAULT_SWIPE_RIGHT: SwipeAction = SwipeAction::NextTrack;
pub const DEFAULT_SWIPE_UP: SwipeAction = SwipeAction::VolumeUp;
pub const DEFAULT_SWIPE_DOWN: SwipeAction = SwipeAction::VolumeDown;

// --- Hall Effect (firmware/main/input/he_params.h, config/he_config_record.h)

/// A Hall Effect setting's full scale: settings are in 0.1 % of the travel
pub const HE_PCT_FULL: u32 = 1000;

/// The pad's factory settings for a Hall Effect key
pub const HE_DEFAULTS: HeKeyConfig = HeKeyConfig {
    actuation: 500,
    release_hyst: 250,
    top_reset: 250,
    rt_press: 250,
    rt_release: 250,
    bottom_dead_zone: 150,
    rt_mode: HeRtMode::Off,
    allow_below_noise_floor: false,
};

/// The noise floors, in raw counts (rest, movement), of firmware that
/// predates reporting them (its `HE_NOISE_LIMITS` in he_backend.c; firmware
/// since reports its own, which differ)
pub const HE_LEGACY_NOISE_FLOOR: u32 = 32;

// --- Touch -----------------------------------------------------------------

/// F24, which the pad taps with Alt after an Alt+wheel swipe so Windows does
/// not open the window menu (touch_retry.c): no swipe may send it
pub const ALT_MASK_KEY: u32 = 0x73;
/// Left Alt, the modifier held with [`ALT_MASK_KEY`]
pub const ALT_MASK_MODIFIER: u32 = 0x04;

// --- Board and USB ----------------------------------------------------------

/// What every pad's HelloAck names as its board (protocol.c)
pub const BOARD_PROFILE: &str = "waveshare_esp32s3_touch_lcd_2";

/// USB IDs (firmware/main/usb/usb_descriptors.c)
pub mod usb {
    /// The only VID OPad firmware has used
    pub const VID: u16 = 0x303A;
    /// OPad's own PID, granted by Espressif
    pub const PID: u16 = 0x8415;
    /// What the release-candidate firmware used
    pub const RC_PID: u16 = 0x4001;
    /// The ESP32-S3 ROM download bootloader (USB-Serial-JTAG)
    pub const ROM_BOOTLOADER_PID: u16 = 0x1001;
}

/// Flash layout (firmware/partitions.csv)
pub mod partitions {
    /// `ota_0`. It was `0x10000` under the old single-app table, and a pad
    /// flashed at the old offset with the new table does not boot.
    pub const OTA_0: u32 = 0x20000;
    /// `ota_1`, the second slot
    pub const OTA_1: u32 = 0x220000;
    /// `otadata`: two 4 KB sectors, one boot-selection entry each
    pub const OTADATA: u32 = 0xf000;
    pub const OTADATA_SIZE: u32 = 0x2000;
    /// OPad's asset pack: (offset, size)
    pub const ASSETS: (u32, u32) = (0x430000, 0x500000);
    /// The owner's asset pack: (offset, size)
    pub const USER: (u32, u32) = (0x930000, 0x6D0000);
}

// --- Wire mappings ----------------------------------------------------------

impl SwipeAction {
    /// What a SetConfig carries: 0, "keep current", for an action this app
    /// does not know
    pub fn to_wire(self) -> u32 {
        match self {
            SwipeAction::Unknown(_) => 0,
            known => known.stored(),
        }
    }

    /// The pad's own value (opad.proto `SwipeAction`), as the PC keeps it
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

    /// A reported swipe action: 0, from firmware without swipes, reads as
    /// `default`, which is what the app sends it anyway (and it ignores)
    pub fn from_wire_or(value: u32, default: SwipeAction) -> SwipeAction {
        SwipeAction::from_wire(value).unwrap_or(default)
    }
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

/// One Hall Effect key's settings as opad.proto's `HeKeySettings` carries
/// them, in plain integers. The two `Option`s are absent from firmware that
/// predates them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HeWireFields {
    pub actuation: u32,
    pub release_hyst: u32,
    pub top_reset: u32,
    pub rt_press: u32,
    pub rt_release: u32,
    pub bottom_dead_zone: Option<u32>,
    pub rt_mode: u32,
    pub allow_below_noise_floor: Option<bool>,
}

impl HeKeyConfig {
    /// A key's settings as the pad reports them. Fields older firmware
    /// leaves out read as off; a rapid trigger mode of 0 reads as off, and
    /// one newer than this app is kept as [`HeRtMode::Unknown`].
    pub fn from_wire(f: HeWireFields) -> Self {
        Self {
            actuation: f.actuation,
            release_hyst: f.release_hyst,
            top_reset: f.top_reset,
            rt_press: f.rt_press,
            rt_release: f.rt_release,
            bottom_dead_zone: f.bottom_dead_zone.unwrap_or(0),
            rt_mode: HeRtMode::from_wire(f.rt_mode).unwrap_or_default(),
            allow_below_noise_floor: f.allow_below_noise_floor.unwrap_or(false),
        }
    }

    /// What a SetConfig carries for this key. Every field is sent, so a
    /// bottom dead zone of 0 is set, not "kept".
    pub fn to_wire(&self) -> HeWireFields {
        HeWireFields {
            actuation: self.actuation,
            release_hyst: self.release_hyst,
            top_reset: self.top_reset,
            rt_press: self.rt_press,
            rt_release: self.rt_release,
            bottom_dead_zone: Some(self.bottom_dead_zone),
            rt_mode: self.rt_mode.to_wire(),
            allow_below_noise_floor: Some(self.allow_below_noise_floor),
        }
    }
}

/// A reported key pin: 0 from firmware without configurable pins, which
/// uses the default pin
pub fn key_gpio_from_wire(gpio: u32, default: u32) -> u32 {
    if gpio == 0 {
        default
    } else {
        gpio
    }
}

/// Reported game keys: absent or 0 from firmware predating key 3, which
/// counts keys 1 and 2
pub fn game_keys_from_wire(game_keys: Option<u32>) -> u32 {
    game_keys.filter(|&g| g != 0).unwrap_or(DEFAULT_GAME_KEYS)
}

/// Key 3's reported usage: absent from firmware predating key 3
pub fn key3_hid_usage_from_wire(usage: Option<u32>) -> u32 {
    usage.unwrap_or(DEFAULT_KEY3_HID_USAGE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn he_settings_survive_the_wire_and_back() {
        let k = HeKeyConfig {
            actuation: 1,
            release_hyst: 2,
            top_reset: 3,
            rt_press: 4,
            rt_release: 5,
            bottom_dead_zone: 6,
            rt_mode: HeRtMode::Continuous,
            allow_below_noise_floor: true,
        };
        assert_eq!(HeKeyConfig::from_wire(k.to_wire()), k);
        // Fields firmware predating them leaves out read as off
        let old = HeWireFields {
            bottom_dead_zone: None,
            allow_below_noise_floor: None,
            rt_mode: 0,
            ..k.to_wire()
        };
        let read = HeKeyConfig::from_wire(old);
        assert_eq!(read.bottom_dead_zone, 0);
        assert!(!read.allow_below_noise_floor);
        assert_eq!(read.rt_mode, HeRtMode::Off);
    }

    #[test]
    fn an_unknown_rt_mode_is_kept_and_sent_as_keep_current() {
        let read = HeKeyConfig::from_wire(HeWireFields {
            rt_mode: 9,
            ..HE_DEFAULTS.to_wire()
        });
        assert_eq!(read.rt_mode, HeRtMode::Unknown(9));
        assert_eq!(read.to_wire().rt_mode, 0);
    }

    #[test]
    fn game_keys_are_one_or_two_of_three() {
        for g in 0..=255u32 {
            // The pad's own rule: reject 0 and anything from 0x07 up
            assert_eq!(valid_game_keys(g), !(g == 0 || g >= 0x07), "{g:#b}");
        }
    }

    #[test]
    fn older_firmwares_zeros_read_as_defaults() {
        assert_eq!(key_gpio_from_wire(0, DEFAULT_KEY1_GPIO), DEFAULT_KEY1_GPIO);
        assert_eq!(key_gpio_from_wire(12, DEFAULT_KEY1_GPIO), 12);
        assert_eq!(game_keys_from_wire(None), DEFAULT_GAME_KEYS);
        assert_eq!(game_keys_from_wire(Some(0)), DEFAULT_GAME_KEYS);
        assert_eq!(game_keys_from_wire(Some(0b101)), 0b101);
        assert_eq!(key3_hid_usage_from_wire(None), DEFAULT_KEY3_HID_USAGE);
        assert_eq!(key3_hid_usage_from_wire(Some(0)), 0);
        assert_eq!(
            SwipeAction::from_wire_or(0, DEFAULT_SWIPE_UP),
            DEFAULT_SWIPE_UP
        );
    }
}
