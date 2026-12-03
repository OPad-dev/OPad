//! The pad as the app knows it: its identity, what it reports about itself,
//! and its counters

use serde::{Deserialize, Serialize};

use crate::board_test;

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

/// Every pad's USB serial number and HelloAck device_id start with this
pub const DEVICE_ID_PREFIX: &str = "OPAD-";
/// What firmware up to 1.0.0-rc put before the MAC. The same pad: kept only so
/// an older pad, its stored row and its backups still map to `OPAD-<MAC>`.
pub(crate) const LEGACY_DEVICE_ID_PREFIX: &str = "OSUPAD-";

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

pub(crate) fn de_canonical_device_id<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<String, D::Error> {
    String::deserialize(d).map(|id| canonical_device_id(&id))
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
