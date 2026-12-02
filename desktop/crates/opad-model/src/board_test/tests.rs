use super::*;

/// D7-05: the model's module bands sit inside the firmware's classes
/// (module_id.h), and "ID present" is the firmware's own threshold
#[test]
fn module_id_bands_match_the_firmware() {
    const SRC: &str = include_str!("../../../../../firmware/main/input/module_id.h");
    let mv = |name: &str| -> u32 {
        let line = SRC
            .lines()
            .find(|l| l.starts_with(&format!("#define {name} ")))
            .unwrap_or_else(|| panic!("module_id.h defines {name}"));
        line.split_whitespace().nth(2).unwrap().parse().unwrap()
    };
    assert_eq!(ID_PRESENT_MIN_MV, mv("MODULE_ID_PRESENT_MIN_MV"));
    assert!(HE_V3_ID_RANGE_MV.0 >= mv("MODULE_ID_PROTOTYPE_MAX_MV"));
    assert!(HE_V3_ID_RANGE_MV.1 <= mv("MODULE_ID_HE_V3_MAX_MV"));
    assert!(MX_V3_ID_RANGE_MV.0 >= mv("MODULE_ID_HE_V3_MAX_MV"));
    assert!(MX_V3_ID_RANGE_MV.1 <= mv("MODULE_ID_MX_V3_MAX_MV"));
    assert_eq!(ID_TOO_HIGH_MV, mv("MODULE_ID_MX_V3_MAX_MV"));
}
const KEYS: u64 = (1 << 10) | (1 << 7);

/// The HE V3 module as measured on the bench (2026-11-20), healthy
fn healthy_he_v3() -> BoardTestReport {
    let speed = |mhz: u32| HeAdcSpeed {
        sclk_hz: mhz * 1_000_000,
        frames: 500,
        errors: 0,
    };
    let channel = |ain: u32, mean: u32| HeAdcChannel {
        ain,
        samples: 256,
        min: mean - 3,
        max: mean + 3,
        mean_x16: mean * 16,
        noise_x100: 120,
    };
    BoardTestReport {
        ran: true,
        boot_module: InputModule::HallEffectV3,
        module: InputModule::HallEffectV3,
        id_mv: Some(1655),
        id_loaded_mv: Some(440),
        key1_gpio: 10,
        key2_gpio: 7,
        keys_enabled: false,
        he_adc: Some(HeAdcReport {
            ran: true,
            sclk_hz: 4_000_000,
            status_after_reset: Some(0x81),
            status_after_clear: Some(0x80),
            walk_writes: 20,
            cal_done: true,
            status_end: Some(0x80),
            speeds: vec![speed(1), speed(4), speed(10), speed(20)],
            channels: vec![channel(5, 2050), channel(4, 2040), channel(3, 2061)],
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn adc(r: &mut BoardTestReport) -> &mut HeAdcReport {
    r.he_adc.as_mut().unwrap()
}

#[test]
fn healthy_he_v3_passes() {
    let checks = evaluate(&healthy_he_v3());
    assert_eq!(overall(&checks), CheckStatus::Pass, "{checks:#?}");
    assert!(checks.iter().any(|c| c.group == CheckGroup::Adc));
    assert_eq!(
        checks
            .iter()
            .filter(|c| c.group == CheckGroup::Sensors)
            .count(),
        3
    );
    assert!(checks.iter().all(|c| c.name != "Key pins"));
}

#[test]
fn he_v3_reversed_cable_is_fine_and_said() {
    let r = BoardTestReport {
        cable_reversed: true,
        ..healthy_he_v3()
    };
    let cable = find(&evaluate(&r), "Cable").clone();
    assert_eq!(cable.status, CheckStatus::Pass);
    assert!(cable.detail.contains("turned over"));
}

#[test]
fn silent_adc_names_miso() {
    let mut r = healthy_he_v3();
    adc(&mut r).status_after_reset = Some(0x00);
    let checks = evaluate(&r);
    let c = find(&checks, "ADC answers");
    assert_eq!(c.status, CheckStatus::Fail);
    assert!(c.detail.contains("MISO"));
    // Nothing after a silent ADC is judged
    assert!(checks.iter().all(|c| c.group != CheckGroup::Sensors));
}

#[test]
fn writes_that_never_land_blame_mosi() {
    let mut r = healthy_he_v3();
    let a = adc(&mut r);
    a.walk_mismatches = 20;
    a.walk_wrong_bits = 0xFF;
    a.status_after_clear = Some(0x81);
    let c = find(&evaluate(&r), "Register writes").clone();
    assert_eq!(c.status, CheckStatus::Fail);
    assert!(c.detail.contains("MOSI"));
}

#[test]
fn errors_at_10_mhz_warn() {
    let mut r = healthy_he_v3();
    adc(&mut r).speeds[2].errors = 7;
    let c = find(&evaluate(&r), "Signal margin").clone();
    assert_eq!(c.status, CheckStatus::Warn, "{}", c.detail);
    assert!(c.detail.contains("4 MHz"));
}

#[test]
fn errors_at_working_speed_fail() {
    let mut r = healthy_he_v3();
    adc(&mut r).speeds[1].errors = 1;
    assert_eq!(
        find(&evaluate(&r), "Signal margin").status,
        CheckStatus::Fail
    );
}

#[test]
fn brown_out_during_test_fails_supply() {
    let mut r = healthy_he_v3();
    adc(&mut r).status_end = Some(0x81);
    let c = find(&evaluate(&r), "Supply").clone();
    assert_eq!(c.status, CheckStatus::Fail);
    assert!(c.detail.contains("U5"));
}

#[test]
fn dead_and_shorted_sensors_name_their_parts() {
    let mut r = healthy_he_v3();
    let a = adc(&mut r);
    a.channels[1].mean_x16 = 3 * 16;
    a.channels[2].mean_x16 = 4090 * 16;
    let checks = evaluate(&r);
    let k2 = find(&checks, "Key 2 sensor");
    assert_eq!(k2.status, CheckStatus::Fail);
    assert!(
        k2.detail.contains("U2") && k2.detail.contains("R6"),
        "{}",
        k2.detail
    );
    assert_eq!(find(&checks, "Key 3 sensor").status, CheckStatus::Fail);
    assert_eq!(find(&checks, "Key 1 sensor").status, CheckStatus::Pass);
}

#[test]
fn all_sensors_at_zero_is_the_ldo() {
    let mut r = healthy_he_v3();
    for c in &mut adc(&mut r).channels {
        c.mean_x16 = 16;
    }
    let checks = evaluate(&r);
    let c = find(&checks, "Sensor supply");
    assert_eq!(c.status, CheckStatus::Fail);
    assert!(c.detail.contains("U5"));
}

#[test]
fn fitted_key_shifts_rest_and_warns() {
    let mut r = healthy_he_v3();
    adc(&mut r).channels[0].mean_x16 = 2900 * 16;
    assert_eq!(
        find(&evaluate(&r), "Key 1 sensor").status,
        CheckStatus::Warn
    );
}

#[test]
fn adc_test_refused_with_keys_on() {
    let mut r = healthy_he_v3();
    *adc(&mut r) = HeAdcReport {
        message: "key input is on: restart the pad".into(),
        ..Default::default()
    };
    let checks = evaluate(&r);
    let c = find(&checks, "ADC test");
    assert_eq!(c.status, CheckStatus::Warn);
}

#[test]
fn old_firmware_with_he_v3_says_update() {
    let r = BoardTestReport {
        boot_module: InputModule::None,
        module: InputModule::None,
        id_mv: Some(1655),
        id_loaded_mv: Some(440),
        keys_enabled: false,
        ..healthy_mx_v3()
    };
    let m = find(&evaluate(&r), "Input module").clone();
    assert_eq!(m.status, CheckStatus::Warn);
    assert!(m.detail.contains("Hall Effect V3") && m.detail.contains("firmware"));
}

fn with_means(means: [u32; 3]) -> BoardTestReport {
    let mut r = healthy_he_v3();
    for (c, m) in adc(&mut r).channels.iter_mut().zip(means) {
        c.mean_x16 = m * 16;
    }
    r
}

#[test]
fn magnet_test_sees_each_key_on_its_own() {
    let mut t = MagnetTest::new();
    t.update(&with_means([2048, 2048, 2048]));
    assert!(!t.done());
    t.update(&with_means([2600, 2100, 2048]));
    assert!(matches!(t.key(0), MagnetKey::Seen { .. }));
    assert!(matches!(t.key(1), MagnetKey::Waiting { .. }));
    t.update(&with_means([2048, 1500, 2048]));
    t.update(&with_means([2048, 2048, 2500]));
    assert!(t.done(), "{t:?}");
    assert!(t.checks().iter().all(|c| c.status == CheckStatus::Pass));
}

#[test]
fn magnet_test_flags_bridged_inputs() {
    let mut t = MagnetTest::new();
    t.update(&with_means([2048, 2048, 2048]));
    t.update(&with_means([2600, 2580, 2048]));
    assert!(matches!(t.key(0), MagnetKey::Crosstalk { .. }));
    assert_eq!(t.checks()[0].status, CheckStatus::Warn);
}

#[test]
fn magnet_test_ignores_reports_without_sensors() {
    let mut t = MagnetTest::new();
    t.update(&healthy_mx_v3());
    assert_eq!(t.reports, 0);
    assert_eq!(t.keys(), 0);
}

fn find<'a>(checks: &'a [BoardCheck], name: &str) -> &'a BoardCheck {
    checks
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("no {name} check in {checks:#?}"))
}

/// The MX V3 module on a straight cable, as on the bench (2026-11-20)
fn healthy_mx_v3() -> BoardTestReport {
    const LINES: u64 = KEYS | (1 << 6);
    BoardTestReport {
        ran: true,
        message: String::new(),
        boot_module: InputModule::MxV3,
        module: InputModule::MxV3,
        id_mv: Some(2266),
        id_loaded_mv: Some(856),
        key1_gpio: 10,
        key2_gpio: 7,
        keys_enabled: true,
        tested_gpios: LINES,
        high_with_pullup: LINES,
        high_with_pulldown: LINES,
        cable_reversed: false,
        he_adc: None,
    }
}

#[test]
fn healthy_mx_v3_tests_key_3() {
    let checks = evaluate(&healthy_mx_v3());
    assert_eq!(overall(&checks), CheckStatus::Pass, "{checks:#?}");
    let k3 = find(&checks, "Key 3 line");
    assert!(
        k3.detail.contains("GPIO6") && k3.detail.contains("P1-3"),
        "{k3:#?}"
    );
    // The FFC contact is named
    assert!(find(&checks, "Key 1 line").detail.contains("pin 10"));
}

#[test]
fn mx_v3_key_3_open_names_r3() {
    let r = BoardTestReport {
        high_with_pulldown: KEYS,
        ..healthy_mx_v3()
    };
    let k3 = find(&evaluate(&r), "Key 3 line").clone();
    assert_eq!(k3.status, CheckStatus::Fail);
    assert!(
        k3.detail.contains("R3") && k3.detail.contains("pin 5"),
        "{k3:#?}"
    );
}

#[test]
fn mx_v3_on_old_firmware_skips_key_3() {
    let r = BoardTestReport {
        tested_gpios: KEYS,
        high_with_pullup: KEYS,
        high_with_pulldown: KEYS,
        ..healthy_mx_v3()
    };
    let checks = evaluate(&r);
    assert_eq!(find(&checks, "Key 3 line").status, CheckStatus::Skip);
    assert_eq!(find(&checks, "Key 1 line").status, CheckStatus::Pass);
}

#[test]
fn refused_test_is_one_skip() {
    let r = BoardTestReport {
        ran: false,
        message: "not while a map is played".into(),
        ..Default::default()
    };
    let checks = evaluate(&r);
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].status, CheckStatus::Skip);
    assert!(checks[0].detail.contains("map"));
}

#[test]
fn hand_wired_pad_without_module_is_fine() {
    let r = BoardTestReport {
        boot_module: InputModule::None,
        module: InputModule::None,
        id_mv: Some(20),
        id_loaded_mv: Some(0),
        key1_gpio: 14,
        key2_gpio: 9,
        tested_gpios: (1 << 14) | (1 << 9),
        high_with_pullup: (1 << 14) | (1 << 9),
        high_with_pulldown: 0,
        ..healthy_mx_v3()
    };
    let checks = evaluate(&r);
    assert_eq!(overall(&checks), CheckStatus::Pass, "{checks:#?}");
    assert_eq!(find(&checks, "Input module").status, CheckStatus::Skip);
}

#[test]
fn missing_module_on_carrier_pins_fails() {
    let r = BoardTestReport {
        boot_module: InputModule::None,
        module: InputModule::None,
        id_mv: Some(20),
        id_loaded_mv: Some(0),
        tested_gpios: KEYS,
        high_with_pullup: KEYS,
        high_with_pulldown: 0,
        ..healthy_mx_v3()
    };
    let checks = evaluate(&r);
    let m = find(&checks, "Input module");
    assert_eq!(m.status, CheckStatus::Fail);
    assert!(m.detail.contains("P2-1"));
}

#[test]
fn wrong_key_pins_offer_the_fix() {
    let r = BoardTestReport {
        key1_gpio: 14,
        key2_gpio: 9,
        tested_gpios: (1 << 14) | (1 << 9),
        high_with_pullup: (1 << 14) | (1 << 9),
        high_with_pulldown: 0,
        ..healthy_mx_v3()
    };
    let checks = evaluate(&r);
    let pins = find(&checks, "Key pins");
    assert_eq!(pins.status, CheckStatus::Fail);
    assert_eq!(pins.fix, Some(BoardFix::UseCarrierKeyPins));
    // The key lines say nothing about pins the module isn't on
    assert_eq!(find(&checks, "Key 1 line").status, CheckStatus::Skip);
}

#[test]
fn open_key_line_points_at_its_parts() {
    let r = BoardTestReport {
        high_with_pulldown: (1 << 10) | (1 << 6), // key 2's pull-up is missing
        ..healthy_mx_v3()
    };
    let checks = evaluate(&r);
    assert_eq!(find(&checks, "Key 1 line").status, CheckStatus::Pass);
    let k2 = find(&checks, "Key 2 line");
    assert_eq!(k2.status, CheckStatus::Fail);
    assert!(
        k2.detail.contains("P1-9") && k2.detail.contains("R2"),
        "{}",
        k2.detail
    );
}

#[test]
fn low_key_line_is_held_or_shorted() {
    let r = BoardTestReport {
        high_with_pullup: (1 << 7) | (1 << 6),
        high_with_pulldown: (1 << 7) | (1 << 6),
        ..healthy_mx_v3()
    };
    let k1 = evaluate(&r)
        .into_iter()
        .find(|c| c.name == "Key 1 line")
        .unwrap();
    assert_eq!(k1.status, CheckStatus::Fail);
    assert!(k1.detail.contains("held"));
}

#[test]
fn prototype_module_fails_and_skips_key_lines() {
    let r = BoardTestReport {
        boot_module: InputModule::Prototype,
        module: InputModule::Prototype,
        id_mv: Some(1060),
        id_loaded_mv: Some(600),
        keys_enabled: false,
        tested_gpios: 0,
        high_with_pullup: 0,
        high_with_pulldown: 0,
        ..healthy_mx_v3()
    };
    let checks = evaluate(&r);
    assert_eq!(find(&checks, "Input module").status, CheckStatus::Fail);
    assert_eq!(find(&checks, "Key lines").status, CheckStatus::Skip);
    assert!(checks.iter().all(|c| c.name != "Key pins"));
}

#[test]
fn module_change_since_boot_warns() {
    let r = BoardTestReport {
        boot_module: InputModule::None,
        ..healthy_mx_v3()
    };
    assert_eq!(find(&evaluate(&r), "Since boot").status, CheckStatus::Warn);
}

#[test]
fn unreadable_id_fails() {
    let r = BoardTestReport {
        id_mv: None,
        ..healthy_mx_v3()
    };
    assert_eq!(
        find(&evaluate(&r), "Input module").status,
        CheckStatus::Fail
    );
}
