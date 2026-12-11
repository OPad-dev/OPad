//! The portable JSON backup of a pad's settings and counters

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::config::{
    default_key1_gpio, default_key2_gpio, default_swipe_down, default_swipe_left,
    default_swipe_right, default_swipe_up,
};
use crate::device::de_canonical_device_id;
use crate::{
    char_to_hid_usage, pad_contract, result_anim, CounterState, DeviceConfig, DeviceInfo,
    HeKeyConfig, SwipeAction,
};

/// Portable JSON Backup Format (§21)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonBackup {
    pub format_version: u32,
    pub exported_at: Timestamp,
    pub device: JsonBackupDevice,
    pub stats: JsonBackupStats,
    pub config: JsonBackupConfig,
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
            exported_at: Timestamp::now(),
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
        if self.device.board_profile != pad_contract::BOARD_PROFILE {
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
        if self.exported_at > jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24) {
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
    use super::*;
    use crate::*;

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
        b.exported_at = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(2 * 24);
        assert!(b.validate().is_err());
    }

    #[test]
    fn a_backup_from_older_firmware_names_the_pad_as_opad() {
        let json = r#"{"device_id":"OSUPAD-3CDC75701678","board_profile":"waveshare","counter_generation":3}"#;
        let d: JsonBackupDevice = serde_json::from_str(json).unwrap();
        assert_eq!(d.device_id, "OPAD-3CDC75701678");
    }
}
