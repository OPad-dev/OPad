//! What the pad measures on the carrier and module PCBs, as the wire
//! carries it (`BoardTestResult` in `protocol/opad.proto`). Shared by the
//! daemon, the IPC and the apps; the checks read it.

use serde::{Deserialize, Serialize};

/// Where the carrier routes an MX module's keys (connector pins 3 and 4)
pub const CARRIER_KEY1_GPIO: u32 = 10;
pub const CARRIER_KEY2_GPIO: u32 = 7;
/// Where the V3 carrier routes an MX V3 module's key 3 on a straight cable
pub const CARRIER_KEY3_GPIO: u32 = 6;

/// Input module on the carrier's connector, from its ID voltage
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputModule {
    #[default]
    Unknown,
    None,
    /// A module made before V3 (ID below 1.35 V). Never sold; the pad reads
    /// no keys from it
    #[serde(alias = "mx", alias = "hall_effect")]
    Prototype,
    /// Three Hall Effect keys read by an ADS7028 on the module, over SPI
    HallEffectV3,
    /// Three MX keys on the V3 FFC
    MxV3,
    /// A module from firmware newer than this app, by its wire value
    Other(u32),
}

impl InputModule {
    pub fn label(self) -> &'static str {
        match self {
            InputModule::Unknown => "unknown",
            InputModule::None => "no module",
            InputModule::Prototype => "prototype module",
            InputModule::HallEffectV3 => "Hall Effect V3 module",
            InputModule::MxV3 => "MX V3 module",
            InputModule::Other(_) => "module this app does not know",
        }
    }

    /// On the V3 carrier's 14-way FFC
    pub fn is_v3(self) -> bool {
        matches!(self, InputModule::HallEffectV3 | InputModule::MxV3)
    }
}

/// One SCLK step of the ADC's fixed-pattern test
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeAdcSpeed {
    pub sclk_hz: u32,
    /// 0: the pad's pins cannot run this fast, so it was not tried
    pub frames: u32,
    /// Frames that did not read the pattern
    pub errors: u32,
}

/// One sensor, a burst of 12-bit conversions (AVDD full scale)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeAdcChannel {
    pub ain: u32,
    pub samples: u32,
    pub min: u32,
    pub max: u32,
    pub mean_x16: u32,
    pub noise_x100: u32,
}

/// The ADC's reference: AVDD, the module's 3.3 V LDO (U5)
pub const HE_V3_AVDD_V: f64 = 3.3;
pub const HE_V3_FULL_SCALE: f64 = 4096.0;

impl HeAdcChannel {
    pub fn mean(&self) -> f64 {
        self.mean_x16 as f64 / 16.0
    }
    /// Standard deviation, in codes
    pub fn noise(&self) -> f64 {
        self.noise_x100 as f64 / 100.0
    }
    pub fn volts(&self) -> f64 {
        self.mean() * HE_V3_AVDD_V / HE_V3_FULL_SCALE
    }
}

/// What the pad measured on a Hall Effect V3 module's ADC (`HeAdcTest` on the
/// wire, `firmware/main/diag/he_adc_test.h`)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeAdcReport {
    pub ran: bool,
    pub message: String,
    pub sclk_hz: u32,
    /// SYSTEM_STATUS after a software reset: 0x81. `None` = not read
    pub status_after_reset: Option<u8>,
    /// After clearing BOR: 0x80
    pub status_after_clear: Option<u8>,
    pub walk_writes: u32,
    pub walk_mismatches: u32,
    pub walk_wrong_bits: u8,
    pub cal_done: bool,
    /// When done: BOR set again means AVDD dipped during the test
    pub status_end: Option<u8>,
    pub speeds: Vec<HeAdcSpeed>,
    /// Key 1, 2, 3
    pub channels: Vec<HeAdcChannel>,
}

/// The pad's measurements. GPIO masks have bit n for GPIOn.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardTestReport {
    /// False when the pad refused (a map is being played); see `message`
    pub ran: bool,
    pub message: String,
    pub boot_module: InputModule,
    pub module: InputModule,
    /// ID voltage with the pad's pull-down off; `None` = not measured
    pub id_mv: Option<u32>,
    /// ID voltage with the ~45k internal pull-down on
    pub id_loaded_mv: Option<u32>,
    pub key1_gpio: u32,
    pub key2_gpio: u32,
    /// False while the keypad reads no key lines (Hall Effect, or a module
    /// the pad reads no keys from)
    pub keys_enabled: bool,
    pub tested_gpios: u64,
    pub high_with_pullup: u64,
    pub high_with_pulldown: u64,
    /// A V3 module's ID came on GPIO7: its FFC is turned over
    #[serde(default)]
    pub cable_reversed: bool,
    /// The ADC test of a Hall Effect V3 module; `None` with other modules and
    /// from firmware predating it
    #[serde(default)]
    pub he_adc: Option<HeAdcReport>,
}
