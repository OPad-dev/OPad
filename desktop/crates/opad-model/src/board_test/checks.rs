//! The pass/fail checks for a board test report, in the order to show
//! them. Board-revision knowledge: part names, ID bands and the ADS7028's
//! status bits.

use serde::{Deserialize, Serialize};

use super::report::*;

/// What the firmware calls "something is on ID" (board_module_from_id)
pub(super) const ID_PRESENT_MIN_MV: u32 = 60;
/// Above the highest module class (MX V3, 2.24 V): ID is shorted to 3V3
pub(super) const ID_TOO_HIGH_MV: u32 = 2600;
/// HE V3 divider: 3.3 V × 100k / 200k = 1.65 V
pub(super) const HE_V3_ID_RANGE_MV: (u32, u32) = (1500, 1800);
/// MX V3 divider: 3.3 V × 100k / 147k = 2.24 V
pub(super) const MX_V3_ID_RANGE_MV: (u32, u32) = (2050, 2450);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Skip,
    Pass,
    Warn,
    Fail,
}

impl CheckStatus {
    pub fn label(self) -> &'static str {
        match self {
            CheckStatus::Skip => "skip",
            CheckStatus::Pass => "pass",
            CheckStatus::Warn => "warn",
            CheckStatus::Fail => "FAIL",
        }
    }
}

/// Something the app can fix itself
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoardFix {
    /// Set Key 1 = GPIO10 and Key 2 = GPIO7
    UseCarrierKeyPins,
}

/// The part of the board a check is about, in the order the app shows them
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckGroup {
    /// Which module, and the cable to it
    Module,
    /// Switch key lines
    Keys,
    /// A Hall Effect V3 module's ADC and its SPI link
    Adc,
    /// A Hall Effect V3 module's sensors
    Sensors,
}

impl CheckGroup {
    pub fn label(self) -> &'static str {
        match self {
            CheckGroup::Module => "Module & cable",
            CheckGroup::Keys => "Key lines",
            CheckGroup::Adc => "ADC & SPI link",
            CheckGroup::Sensors => "Hall sensors",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BoardCheck {
    pub name: &'static str,
    pub group: CheckGroup,
    pub status: CheckStatus,
    pub detail: String,
    pub fix: Option<BoardFix>,
}

impl BoardCheck {
    fn new(name: &'static str, status: CheckStatus, detail: impl Into<String>) -> Self {
        BoardCheck {
            name,
            group: CheckGroup::Module,
            status,
            detail: detail.into(),
            fix: None,
        }
    }

    fn in_group(mut self, group: CheckGroup) -> Self {
        self.group = group;
        self
    }
}

/// The worst status among the checks (Skip when there are none)
pub fn overall(checks: &[BoardCheck]) -> CheckStatus {
    checks
        .iter()
        .map(|c| c.status)
        .max()
        .unwrap_or(CheckStatus::Skip)
}

fn volts(mv: u32) -> String {
    format!("{:.2} V", mv as f64 / 1000.0)
}

fn bit(gpio: u32) -> u64 {
    1u64.checked_shl(gpio).unwrap_or(0)
}

impl BoardTestReport {
    fn tested(&self, gpio: u32) -> bool {
        self.tested_gpios & bit(gpio) != 0
    }
    fn up(&self, gpio: u32) -> bool {
        self.high_with_pullup & bit(gpio) != 0
    }
    fn down(&self, gpio: u32) -> bool {
        self.high_with_pulldown & bit(gpio) != 0
    }
    fn on_carrier_pins(&self) -> bool {
        self.key1_gpio == CARRIER_KEY1_GPIO && self.key2_gpio == CARRIER_KEY2_GPIO
    }
}

/// Turn the pad's measurements into checks, in the order to show them
pub fn evaluate(r: &BoardTestReport) -> Vec<BoardCheck> {
    if !r.ran {
        let why = if r.message.is_empty() {
            "the pad did not run the test".to_string()
        } else {
            format!("The pad did not run the test: {}.", r.message)
        };
        return vec![BoardCheck::new("Board test", CheckStatus::Skip, why)];
    }

    let mut checks = vec![module_check(r)];

    if r.boot_module != r.module
        && r.boot_module != InputModule::Unknown
        && r.module != InputModule::Unknown
    {
        checks.push(BoardCheck::new(
            "Since boot",
            CheckStatus::Warn,
            format!(
                "The pad started with {} and now sees {}. Key pins and the Hall Effect \
                 lockout are chosen at boot, so unplug the pad and plug it back in. \
                 Don't swap the module cable while the pad is powered.",
                r.boot_module.label(),
                r.module.label()
            ),
        ));
    }

    if r.module.is_v3() {
        checks.push(v3_cable_check(r));
    }

    // The MX module's keys are read on a straight cable only
    let is_mx = |m: InputModule| m == InputModule::MxV3 && !r.cable_reversed;
    let mx = is_mx(r.module) || is_mx(r.boot_module);
    if mx {
        checks.push(key_pins_check(r).in_group(CheckGroup::Keys));
    }

    if !r.keys_enabled {
        let why = match r.module {
            InputModule::HallEffectV3 => {
                "Not tested: the module's lines are its ADC's SPI bus, tested below."
            }
            InputModule::MxV3 => {
                "Not tested: this firmware reads no keys from an MX V3 module on a turned-over \
                 cable."
            }
            InputModule::Prototype => "Not tested: the pad reads no keys from a prototype module.",
            _ => "Not tested: key input is off.",
        };
        checks
            .push(BoardCheck::new("Key lines", CheckStatus::Skip, why).in_group(CheckGroup::Keys));
    } else {
        checks.push(key_line_check(r, 1, r.key1_gpio, mx).in_group(CheckGroup::Keys));
        checks.push(key_line_check(r, 2, r.key2_gpio, mx).in_group(CheckGroup::Keys));
        if r.module == InputModule::MxV3 && !r.cable_reversed {
            let check = if r.tested(CARRIER_KEY3_GPIO) {
                key_line_check(r, 3, CARRIER_KEY3_GPIO, true)
            } else {
                // Firmware from before MX V3's key 3 was read
                BoardCheck::new(
                    "Key 3 line",
                    CheckStatus::Skip,
                    "Not tested: this firmware does not read the MX V3 module's key 3. Update \
                     the pad's firmware.",
                )
            };
            checks.push(check.in_group(CheckGroup::Keys));
        }
    }

    if let Some(adc) = &r.he_adc {
        checks.extend(he_adc_checks(adc));
    }
    checks
}

fn v3_cable_check(r: &BoardTestReport) -> BoardCheck {
    if r.cable_reversed {
        BoardCheck::new(
            "Cable",
            CheckStatus::Pass,
            "The module's FFC is turned over (contact 1 meets contact 14): its ID came on \
             GPIO7. That is wired to work: the pad uses the swapped pins.",
        )
    } else {
        BoardCheck::new(
            "Cable",
            CheckStatus::Pass,
            "The module's ID came on GPIO8: the FFC runs contact 1 to contact 1.",
        )
    }
}

fn module_check(r: &BoardTestReport) -> BoardCheck {
    let (Some(id), Some(loaded)) = (r.id_mv, r.id_loaded_mv) else {
        return BoardCheck::new(
            "Input module",
            CheckStatus::Fail,
            "The pad could not read the ID voltage (ADC error). Restart the pad and run \
             the test again.",
        );
    };
    match r.module {
        InputModule::HallEffectV3 | InputModule::MxV3 => v3_module_check(r.module, id),
        InputModule::Prototype => BoardCheck::new(
            "Input module",
            CheckStatus::Fail,
            format!(
                "ID reads {}, below every module the pad reads (Hall Effect 1.65 V, MX \
                 2.24 V), so the keys are off. On a current module the ID line is wrong: \
                 check its ID divider and FFC contact 4 for a solder bridge. The \
                 prototype modules read this low and are not supported.",
                volts(id)
            ),
        ),
        InputModule::Other(_) => BoardCheck::new(
            "Input module",
            CheckStatus::Skip,
            format!(
                "The pad found a module this app does not know (ID {}): its firmware is \
                 newer than the app. Update OPad to test it.",
                volts(id)
            ),
        ),
        InputModule::None | InputModule::Unknown => {
            if let Some(v3) = v3_class_from_id(id).filter(|_| loaded >= ID_PRESENT_MIN_MV) {
                BoardCheck::new(
                    "Input module",
                    CheckStatus::Warn,
                    format!(
                        "ID reads {}: that is the {}, which the pad's firmware predates. \
                         Update the firmware to use and test it.",
                        volts(id),
                        v3.label()
                    ),
                )
            } else if loaded >= ID_PRESENT_MIN_MV && id >= ID_TOO_HIGH_MV {
                BoardCheck::new(
                    "Input module",
                    CheckStatus::Fail,
                    format!(
                        "ID reads {}, higher than any module. Connector pin 5 (ID) is \
                         probably shorted to 3V3 (pin 1) or to a key line (pin 4).",
                        volts(id)
                    ),
                )
            } else {
                // Keys already on the carrier's pins: someone means to use the carrier
                let status = if r.on_carrier_pins() {
                    CheckStatus::Fail
                } else {
                    CheckStatus::Skip
                };
                BoardCheck::new(
                    "Input module",
                    status,
                    format!(
                        "No input module answers (ID {}). That's normal for a hand-wired \
                         pad. With the carrier: check the cable is seated at both ends, \
                         and that the carrier sockets P2-1 (3V3), P2-2 (GND) and P1-8 \
                         (ID) are soldered.",
                        volts(id)
                    ),
                )
            }
        }
    }
}

/// A V3 module named by its ID voltage alone (firmware that predates V3 sees none)
fn v3_class_from_id(id: u32) -> Option<InputModule> {
    if (HE_V3_ID_RANGE_MV.0..=HE_V3_ID_RANGE_MV.1).contains(&id) {
        Some(InputModule::HallEffectV3)
    } else if (MX_V3_ID_RANGE_MV.0..=MX_V3_ID_RANGE_MV.1).contains(&id) {
        Some(InputModule::MxV3)
    } else {
        None
    }
}

fn v3_module_check(module: InputModule, id: u32) -> BoardCheck {
    let (range, nominal, parts) = if module == InputModule::HallEffectV3 {
        (HE_V3_ID_RANGE_MV, "1.65 V", "R1 and R2 (100 kΩ each)")
    } else {
        (
            MX_V3_ID_RANGE_MV,
            "2.24 V",
            "the ID divider (47 kΩ / 100 kΩ)",
        )
    };
    if (range.0..=range.1).contains(&id) {
        BoardCheck::new(
            "Input module",
            CheckStatus::Pass,
            format!(
                "{} found: ID reads {} (expected {nominal}).",
                capitalise(module.label()),
                volts(id)
            ),
        )
    } else {
        BoardCheck::new(
            "Input module",
            CheckStatus::Warn,
            format!(
                "Read as the {}, but ID is {} instead of {nominal}. Check {parts} on the \
                 module and FFC contact 4 for a solder bridge.",
                module.label(),
                volts(id)
            ),
        )
    }
}

/// SYSTEM_STATUS bits (ADS7028 datasheet SBAS978A 8.5.1)
const STATUS_RSVD: u8 = 0x80;
const STATUS_CRC_ERR_FUSE: u8 = 0x04;
const STATUS_CRC_ERR_IN: u8 = 0x02;
const STATUS_BOR: u8 = 0x01;

/// What each key's sensor path is made of on the HE V3 module (he_v3.toml)
const HE_V3_KEY_PARTS: [(&str, &str, &str); 3] =
    [("U1", "R5", "C9"), ("U2", "R6", "C10"), ("U3", "R7", "C11")];

/// The SPI lines on the module's FFC contacts
const SPI_LINES: &str = "CS (contact 10), SCLK (7), MOSI (8) and MISO (5, through R3)";

/// A Hall Effect V3 module's ADC and its SPI link, one check per step, then
/// its sensors. A step that fails in a way the later ones cannot get past
/// ends the list.
fn he_adc_checks(a: &HeAdcReport) -> Vec<BoardCheck> {
    if !a.ran {
        return vec![adc_not_run_check(a)];
    }
    let (answers, answered) = adc_answers_check(a);
    let mut checks = vec![answers];
    if !answered {
        return checks;
    }
    checks.extend([
        adc_writes_check(a),
        adc_offset_check(a),
        // Step 4: signal margin, the fixed pattern at rising SCLK
        speed_check(a),
        adc_supply_check(a),
    ]);
    checks.extend(sensor_checks(a));
    checks
}

/// A check in the ADC group
fn adc(name: &'static str, status: CheckStatus, detail: String) -> BoardCheck {
    BoardCheck::new(name, status, detail).in_group(CheckGroup::Adc)
}

/// The test did not run: why, as the one check
fn adc_not_run_check(a: &HeAdcReport) -> BoardCheck {
    let status = if a.message.contains("key input") {
        CheckStatus::Warn
    } else {
        CheckStatus::Fail
    };
    adc(
        "ADC test",
        status,
        format!(
            "The ADC test did not run: {}. The pad picks its input at boot: restart it \
             with the module plugged in.",
            if a.message.is_empty() {
                "no reason given"
            } else {
                &a.message
            }
        ),
    )
}

/// Step 1: does the ADC answer at all? The check, and whether the later
/// steps can mean anything
fn adc_answers_check(a: &HeAdcReport) -> (BoardCheck, bool) {
    match a.status_after_reset {
        None => (
            adc(
                "ADC answers",
                CheckStatus::Fail,
                format!(
                    "The pad's SPI failed before the ADC could answer: {}.",
                    a.message
                ),
            ),
            false,
        ),
        Some(0x00) => (
            adc(
                "ADC answers",
                CheckStatus::Fail,
                format!(
                    "MISO reads all zeros: the ADS7028 (U4) does not answer. Check the \
                     module's 3V3 (DVDD, contacts 3 and 12), the {SPI_LINES} and U4's \
                     soldering, especially its exposed pad."
                ),
            ),
            false,
        ),
        Some(0xFF) => (
            adc(
                "ADC answers",
                CheckStatus::Fail,
                format!(
                    "MISO reads all ones: nothing drives it. U4 may be unpowered or not \
                     selected: check DVDD (3V3), CS and its 100 kΩ pull-up R4, and the {SPI_LINES}."
                ),
            ),
            false,
        ),
        Some(s) if s & STATUS_CRC_ERR_FUSE != 0 => (
            adc(
                "ADC answers",
                CheckStatus::Fail,
                format!(
                    "The ADS7028 answers (status 0x{s:02X}) but did not load its factory \
                     configuration (CRC_ERR_FUSE). Power-cycle the pad; if it stays, U4 is faulty."
                ),
            ),
            false,
        ),
        Some(0x81) => (
            adc(
                "ADC answers",
                CheckStatus::Pass,
                "The ADS7028 answers over SPI and resets on command (status 0x81).".to_string(),
            ),
            true,
        ),
        Some(s) => (
            adc(
                "ADC answers",
                CheckStatus::Fail,
                format!(
                    "The ADC's status reads 0x{s:02X} after a reset, not 0x81: bits arrive \
                     shifted or corrupted. A slow or loaded SCLK or MISO line does this: check \
                     the {SPI_LINES} for a bad joint or a bridge to a neighbour."
                ),
            ),
            s & STATUS_RSVD != 0,
        ),
    }
}

/// Step 2: do writes land and read back?
fn adc_writes_check(a: &HeAdcReport) -> BoardCheck {
    let cleared = a.status_after_clear == Some(0x80);
    if a.walk_writes > 0 && a.walk_mismatches == 0 && cleared {
        adc(
            "Register writes",
            CheckStatus::Pass,
            format!(
                "{} register writes read back exactly: MOSI, MISO and SCLK carry every bit \
                 both ways.",
                a.walk_writes
            ),
        )
    } else if a.walk_mismatches == a.walk_writes && a.walk_writes > 0 {
        adc(
            "Register writes",
            CheckStatus::Fail,
            "The ADC answers, but no register write takes: MOSI does not reach it. Check \
             FFC contact 8 (MOSI) and its carrier socket P1-2 (GPIO4)."
                .to_string(),
        )
    } else {
        adc(
            "Register writes",
            CheckStatus::Fail,
            format!(
                "{} of {} register writes read back wrong (bits 0x{:02X} affected){}. A \
                 marginal MOSI or MISO line: look for a cold joint at U4 or the FFC connectors.",
                a.walk_mismatches,
                a.walk_writes,
                a.walk_wrong_bits,
                if cleared {
                    ""
                } else {
                    ", and BOR would not clear"
                }
            ),
        )
    }
}

/// Step 3: the ADC's offset calibration
fn adc_offset_check(a: &HeAdcReport) -> BoardCheck {
    if a.cal_done {
        adc(
            "Offset calibration",
            CheckStatus::Pass,
            "The ADC calibrated its offset.".to_string(),
        )
    } else {
        adc(
            "Offset calibration",
            CheckStatus::Warn,
            "The ADC's offset calibration did not finish within 10 ms.".to_string(),
        )
    }
}

/// Step 5: did the supply hold through the test?
fn adc_supply_check(a: &HeAdcReport) -> BoardCheck {
    match a.status_end {
        None => adc(
            "Supply",
            CheckStatus::Warn,
            "The ADC's status could not be read at the end.".to_string(),
        ),
        Some(s) if s & STATUS_BOR != 0 => adc(
            "Supply",
            CheckStatus::Fail,
            format!(
                "The ADC reset itself during the test (BOR, status 0x{s:02X}): its supply \
                 dipped. Check the LDO U5, its 5 V (contacts 2 and 13, ferrite FB1) and C1-C3."
            ),
        ),
        Some(s) if s & STATUS_CRC_ERR_IN != 0 => adc(
            "Supply",
            CheckStatus::Warn,
            format!(
                "The ADC flagged a corrupted frame (CRC_ERR_IN, status 0x{s:02X}) although \
                 the pad does not use CRC yet: noise on the SPI lines."
            ),
        ),
        Some(_) => adc(
            "Supply",
            CheckStatus::Pass,
            "The ADC stayed powered through the test (no brown-out).".to_string(),
        ),
    }
}

fn mhz(hz: u32) -> String {
    let m = hz as f64 / 1e6;
    if m.fract() == 0.0 {
        format!("{m:.0} MHz")
    } else {
        format!("{m:.1} MHz")
    }
}

fn speed_check(a: &HeAdcReport) -> BoardCheck {
    let tried: Vec<&HeAdcSpeed> = a.speeds.iter().filter(|s| s.frames > 0).collect();
    let table = tried
        .iter()
        .map(|s| format!("{} {}/{}", mhz(s.sclk_hz), s.errors, s.frames))
        .collect::<Vec<_>>()
        .join(", ");
    let first_bad = tried.iter().find(|s| s.errors > 0);
    let best_clean = tried
        .iter()
        .take_while(|s| s.errors == 0)
        .last()
        .map(|s| s.sclk_hz);
    let (status, verdict) = match (first_bad, best_clean) {
        (None, Some(best)) => (
            CheckStatus::Pass,
            format!("Every pattern read clean up to {}.", mhz(best)),
        ),
        (None, None) => (CheckStatus::Skip, "Not measured.".to_string()),
        (Some(bad), _) if bad.sclk_hz <= a.sclk_hz.max(4_000_000) => (
            CheckStatus::Fail,
            format!(
                "Patterns read wrong at {}, a speed the pad relies on: the SPI link is \
                 faulty, not just slow. Check the {SPI_LINES}.",
                mhz(bad.sclk_hz)
            ),
        ),
        (Some(bad), Some(best)) if bad.sclk_hz <= 10_000_000 => (
            CheckStatus::Warn,
            format!(
                "Clean up to {}, but errors from {}: little margin. Reseat both ends of the \
                 FFC and check its contacts.",
                mhz(best),
                mhz(bad.sclk_hz)
            ),
        ),
        (Some(bad), Some(best)) => (
            CheckStatus::Pass,
            format!(
                "Clean up to {}; errors from {} are the long cable's limit, far above what \
                 the pad uses.",
                mhz(best),
                mhz(bad.sclk_hz)
            ),
        ),
        (Some(bad), None) => (
            CheckStatus::Fail,
            format!("Patterns read wrong from {}.", mhz(bad.sclk_hz)),
        ),
    };
    BoardCheck::new(
        "Signal margin",
        status,
        format!("{verdict} Fixed pattern 0xA5A, errors per frames: {table}."),
    )
    .in_group(CheckGroup::Adc)
}

/// A DRV5055 rests at half its supply with no magnet near: 2048 of 4096
const SENSOR_REST_RANGE: (f64, f64) = (1700.0, 2400.0);
/// Near the rails: no output, or shorted
const SENSOR_RAIL_MARGIN: f64 = 100.0;
/// Standard deviation in codes (1 code = 0.8 mV)
const SENSOR_NOISE_PASS: f64 = 3.0;
const SENSOR_NOISE_WARN: f64 = 8.0;

fn sensor_checks(a: &HeAdcReport) -> Vec<BoardCheck> {
    const NAMES: [&str; 3] = ["Key 1 sensor", "Key 2 sensor", "Key 3 sensor"];
    let sensor = |i: usize, status, detail: String| {
        BoardCheck::new(NAMES[i], status, detail).in_group(CheckGroup::Sensors)
    };
    if a.channels.is_empty() {
        return vec![
            BoardCheck::new("Sensors", CheckStatus::Skip, "The sensors were not read.")
                .in_group(CheckGroup::Sensors),
        ];
    }
    if a.channels.len() == 3 && a.channels.iter().all(|c| c.mean() < SENSOR_RAIL_MARGIN) {
        return vec![BoardCheck::new(
            "Sensor supply",
            CheckStatus::Fail,
            "All three sensors read 0 V: their supply is off. Check the LDO U5 (AVDD) \
             and the 5 V reaching it: FFC contacts 2 and 13, ferrite FB1.",
        )
        .in_group(CheckGroup::Sensors)];
    }

    let mut checks = Vec::new();
    for (i, c) in a.channels.iter().enumerate().take(3) {
        let (u, r, cap) = HE_V3_KEY_PARTS[i];
        let m = c.mean();
        let v = c.volts();
        let noise = c.noise();
        let pp = c.max.saturating_sub(c.min);
        let stats = format!(
            "{v:.3} V ({m:.0} codes, AIN{}), noise {noise:.1} codes rms, {pp} peak-to-peak.",
            c.ain
        );
        let (status, verdict) = if m < SENSOR_RAIL_MARGIN {
            (
                CheckStatus::Fail,
                format!(
                    "Reads 0 V: no output from {u}, or AIN{} shorted to GND. Check {u}, {r} \
                     (220 Ω) and {cap} (10 nF).",
                    c.ain
                ),
            )
        } else if m > HE_V3_FULL_SCALE - SENSOR_RAIL_MARGIN {
            (
                CheckStatus::Fail,
                format!(
                    "Reads full scale: AIN{} is shorted to AVDD, or {u}'s output is. Check \
                     {u} and {r}.",
                    c.ain
                ),
            )
        } else if noise > SENSOR_NOISE_WARN {
            (
                CheckStatus::Fail,
                format!("Far too noisy for a still sensor: check {u}'s 100 nF and {cap}."),
            )
        } else if !(SENSOR_REST_RANGE.0..=SENSOR_REST_RANGE.1).contains(&m) {
            (
                CheckStatus::Warn,
                "Rests away from half supply (1.65 V). Normal with a key fitted, whose \
                 magnet shifts it; otherwise a magnet or steel is near the sensor."
                    .to_string(),
            )
        } else if noise > SENSOR_NOISE_PASS {
            (
                CheckStatus::Warn,
                "Rests where it should, but noisier than expected.".to_string(),
            )
        } else {
            (
                CheckStatus::Pass,
                "Rests at half supply, quiet.".to_string(),
            )
        };
        checks.push(sensor(i, status, format!("{verdict} {stats}")));
    }
    checks
}

/// The interactive half of the sensor test: the person moves a magnet over
/// each key in turn, the app runs the board test over and over and feeds
/// every report here. A sensor passes once its reading moves well away from
/// where it rested; another sensor following it closely means their ADC
/// inputs are bridged.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MagnetTest {
    baseline: Option<Vec<f64>>,
    /// Largest movement seen per sensor, in codes
    peak: Vec<f64>,
    /// Largest share another sensor moved while this one moved most
    crosstalk: Vec<f64>,
    pub reports: u32,
}

/// Movement that proves a sensor sees a magnet: ~0.2 V
pub const MAGNET_MOVE_CODES: f64 = 250.0;
/// Another sensor moving this share as much: bridged inputs, or sensors that
/// see each other's magnet
const MAGNET_CROSSTALK_SHARE: f64 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MagnetKey {
    Waiting { moved: f64 },
    Seen { moved: f64 },
    Crosstalk { moved: f64, share: f64 },
}

impl MagnetTest {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one board test report. Reports without sensor readings are ignored.
    pub fn update(&mut self, report: &BoardTestReport) {
        let Some(adc) = report
            .he_adc
            .as_ref()
            .filter(|a| a.ran && !a.channels.is_empty())
        else {
            return;
        };
        let now: Vec<f64> = adc.channels.iter().map(HeAdcChannel::mean).collect();
        self.reports += 1;
        let Some(base) = &self.baseline else {
            self.peak = vec![0.0; now.len()];
            self.crosstalk = vec![0.0; now.len()];
            self.baseline = Some(now);
            return;
        };
        let delta: Vec<f64> = now.iter().zip(base).map(|(n, b)| (n - b).abs()).collect();
        let Some((lead, &lead_delta)) = delta.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))
        else {
            return;
        };
        for (i, d) in delta.iter().enumerate() {
            if i < self.peak.len() && *d > self.peak[i] {
                self.peak[i] = *d;
            }
        }
        if lead_delta >= MAGNET_MOVE_CODES {
            let second = delta
                .iter()
                .enumerate()
                .filter(|&(i, _)| i != lead)
                .map(|(_, d)| *d)
                .fold(0.0, f64::max);
            let share = second / lead_delta;
            if share > self.crosstalk[lead] {
                self.crosstalk[lead] = share;
            }
        }
    }

    /// Readings at the start, in codes, once the first report came
    pub fn baseline(&self) -> Option<&[f64]> {
        self.baseline.as_deref()
    }

    pub fn key(&self, i: usize) -> MagnetKey {
        let moved = self.peak.get(i).copied().unwrap_or(0.0);
        let share = self.crosstalk.get(i).copied().unwrap_or(0.0);
        if moved < MAGNET_MOVE_CODES {
            MagnetKey::Waiting { moved }
        } else if share >= MAGNET_CROSSTALK_SHARE {
            MagnetKey::Crosstalk { moved, share }
        } else {
            MagnetKey::Seen { moved }
        }
    }

    pub fn keys(&self) -> usize {
        self.peak.len()
    }

    /// Every sensor has seen the magnet
    pub fn done(&self) -> bool {
        self.keys() > 0
            && (0..self.keys()).all(|i| !matches!(self.key(i), MagnetKey::Waiting { .. }))
    }

    /// The checks to show for it so far
    pub fn checks(&self) -> Vec<BoardCheck> {
        const NAMES: [&str; 3] = ["Key 1 magnet", "Key 2 magnet", "Key 3 magnet"];
        (0..self.keys().min(3))
            .map(|i| {
                let (status, detail) = match self.key(i) {
                    MagnetKey::Waiting { moved } => (
                        CheckStatus::Skip,
                        format!(
                            "Not seen yet: moved {moved:.0} codes, needs {MAGNET_MOVE_CODES:.0}."
                        ),
                    ),
                    MagnetKey::Seen { moved } => (
                        CheckStatus::Pass,
                        format!("Sees the magnet ({moved:.0} codes), on its own."),
                    ),
                    MagnetKey::Crosstalk { moved, share } => (
                        CheckStatus::Warn,
                        format!(
                            "Sees the magnet ({moved:.0} codes), but another sensor moved {:.0} % \
                             as much. Hold the magnet over this key only; if it stays, look for \
                             a bridge between U4's AIN pins.",
                            share * 100.0
                        ),
                    ),
                };
                BoardCheck::new(NAMES[i], status, detail).in_group(CheckGroup::Sensors)
            })
            .collect()
    }
}

fn key_pins_check(r: &BoardTestReport) -> BoardCheck {
    if r.on_carrier_pins() {
        return BoardCheck::new(
            "Key pins",
            CheckStatus::Pass,
            "Keys are set to GPIO10 and GPIO7, where the carrier routes them.",
        );
    }
    BoardCheck {
        fix: Some(BoardFix::UseCarrierKeyPins),
        ..BoardCheck::new(
            "Key pins",
            CheckStatus::Fail,
            format!(
                "Keys are set to GPIO{} / GPIO{}, but the carrier routes the MX module to \
                 GPIO10 (Key 1) and GPIO7 (Key 2). Set Key 1 = GPIO10 and Key 2 = GPIO7.",
                r.key1_gpio, r.key2_gpio
            ),
        )
    }
}

fn key_line_check(r: &BoardTestReport, key: u8, gpio: u32, mx: bool) -> BoardCheck {
    let name = match key {
        1 => "Key 1 line",
        2 => "Key 2 line",
        _ => "Key 3 line",
    };
    // What sits on that key's line between the pad and the switch, with the
    // module on a straight cable: the FFC contact, the carrier socket, the
    // module's pull-up
    let (conn_pin, socket, resistor, carrier_pin) = match key {
        1 => (10, "P1-10", "R1", CARRIER_KEY1_GPIO),
        2 => (11, "P1-9", "R2", CARRIER_KEY2_GPIO),
        _ => (5, "P1-3", "R3", CARRIER_KEY3_GPIO),
    };

    if !r.tested(gpio) {
        return BoardCheck::new(name, CheckStatus::Skip, format!("GPIO{gpio} not tested."));
    }
    if !r.up(gpio) {
        let whereabouts = if mx {
            format!(
                " (a solder bridge at the hot-swap socket, connector pin {conn_pin}, or the \
                 carrier socket)"
            )
        } else {
            String::new()
        };
        return BoardCheck::new(
            name,
            CheckStatus::Fail,
            format!(
                "GPIO{gpio} reads low: the switch was held during the test, or the line is \
                 shorted to GND{whereabouts}. Release the keys and run the test again."
            ),
        );
    }
    let pulled_up = r.down(gpio);
    match (mx, gpio == carrier_pin, pulled_up) {
        (true, true, true) => BoardCheck::new(
            name,
            CheckStatus::Pass,
            format!(
                "The module's pull-up reaches GPIO{gpio}: the cable, connector pin \
                 {conn_pin} and the carrier socket {socket} are connected."
            ),
        ),
        (true, true, false) => BoardCheck::new(
            name,
            CheckStatus::Fail,
            format!(
                "The MX module's 10 kΩ pull-up does not reach GPIO{gpio}: Key {key}'s line \
                 is open. Check the cable at connector pin {conn_pin}, the carrier socket \
                 {socket}, and {resistor} on the module."
            ),
        ),
        (true, false, _) => BoardCheck::new(
            name,
            CheckStatus::Skip,
            format!("GPIO{gpio} is not a carrier key pin; fix the key pins first."),
        ),
        (false, _, true) => BoardCheck::new(
            name,
            CheckStatus::Pass,
            format!("GPIO{gpio} idles high, with an external pull-up."),
        ),
        (false, _, false) => BoardCheck::new(
            name,
            CheckStatus::Pass,
            format!(
                "GPIO{gpio} idles high on the pad's pull-up (no external pull-up, normal \
                 for a hand-wired switch)."
            ),
        ),
    }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}
