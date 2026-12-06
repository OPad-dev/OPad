//! `opad_model::pad_contract` (and the model's other copies of what the pad
//! defines) against the firmware sources at the same commit. A firmware
//! change that moves a default, a range or a number fails here, in the same
//! change. Test-only: nothing outside `cargo test` reads the firmware tree.

use opad_model::pad_contract::{self as contract, partitions, usb};
use opad_model::{board_test, diag, result_anim, HeKeyConfig, HeRtMode, SwipeAction};

const DEVICE_CONFIG_H: &str = include_str!("../../../../firmware/main/config/device_config.h");
const CONFIG_VALIDATE_C: &str = include_str!("../../../../firmware/main/config/config_validate.c");
const DEBOUNCE_H: &str = include_str!("../../../../firmware/main/input/debounce.h");
const HE_CONFIG_RECORD_H: &str =
    include_str!("../../../../firmware/main/config/he_config_record.h");
const HE_PARAMS_H: &str = include_str!("../../../../firmware/main/input/he_params.h");
const HE_BACKEND_C: &str = include_str!("../../../../firmware/main/input/he_backend.c");
const PROTOCOL_TX_C: &str = include_str!("../../../../firmware/main/protocol/protocol_tx.c");
const USB_DESCRIPTORS_C: &str = include_str!("../../../../firmware/main/usb/usb_descriptors.c");
const PARTITIONS_CSV: &str = include_str!("../../../../firmware/partitions.csv");
const DIAG_H: &str = include_str!("../../../../firmware/main/diag/diag.h");
const BOARD_PINS_H: &str =
    include_str!("../../../../firmware/boards/waveshare_esp32s3_touch_lcd_2/board_pins.h");
const UI_ANIM_H: &str = include_str!("../../../../firmware/main/ui/core/ui_anim.h");
const TOUCH_RETRY_C: &str = include_str!("../../../../firmware/main/input/touch_retry.c");

/// A C integer literal: decimal or hex, with an optional `u` suffix
fn c_int(s: &str) -> u32 {
    let s = s.trim().trim_end_matches(['u', 'U']);
    match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => s.parse(),
    }
    .unwrap_or_else(|_| panic!("{s:?} is not a C integer"))
}

/// The value of `#define NAME value`: a number, or the name of a `NAME = n`
/// enum constant or another define in the same source
fn c_define(src: &str, name: &str) -> u32 {
    let prefix = format!("#define {name} ");
    let line = src
        .lines()
        .find(|l| l.starts_with(&prefix))
        .unwrap_or_else(|| panic!("{name} is not defined"));
    let value = line[prefix.len()..]
        .split("//")
        .next()
        .unwrap()
        .trim()
        .trim_start_matches("GPIO_NUM_");
    match value.chars().next() {
        Some(c) if c.is_ascii_digit() => c_int(value),
        _ if src.contains(&format!("#define {value} ")) => c_define(src, value),
        _ => c_enum(src, value),
    }
}

/// The value of an enum constant `NAME = n,`
fn c_enum(src: &str, name: &str) -> u32 {
    let prefix = format!("{name} = ");
    let line = src
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with(&prefix))
        .unwrap_or_else(|| panic!("no enum constant {name}"));
    c_int(line[prefix.len()..].split([',', ' ']).next().unwrap())
}

fn assert_has(src: &str, what: &str, needle: &str) {
    assert!(src.contains(needle), "{what}: expected `{needle}`");
}

#[test]
fn key_defaults_match_the_firmware() {
    let d = |n: &str| c_define(DEVICE_CONFIG_H, n);
    assert_eq!(
        contract::DEFAULT_KEY1_HID_USAGE,
        d("DEVICE_CONFIG_DEFAULT_KEY1")
    );
    assert_eq!(
        contract::DEFAULT_KEY2_HID_USAGE,
        d("DEVICE_CONFIG_DEFAULT_KEY2")
    );
    assert_eq!(
        contract::DEFAULT_KEY3_HID_USAGE,
        d("DEVICE_CONFIG_DEFAULT_KEY3")
    );
    assert_eq!(
        contract::DEFAULT_GAME_KEYS,
        d("DEVICE_CONFIG_DEFAULT_GAME_KEYS")
    );
    assert_eq!(
        contract::DEFAULT_KEY1_GPIO,
        d("DEVICE_CONFIG_DEFAULT_KEY1_GPIO")
    );
    assert_eq!(
        contract::DEFAULT_KEY2_GPIO,
        d("DEVICE_CONFIG_DEFAULT_KEY2_GPIO")
    );
}

#[test]
fn key_rules_match_the_validator() {
    let (lo, hi) = (
        contract::HID_USAGE_RANGE.start(),
        contract::HID_USAGE_RANGE.end(),
    );
    assert_has(
        CONFIG_VALIDATE_C,
        "usage_valid",
        &format!("usage >= 0x{lo:02X} && usage <= 0x{hi:02X}"),
    );
    // valid_game_keys is tested to be exactly this rule in pad_contract.rs
    assert_has(
        CONFIG_VALIDATE_C,
        "game keys",
        "ext->game_keys == 0 || ext->game_keys >= 0x07",
    );
}

#[test]
fn key_pins_match_the_firmware_list() {
    let start = CONFIG_VALIDATE_C
        .find("KEY_GPIO_ALLOWED[] = {")
        .expect("config_validate.c defines KEY_GPIO_ALLOWED[]");
    let body = &CONFIG_VALIDATE_C[start..];
    let body = &body[body.find('{').unwrap() + 1..body.find('}').unwrap()];
    let firmware: Vec<u32> = body.split(',').map(c_int).collect();
    let gpios: Vec<u32> = opad_model::KEY_PINS.iter().map(|p| p.gpio).collect();
    assert_eq!(gpios, firmware);
    assert!(opad_model::key_pin(contract::DEFAULT_KEY1_GPIO).is_some());
    assert!(opad_model::key_pin(contract::DEFAULT_KEY2_GPIO).is_some());
}

#[test]
fn timing_and_screen_match_the_firmware() {
    assert_eq!(
        *contract::DEBOUNCE_US_RANGE.start(),
        c_define(DEBOUNCE_H, "DEBOUNCE_MIN_US")
    );
    assert_eq!(
        *contract::DEBOUNCE_US_RANGE.end(),
        c_define(DEBOUNCE_H, "DEBOUNCE_MAX_US")
    );
    assert_eq!(
        contract::DEFAULT_DEBOUNCE_US,
        c_define(DEBOUNCE_H, "DEBOUNCE_DEFAULT_US")
    );
    assert_eq!(
        contract::DEFAULT_DEBOUNCE_US,
        c_define(DEVICE_CONFIG_H, "DEVICE_CONFIG_DEFAULT_DEBOUNCE_US")
    );
    assert_eq!(
        contract::DEFAULT_BRIGHTNESS,
        c_define(DEVICE_CONFIG_H, "DEVICE_CONFIG_DEFAULT_BRIGHTNESS")
    );
    assert_eq!(
        contract::DEFAULT_DISPLAY_SLEEP_SECONDS,
        c_define(DEVICE_CONFIG_H, "DEVICE_CONFIG_DEFAULT_SLEEP_S")
    );
    assert_eq!(
        contract::DEFAULT_GAMEPLAY_DISPLAY_HZ,
        c_define(DEVICE_CONFIG_H, "DEVICE_CONFIG_DEFAULT_GAMEPLAY_DISPLAY_HZ")
    );
    assert_eq!(*contract::BRIGHTNESS_RANGE.start(), 0);
    assert_has(
        CONFIG_VALIDATE_C,
        "brightness",
        &format!("cfg->brightness > {}", contract::BRIGHTNESS_RANGE.end()),
    );
    assert_has(
        CONFIG_VALIDATE_C,
        "sleep",
        &format!(
            "cfg->sleep_s != {} && (cfg->sleep_s < {} || cfg->sleep_s > {})",
            contract::DISPLAY_SLEEP_NEVER,
            contract::DISPLAY_SLEEP_RANGE.start(),
            contract::DISPLAY_SLEEP_RANGE.end()
        ),
    );
    // The pad takes 0 or 1..=60; the app offers a stricter range inside it
    assert_has(
        CONFIG_VALIDATE_C,
        "gameplay display hz",
        "cfg->gameplay_display_hz != 0 && (cfg->gameplay_display_hz < 1 || \
         cfg->gameplay_display_hz > 60)",
    );
    assert!(*contract::GAMEPLAY_HZ_RANGE.start() >= 1 && *contract::GAMEPLAY_HZ_RANGE.end() <= 60);
}

#[test]
fn swipe_actions_and_defaults_match_the_firmware() {
    for (action, name) in [
        (SwipeAction::None, "SWIPE_ACTION_NONE"),
        (SwipeAction::PrevTrack, "SWIPE_ACTION_PREV_TRACK"),
        (SwipeAction::NextTrack, "SWIPE_ACTION_NEXT_TRACK"),
        (SwipeAction::PlayPause, "SWIPE_ACTION_PLAY_PAUSE"),
        (SwipeAction::Mute, "SWIPE_ACTION_MUTE"),
        (SwipeAction::Key, "SWIPE_ACTION_KEY"),
        (SwipeAction::VolumeUp, "SWIPE_ACTION_VOLUME_UP"),
        (SwipeAction::VolumeDown, "SWIPE_ACTION_VOLUME_DOWN"),
    ] {
        assert_eq!(action.stored(), c_enum(DEVICE_CONFIG_H, name), "{name}");
    }
    for (action, name) in [
        (
            contract::DEFAULT_SWIPE_LEFT,
            "DEVICE_CONFIG_DEFAULT_SWIPE_LEFT",
        ),
        (
            contract::DEFAULT_SWIPE_RIGHT,
            "DEVICE_CONFIG_DEFAULT_SWIPE_RIGHT",
        ),
        (contract::DEFAULT_SWIPE_UP, "DEVICE_CONFIG_DEFAULT_SWIPE_UP"),
        (
            contract::DEFAULT_SWIPE_DOWN,
            "DEVICE_CONFIG_DEFAULT_SWIPE_DOWN",
        ),
    ] {
        assert_eq!(action.stored(), c_define(DEVICE_CONFIG_H, name), "{name}");
    }
}

#[test]
fn hall_effect_defaults_and_scale_match_the_firmware() {
    let d = |n: &str| c_define(HE_CONFIG_RECORD_H, n);
    let he = contract::HE_DEFAULTS;
    assert_eq!(he.actuation, d("HE_CONFIG_DEFAULT_ACTUATION"));
    assert_eq!(he.release_hyst, d("HE_CONFIG_DEFAULT_HYSTERESIS"));
    assert_eq!(he.top_reset, d("HE_CONFIG_DEFAULT_TOP_RESET"));
    assert_eq!(he.rt_press, d("HE_CONFIG_DEFAULT_RT_PRESS"));
    assert_eq!(he.rt_release, d("HE_CONFIG_DEFAULT_RT_RELEASE"));
    assert_eq!(he.bottom_dead_zone, d("HE_CONFIG_DEFAULT_BOTTOM_DZ"));
    // Rapid trigger and continuous both off: the mode is Off
    assert_has(
        HE_CONFIG_RECORD_H,
        "HE defaults",
        "#define HE_CONFIG_DEFAULT_RAPID_TRIGGER false",
    );
    assert_has(
        HE_CONFIG_RECORD_H,
        "HE defaults",
        "#define HE_CONFIG_DEFAULT_CONTINUOUS    false",
    );
    assert_eq!(he.rt_mode, HeRtMode::Off);
    assert!(!he.allow_below_noise_floor);
    assert_eq!(HeKeyConfig::default(), he);

    assert_eq!(contract::HE_PCT_FULL, c_define(HE_PARAMS_H, "HE_PCT_FULL"));
    // The pad reports its floors, so the app holds none of today's. The
    // lowest press point, the two added, is where the legacy floors had it:
    // the vectors in he.rs (he_effective, he_movement) use these values.
    assert_has(
        HE_BACKEND_C,
        "HE_NOISE_LIMITS",
        "HE_NOISE_LIMITS = {.min_movement = 12, .min_top_reset = 52}",
    );
    assert_eq!(12 + 52, 2 * contract::HE_LEGACY_NOISE_FLOOR);
    assert_eq!(c_define(HE_BACKEND_C, "HE_NEIGHBOUR_SHAKE"), 48);
}

#[test]
fn board_and_usb_ids_match_the_firmware() {
    assert_has(
        PROTOCOL_TX_C,
        "board profile",
        &format!("\"{}\"", contract::BOARD_PROFILE),
    );
    let field = |name: &str| -> u32 {
        let line = USB_DESCRIPTORS_C
            .lines()
            .map(str::trim)
            .find(|l| l.starts_with(name))
            .unwrap_or_else(|| panic!("usb_descriptors.c sets {name}"));
        c_int(line.split('=').nth(1).unwrap().split(',').next().unwrap())
    };
    assert_eq!(u32::from(usb::VID), field(".idVendor"));
    assert_eq!(u32::from(usb::PID), field(".idProduct"));
}

#[test]
fn partitions_match_the_table() {
    let row = |name: &str| -> (u32, u32) {
        let line = PARTITIONS_CSV
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .find(|l| l.split(',').next().map(str::trim) == Some(name))
            .unwrap_or_else(|| panic!("{name} not in partitions.csv"));
        let cols: Vec<_> = line.split(',').map(str::trim).collect();
        (c_int(cols[3]), c_int(cols[4]))
    };
    assert_eq!(row("ota_0").0, partitions::OTA_0);
    assert_eq!(row("ota_1").0, partitions::OTA_1);
    assert_eq!(
        row("otadata"),
        (partitions::OTADATA, partitions::OTADATA_SIZE)
    );
    assert_eq!(row("assets"), partitions::ASSETS);
    assert_eq!(row("user"), partitions::USER);
}

#[test]
fn diag_event_ids_match_the_firmware() {
    for (id, name) in [
        (diag::DIAG_EVENT_BOOT, "DIAG_EVENT_BOOT"),
        (diag::DIAG_EVENT_HID_MOUNTED, "DIAG_EVENT_HID_MOUNTED"),
        (diag::DIAG_EVENT_HID_UNMOUNTED, "DIAG_EVENT_HID_UNMOUNTED"),
        (diag::DIAG_EVENT_HID_SUSPENDED, "DIAG_EVENT_HID_SUSPENDED"),
        (diag::DIAG_EVENT_CDC_OPENED, "DIAG_EVENT_CDC_OPENED"),
        (diag::DIAG_EVENT_CDC_CLOSED, "DIAG_EVENT_CDC_CLOSED"),
        (
            diag::DIAG_EVENT_NVS_INIT_FAILED,
            "DIAG_EVENT_NVS_INIT_FAILED",
        ),
        (diag::DIAG_EVENT_NVS_ERASED, "DIAG_EVENT_NVS_ERASED"),
        (
            diag::DIAG_EVENT_LCD_INIT_FAILED,
            "DIAG_EVENT_LCD_INIT_FAILED",
        ),
        (diag::DIAG_EVENT_DECODE_FAILED, "DIAG_EVENT_DECODE_FAILED"),
        (
            diag::DIAG_EVENT_FRAME_TOO_LARGE,
            "DIAG_EVENT_FRAME_TOO_LARGE",
        ),
        (
            diag::DIAG_EVENT_CONFIG_REJECTED,
            "DIAG_EVENT_CONFIG_REJECTED",
        ),
        (
            diag::DIAG_EVENT_COUNTER_SYNC_REJECTED,
            "DIAG_EVENT_COUNTER_SYNC_REJECTED",
        ),
        (
            diag::DIAG_EVENT_LAYOUT_REJECTED,
            "DIAG_EVENT_LAYOUT_REJECTED",
        ),
        (
            diag::DIAG_EVENT_DEFERRED_WRITE_FLUSHED,
            "DIAG_EVENT_DEFERRED_WRITE_FLUSHED",
        ),
        (diag::DIAG_EVENT_DISPLAY_SLEEP, "DIAG_EVENT_DISPLAY_SLEEP"),
        (diag::DIAG_EVENT_DISPLAY_WAKE, "DIAG_EVENT_DISPLAY_WAKE"),
        (
            diag::DIAG_EVENT_LATENCY_OUTLIER,
            "DIAG_EVENT_LATENCY_OUTLIER",
        ),
        (
            diag::DIAG_EVENT_CDC_WRITE_DROPPED,
            "DIAG_EVENT_CDC_WRITE_DROPPED",
        ),
        (
            diag::DIAG_EVENT_BUFFER_OVERFLOW,
            "DIAG_EVENT_BUFFER_OVERFLOW",
        ),
        (
            diag::DIAG_EVENT_UNKNOWN_HOST_MSG,
            "DIAG_EVENT_UNKNOWN_HOST_MSG",
        ),
        (diag::DIAG_EVENT_DECODE_BYTES, "DIAG_EVENT_DECODE_BYTES"),
        (diag::DIAG_EVENT_MEMORY, "DIAG_EVENT_MEMORY"),
        (diag::DIAG_EVENT_UI_PERF, "DIAG_EVENT_UI_PERF"),
        (
            diag::DIAG_EVENT_BOOTLOADER_REFUSED,
            "DIAG_EVENT_BOOTLOADER_REFUSED",
        ),
    ] {
        assert_eq!(id, c_enum(DIAG_H, name), "{name}");
    }
}

#[test]
fn carrier_pins_match_the_board() {
    assert_eq!(
        board_test::CARRIER_KEY1_GPIO,
        c_define(BOARD_PINS_H, "BOARD_MX_KEY1_GPIO")
    );
    assert_eq!(
        board_test::CARRIER_KEY2_GPIO,
        c_define(BOARD_PINS_H, "BOARD_MX_KEY2_GPIO")
    );
    assert_eq!(
        board_test::CARRIER_KEY3_GPIO,
        c_define(BOARD_PINS_H, "BOARD_MX3_KEY3_GPIO")
    );
}

#[test]
fn result_animation_ids_match_the_firmware() {
    assert_eq!(result_anim::POP, c_enum(UI_ANIM_H, "UI_ANIM_POP"));
    assert_eq!(result_anim::DROP, c_enum(UI_ANIM_H, "UI_ANIM_DROP"));
    assert_eq!(result_anim::BURST, c_enum(UI_ANIM_H, "UI_ANIM_BURST"));
    assert_eq!(
        result_anim::BUILTINS.len() as u32,
        c_define(UI_ANIM_H, "UI_ANIM_BUILTIN_COUNT")
    );
    assert_eq!(
        result_anim::CUSTOM_BASE,
        c_define(UI_ANIM_H, "UI_ANIM_CUSTOM_BASE")
    );
    assert_eq!(
        result_anim::EASTER_EGG,
        c_define(UI_ANIM_H, "UI_ANIM_EASTER_EGG")
    );
}

#[test]
fn the_touch_alt_mask_key_matches_the_firmware() {
    // The pad taps F24 with Alt to stop Windows opening the menu bar, so no
    // swipe may use it
    assert_eq!(
        contract::ALT_MASK_KEY,
        c_define(TOUCH_RETRY_C, "HID_KEY_F24")
    );
    assert_eq!(
        contract::ALT_MASK_MODIFIER,
        c_define(TOUCH_RETRY_C, "HID_MOD_LEFT_ALT")
    );
}
