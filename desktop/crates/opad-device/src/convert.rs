//! The pad's messages as the model's types, and the model's as the pad's
//! messages. Defaults for what older firmware leaves out come from
//! `opad_model::pad_contract`, so a read then write puts back what the pad
//! reported.

use crate::{canonical_device_id, DeviceEvent};
use opad_model::board_test::{BoardTestReport, HeAdcChannel, HeAdcReport, HeAdcSpeed, InputModule};
use opad_model::pad_contract::{self as contract, HeWireFields};
use opad_model::{CounterState, DeviceConfig, DeviceInfo, HeKeyConfig, SwipeAction};
use opad_protocol::proto::{self, DeviceToHost};
use std::time::Instant;
use tokio::sync::broadcast;

/// Truncate to fit a nanopb fixed `char[max_size]` field (max_size - 1 bytes + NUL).
/// nanopb rejects the whole message if a string is too long, which would freeze the display.
pub(crate) fn fit_nanopb_string(s: &str, max_size: usize) -> String {
    let limit = max_size - 1;
    if s.len() <= limit {
        return s.to_string();
    }
    let mut end = limit;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// A Hall Effect key's settings as the pad reports them
fn he_key_from(k: &proto::HeKeySettings) -> HeKeyConfig {
    HeKeyConfig::from_wire(HeWireFields {
        actuation: k.actuation,
        release_hyst: k.release_hyst,
        top_reset: k.top_reset,
        rt_press: k.rt_press,
        rt_release: k.rt_release,
        bottom_dead_zone: k.bottom_dead_zone,
        rt_mode: k.rt_mode as u32,
        allow_below_noise_floor: k.allow_below_noise_floor,
    })
}

/// What a SetConfig carries for a Hall Effect key
fn he_key_to(k: &HeKeyConfig) -> proto::HeKeySettings {
    let f = k.to_wire();
    proto::HeKeySettings {
        actuation: f.actuation,
        release_hyst: f.release_hyst,
        top_reset: f.top_reset,
        rt_press: f.rt_press,
        rt_release: f.rt_release,
        bottom_dead_zone: f.bottom_dead_zone,
        rt_mode: f.rt_mode as i32,
        allow_below_noise_floor: f.allow_below_noise_floor,
    }
}

/// The config a HelloAck or ConfigAck reports. What older firmware leaves
/// out reads as the defaults `opad_model::pad_contract` names. The pad does
/// not store the tosu endpoint or the result animations, so they are the
/// defaults here; the daemon puts the PC's own back (runtime.rs
/// DeviceConnected).
pub(crate) fn device_config_from(c: &proto::ConfigPayload) -> DeviceConfig {
    DeviceConfig {
        key1_hid_usage: c.key1_hid_usage,
        key2_hid_usage: c.key2_hid_usage,
        debounce_us: c.debounce_us,
        brightness: c.brightness,
        display_sleep_seconds: c.display_sleep_seconds,
        gameplay_display_hz: c.gameplay_display_hz,
        tosu_endpoint: DeviceConfig::default().tosu_endpoint,
        key1_gpio: contract::key_gpio_from_wire(c.key1_gpio, contract::DEFAULT_KEY1_GPIO),
        key2_gpio: contract::key_gpio_from_wire(c.key2_gpio, contract::DEFAULT_KEY2_GPIO),
        swipe_left_action: SwipeAction::from_wire_or(
            c.swipe_left_action as u32,
            contract::DEFAULT_SWIPE_LEFT,
        ),
        swipe_right_action: SwipeAction::from_wire_or(
            c.swipe_right_action as u32,
            contract::DEFAULT_SWIPE_RIGHT,
        ),
        swipe_left_key: c.swipe_left_key,
        swipe_right_key: c.swipe_right_key,
        swipe_up_action: SwipeAction::from_wire_or(
            c.swipe_up_action as u32,
            contract::DEFAULT_SWIPE_UP,
        ),
        swipe_down_action: SwipeAction::from_wire_or(
            c.swipe_down_action as u32,
            contract::DEFAULT_SWIPE_DOWN,
        ),
        swipe_up_key: c.swipe_up_key,
        swipe_down_key: c.swipe_down_key,
        swipe_up_modifiers: c.swipe_up_modifiers,
        swipe_down_modifiers: c.swipe_down_modifiers,
        swipe_left_modifiers: c.swipe_left_modifiers,
        swipe_right_modifiers: c.swipe_right_modifiers,
        result_animations: Default::default(),
        key1_he: c.key1_he.as_ref().map(he_key_from),
        key2_he: c.key2_he.as_ref().map(he_key_from),
        key3_hid_usage: contract::key3_hid_usage_from_wire(c.key3_hid_usage),
        key3_he: c.key3_he.as_ref().map(he_key_from),
        game_keys: contract::game_keys_from_wire(c.game_keys),
    }
}

/// The ConfigPayload a SetConfig carries for `config`. A swipe action or
/// rapid trigger mode this app does not know (set by newer firmware) goes as
/// 0, "keep current", so saving never replaces it with this app's default.
/// Firmware without swipes or key 3 skips those fields.
pub(crate) fn config_payload(config: &DeviceConfig) -> proto::ConfigPayload {
    proto::ConfigPayload {
        key1_hid_usage: config.key1_hid_usage,
        key2_hid_usage: config.key2_hid_usage,
        debounce_us: config.debounce_us,
        brightness: config.brightness,
        display_sleep_seconds: config.display_sleep_seconds,
        gameplay_display_hz: config.gameplay_display_hz,
        #[allow(deprecated)]
        press_color_rgb: 0,
        key1_gpio: config.key1_gpio,
        key2_gpio: config.key2_gpio,
        swipe_left_action: config.swipe_left_action.to_wire() as i32,
        swipe_right_action: config.swipe_right_action.to_wire() as i32,
        swipe_left_key: config.swipe_left_key,
        swipe_right_key: config.swipe_right_key,
        swipe_up_action: config.swipe_up_action.to_wire() as i32,
        swipe_down_action: config.swipe_down_action.to_wire() as i32,
        swipe_up_key: config.swipe_up_key,
        swipe_down_key: config.swipe_down_key,
        swipe_up_modifiers: config.swipe_up_modifiers,
        swipe_down_modifiers: config.swipe_down_modifiers,
        swipe_left_modifiers: config.swipe_left_modifiers,
        swipe_right_modifiers: config.swipe_right_modifiers,
        key1_he: config.key1_he.as_ref().map(he_key_to),
        key2_he: config.key2_he.as_ref().map(he_key_to),
        key3_hid_usage: Some(config.key3_hid_usage),
        key3_he: config.key3_he.as_ref().map(he_key_to),
        game_keys: Some(config.game_keys),
    }
}

fn input_module_from(m: i32) -> InputModule {
    match proto::InputModule::try_from(m) {
        Ok(proto::InputModule::None) => InputModule::None,
        // The modules made before V3: the pad reads no keys from them
        Ok(proto::InputModule::Mx | proto::InputModule::HallEffect) => InputModule::Prototype,
        Ok(proto::InputModule::HallEffectV3) => InputModule::HallEffectV3,
        Ok(proto::InputModule::MxV3) => InputModule::MxV3,
        // 0: firmware that predates the field
        Ok(proto::InputModule::Unknown) => InputModule::Unknown,
        // Newer than this app (D7-I5)
        Err(_) => InputModule::Other(m as u32),
    }
}

fn board_test_report_from(r: &proto::BoardTestResult) -> BoardTestReport {
    // -1 is "not measured" on the wire
    let mv = |v: i32| u32::try_from(v).ok();
    BoardTestReport {
        ran: r.ran,
        message: r.message.clone(),
        boot_module: input_module_from(r.boot_module),
        module: input_module_from(r.module),
        id_mv: mv(r.id_mv),
        id_loaded_mv: mv(r.id_loaded_mv),
        key1_gpio: r.key1_gpio,
        key2_gpio: r.key2_gpio,
        keys_enabled: r.keys_enabled,
        tested_gpios: r.tested_gpios,
        high_with_pullup: r.high_with_pullup,
        high_with_pulldown: r.high_with_pulldown,
        cable_reversed: r.cable_reversed,
        he_adc: r.he_adc.as_ref().map(he_adc_report_from),
    }
}

fn he_adc_report_from(a: &proto::HeAdcTest) -> HeAdcReport {
    // -1 is "not read" on the wire
    let status = |v: i32| u8::try_from(v).ok();
    HeAdcReport {
        ran: a.ran,
        message: a.message.clone(),
        sclk_hz: a.sclk_hz,
        status_after_reset: status(a.status_after_reset),
        status_after_clear: status(a.status_after_clear),
        walk_writes: a.walk_writes,
        walk_mismatches: a.walk_mismatches,
        walk_wrong_bits: a.walk_wrong_bits as u8,
        cal_done: a.cal_done,
        status_end: status(a.status_end),
        speeds: a
            .speeds
            .iter()
            .map(|s| HeAdcSpeed {
                sclk_hz: s.sclk_hz,
                frames: s.frames,
                errors: s.errors,
            })
            .collect(),
        channels: a
            .channels
            .iter()
            .map(|c| HeAdcChannel {
                ain: c.ain,
                samples: c.samples,
                min: c.min,
                max: c.max,
                mean_x16: c.mean_x16,
                noise_x100: c.noise_x100,
            })
            .collect(),
    }
}

pub(crate) fn handle_device_message(msg: &DeviceToHost, tx: &broadcast::Sender<DeviceEvent>) {
    if let Some(payload) = &msg.payload {
        match payload {
            proto::device_to_host::Payload::HelloAck(ack) => {
                let info = DeviceInfo {
                    // 0 from firmware predating key 3
                    key_count: ack.key_count.max(2),
                    device_id: canonical_device_id(&ack.device_id),
                    board_profile: ack.board_profile.clone(),
                    firmware_version: ack.firmware_version.clone(),
                    protocol_version: ack.protocol_version,
                    // Empty on firmware predating §U-3a; `None` says "unknown"
                    // rather than inventing a slot name for it
                    running_partition: (!ack.running_partition.is_empty())
                        .then(|| ack.running_partition.clone()),
                    he_input: ack.he_input,
                    he_calibration: ack.he_calibration,
                    // Unknown (0) from firmware predating it
                    input_module: input_module_from(ack.input_module),
                };
                // Ownership first, then counters: the connect handler decides
                // between known pad, new pad, replacement and takeover from
                // all three, so every one must already be this pad's rather
                // than the last pad's (R3, §W3-3).
                let _ = tx.send(DeviceEvent::Ownership {
                    owner_id: ack.owner_id.clone(),
                });
                let _ = tx.send(DeviceEvent::Counters(CounterState {
                    device_id: canonical_device_id(&ack.device_id),
                    counter_generation: ack.counter_generation,
                    lifetime_key1: ack.lifetime_key1,
                    lifetime_key2: ack.lifetime_key2,
                    map_key1: 0,
                    map_key2: 0,
                }));
                let _ = tx.send(DeviceEvent::KeyPressTimes(ack.key_press_times));
                let cfg_opt = ack.current_config.as_ref().map(device_config_from);
                let _ = tx.send(DeviceEvent::Connected(info, cfg_opt));
            }
            proto::device_to_host::Payload::Status(st) => {
                let _ = tx.send(DeviceEvent::StatusUpdate(*st));
                let _ = tx.send(DeviceEvent::Counters(CounterState {
                    device_id: "".to_string(),
                    counter_generation: 0,
                    lifetime_key1: st.lifetime_key1,
                    lifetime_key2: st.lifetime_key2,
                    map_key1: st.map_key1,
                    map_key2: st.map_key2,
                }));
            }
            proto::device_to_host::Payload::CounterSyncResp(resp) => {
                let st_opt = resp.synchronized_state.as_ref().map(|st| CounterState {
                    device_id: canonical_device_id(&st.device_id),
                    counter_generation: st.counter_generation,
                    lifetime_key1: st.lifetime_key1,
                    lifetime_key2: st.lifetime_key2,
                    map_key1: 0,
                    map_key2: 0,
                });
                let _ = tx.send(DeviceEvent::CounterSyncResult {
                    seq: msg.sequence_number,
                    success: resp.success,
                    message: resp.message.clone(),
                    state: st_opt.clone(),
                });
                if let Some(st) = st_opt {
                    let _ = tx.send(DeviceEvent::Counters(st));
                }
            }
            proto::device_to_host::Payload::ConfigAck(ack) => {
                let cfg_opt = ack.current_config.as_ref().map(device_config_from);
                let _ = tx.send(DeviceEvent::ConfigAck {
                    seq: msg.sequence_number,
                    success: ack.success,
                    message: ack.message.clone(),
                    current_config: cfg_opt,
                });
            }
            proto::device_to_host::Payload::LogBatch(batch) => {
                let _ = tx.send(DeviceEvent::LogBatch(batch.clone()));
            }
            proto::device_to_host::Payload::LayoutAck(ack) => {
                let _ = tx.send(DeviceEvent::LayoutAck {
                    screen: ack.screen.min(u8::MAX as u32) as u8,
                    success: ack.success,
                    message: ack.message.clone(),
                });
            }
            proto::device_to_host::Payload::DetectPinResp(resp) => {
                let _ = tx.send(DeviceEvent::PinDetected {
                    key_id: resp.key_id,
                    gpio: resp.gpio,
                    success: resp.success,
                });
            }
            proto::device_to_host::Payload::BoardTest(r) => {
                let _ = tx.send(DeviceEvent::BoardTest(board_test_report_from(r)));
            }
            proto::device_to_host::Payload::KeyPresses(batch) => {
                let _ = tx.send(DeviceEvent::KeyPresses {
                    now_us: batch.now_us,
                    presses: batch
                        .presses
                        .iter()
                        // The pad sends game keys only (ConfigPayload.game_keys)
                        .filter(|p| (1..=3).contains(&p.key))
                        .map(|p| (p.key as u8, p.t_us))
                        .collect(),
                    dropped: batch.dropped,
                    received: Instant::now(),
                });
            }
            // The reader keeps live samples for he_live_poll before this point
            proto::device_to_host::Payload::HeLiveSample(_) => {}
            proto::device_to_host::Payload::OtaStatus(st) => {
                let _ = tx.send(DeviceEvent::OtaStatus(st.clone()));
            }
            proto::device_to_host::Payload::HeCalibrationProgress(prog) => {
                let _ = tx.send(DeviceEvent::HeCalibrationProgress(prog.clone()));
            }
            proto::device_to_host::Payload::ClaimOwnershipAck(ack) => {
                let _ = tx.send(DeviceEvent::ClaimOwnershipAck {
                    seq: msg.sequence_number,
                    success: ack.success,
                    message: ack.message.clone(),
                });
            }
        }
    }
}

pub(crate) fn he_live_sample_from(s: &proto::HeLiveSample) -> opad_model::HeLiveSample {
    opad_model::HeLiveSample {
        key1_raw: s.key1_raw,
        key2_raw: s.key2_raw,
        key3_raw: s.key3_raw,
        key1_down: s.key1_down,
        key2_down: s.key2_down,
        key3_down: s.key3_down,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hello_message;
    use opad_protocol::proto::host_to_device;

    /// R3, and §W3-3 which inherits it: the connect handler decides known pad
    /// vs new pad vs replacement vs takeover, so the owner and the counters
    /// must both already be *this* pad's when `Connected` arrives.
    #[test]
    fn hello_ack_emits_ownership_and_counters_before_connected() {
        let (tx, mut rx) = tokio::sync::broadcast::channel(8);
        let msg = proto::DeviceToHost {
            sequence_number: 1,
            payload: Some(proto::device_to_host::Payload::HelloAck(proto::HelloAck {
                protocol_version: 1,
                device_id: "OPAD-NEW".to_string(),
                counter_generation: 1,
                lifetime_key1: 3,
                lifetime_key2: 4,
                owner_id: vec![7u8; 16],
                ..Default::default()
            })),
        };
        handle_device_message(&msg, &tx);
        assert!(
            matches!(rx.try_recv(), Ok(DeviceEvent::Ownership { owner_id }) if owner_id == vec![7u8; 16])
        );
        assert!(matches!(rx.try_recv(), Ok(DeviceEvent::Counters(c)) if c.device_id == "OPAD-NEW"));
        // Firmware predating key press times leaves the field false
        assert!(matches!(
            rx.try_recv(),
            Ok(DeviceEvent::KeyPressTimes(false))
        ));
        assert!(matches!(rx.try_recv(), Ok(DeviceEvent::Connected(..))));
    }

    /// Issue #2: a KeyPressBatch arrives as pad-timed presses, with anything
    /// that is not key 1, 2 or 3 (Hall Effect V3) left out
    #[test]
    fn key_press_batches_become_pad_presses() {
        let (tx, mut rx) = tokio::sync::broadcast::channel(8);
        let press = |key, t_us| proto::KeyPress { key, t_us };
        let msg = proto::DeviceToHost {
            sequence_number: 2,
            payload: Some(proto::device_to_host::Payload::KeyPresses(
                proto::KeyPressBatch {
                    now_us: 5_000,
                    presses: vec![
                        press(1, 1_000),
                        press(4, 1_200),
                        press(3, 1_500),
                        press(2, 2_000),
                    ],
                    dropped: 1,
                },
            )),
        };
        handle_device_message(&msg, &tx);
        match rx.try_recv() {
            Ok(DeviceEvent::KeyPresses {
                now_us,
                presses,
                dropped,
                ..
            }) => {
                assert_eq!(now_us, 5_000);
                assert_eq!(presses, vec![(1, 1_000), (3, 1_500), (2, 2_000)]);
                assert_eq!(dropped, 1);
            }
            other => panic!("{other:?}"),
        }
    }

    /// Firmware that predates §W3-2 sends no owner at all. The event must still
    /// be emitted, carrying nothing, so the previous pad's owner can never be
    /// left standing for this one to be judged against.
    #[test]
    fn a_hello_ack_with_no_owner_still_reports_ownership() {
        let (tx, mut rx) = tokio::sync::broadcast::channel(8);
        let msg = proto::DeviceToHost {
            sequence_number: 1,
            payload: Some(proto::device_to_host::Payload::HelloAck(proto::HelloAck {
                protocol_version: 1,
                device_id: "OPAD-OLD".to_string(),
                ..Default::default()
            })),
        };
        handle_device_message(&msg, &tx);
        assert!(
            matches!(rx.try_recv(), Ok(DeviceEvent::Ownership { owner_id }) if owner_id.is_empty())
        );
    }

    /// F5-08: a pad that answers ClaimOwnership says whether the owner stuck.
    /// Every Hello asks for the answer; firmware predating it never sends one.
    #[test]
    fn a_claim_ownership_ack_reports_whether_the_owner_stuck() {
        match hello_message().payload {
            Some(host_to_device::Payload::Hello(hello)) => assert!(hello.claim_ownership_ack),
            _ => panic!("not a Hello"),
        }
        let (tx, mut rx) = tokio::sync::broadcast::channel(8);
        let msg = proto::DeviceToHost {
            sequence_number: 9,
            payload: Some(proto::device_to_host::Payload::ClaimOwnershipAck(
                proto::ClaimOwnershipAck {
                    success: false,
                    message: "Could not save the owner".to_string(),
                },
            )),
        };
        handle_device_message(&msg, &tx);
        assert!(matches!(
            rx.try_recv(),
            Ok(DeviceEvent::ClaimOwnershipAck { seq: 9, success: false, message })
                if message == "Could not save the owner"
        ));
    }

    #[test]
    fn reported_configs_map_pin_zero_to_the_default_pins() {
        let mut c = proto::ConfigPayload {
            key1_hid_usage: 0x1D,
            key2_hid_usage: 0x1B,
            debounce_us: 5000,
            brightness: 80,
            display_sleep_seconds: 600,
            gameplay_display_hz: 10,
            ..Default::default()
        };
        let cfg = device_config_from(&c);
        assert_eq!(
            (cfg.key1_gpio, cfg.key2_gpio),
            (opad_model::DEFAULT_KEY1_GPIO, opad_model::DEFAULT_KEY2_GPIO)
        );
        assert_eq!(cfg.tosu_endpoint, DeviceConfig::default().tosu_endpoint);
        assert_eq!((cfg.key1_hid_usage, cfg.brightness), (0x1D, 80));

        c.key1_gpio = 4;
        c.key2_gpio = 5;
        let cfg = device_config_from(&c);
        assert_eq!((cfg.key1_gpio, cfg.key2_gpio), (4, 5));

        // Firmware without swipes reports 0: the defaults
        assert_eq!(
            (cfg.swipe_left_action, cfg.swipe_right_action),
            (SwipeAction::PrevTrack, SwipeAction::NextTrack)
        );
        c.swipe_left_action = SwipeAction::Key.to_wire() as i32;
        c.swipe_left_key = 0x3B;
        c.swipe_right_action = SwipeAction::None.to_wire() as i32;
        let cfg = device_config_from(&c);
        assert_eq!(
            (
                cfg.swipe_left_action,
                cfg.swipe_left_key,
                cfg.swipe_right_action
            ),
            (SwipeAction::Key, 0x3B, SwipeAction::None)
        );
        assert_eq!(
            (cfg.swipe_up_action, cfg.swipe_down_action),
            (SwipeAction::VolumeUp, SwipeAction::VolumeDown)
        );
        c.swipe_up_action = SwipeAction::VolumeDown.to_wire() as i32;
        c.swipe_down_action = SwipeAction::Mute.to_wire() as i32;
        let cfg = device_config_from(&c);
        assert_eq!(
            (cfg.swipe_up_action, cfg.swipe_down_action),
            (SwipeAction::VolumeDown, SwipeAction::Mute)
        );
    }

    #[test]
    fn a_setting_from_newer_firmware_is_kept_not_replaced_by_a_default() {
        // The pad reports a swipe action and a rapid trigger mode that this
        // app has no name for
        let mut c = proto::ConfigPayload {
            swipe_up_action: 9,
            swipe_up_key: 0x3A,
            swipe_up_modifiers: 0x01,
            swipe_down_action: SwipeAction::Mute.to_wire() as i32,
            key1_he: Some(proto::HeKeySettings {
                actuation: 500,
                rt_mode: 4,
                ..Default::default()
            }),
            ..Default::default()
        };
        c.key1_hid_usage = 0x1D;
        let cfg = device_config_from(&c);
        assert_eq!(cfg.swipe_up_action, SwipeAction::Unknown(9));
        assert_eq!(
            cfg.key1_he.unwrap().rt_mode,
            opad_model::HeRtMode::Unknown(4)
        );

        // Saving anything sends them back as "keep current", with the key
        // and modifiers the pad reported, and the rest as it is
        let sent = crate::config_payload(&cfg);
        assert_eq!(sent.swipe_up_action, 0);
        assert_eq!((sent.swipe_up_key, sent.swipe_up_modifiers), (0x3A, 0x01));
        assert_eq!(sent.key1_he.unwrap().rt_mode, 0);
        assert_eq!(sent.swipe_down_action, SwipeAction::Mute.to_wire() as i32);

        // Until the person picks something else for it
        let mut changed = cfg.clone();
        changed.swipe_up_action = SwipeAction::VolumeUp;
        assert_eq!(
            crate::config_payload(&changed).swipe_up_action,
            SwipeAction::VolumeUp.to_wire() as i32
        );
    }

    #[test]
    fn test_bottom_dead_zone_zero_can_be_set_and_decoded() {
        let mut c = proto::ConfigPayload {
            key1_he: Some(proto::HeKeySettings {
                actuation: 500,
                release_hyst: 100,
                top_reset: 100,
                rt_press: 150,
                rt_release: 150,
                bottom_dead_zone: Some(0),
                rt_mode: 1,
                allow_below_noise_floor: None,
            }),
            ..Default::default()
        };
        let cfg = device_config_from(&c);
        let k1 = cfg.key1_he.expect("key1_he present");
        assert_eq!(k1.bottom_dead_zone, 0);

        // When bottom_dead_zone is None, defaults to 0
        c.key1_he = Some(proto::HeKeySettings {
            actuation: 500,
            release_hyst: 100,
            top_reset: 100,
            rt_press: 150,
            rt_release: 150,
            bottom_dead_zone: None,
            rt_mode: 1,
            allow_below_noise_floor: None,
        });
        let cfg = device_config_from(&c);
        assert_eq!(cfg.key1_he.unwrap().bottom_dead_zone, 0);

        // Explicit non-zero also round-trips
        c.key1_he = Some(proto::HeKeySettings {
            actuation: 500,
            release_hyst: 100,
            top_reset: 100,
            rt_press: 150,
            rt_release: 150,
            bottom_dead_zone: Some(150),
            rt_mode: 1,
            allow_below_noise_floor: None,
        });
        let cfg = device_config_from(&c);
        assert_eq!(cfg.key1_he.unwrap().bottom_dead_zone, 150);

        // Protobuf wire round-trip with prost
        use opad_protocol::prost::Message;
        let original = proto::HeKeySettings {
            actuation: 500,
            release_hyst: 100,
            top_reset: 100,
            rt_press: 150,
            rt_release: 150,
            bottom_dead_zone: Some(0),
            rt_mode: 1,
            allow_below_noise_floor: None,
        };
        let mut buf = Vec::new();
        original.encode(&mut buf).unwrap();
        let decoded = proto::HeKeySettings::decode(&buf[..]).unwrap();
        assert_eq!(decoded.bottom_dead_zone, Some(0));
    }

    /// What a pad reports comes back unchanged when the app saves it: every
    /// field set to something other than its default, including a swipe
    /// action and a rapid trigger mode this app does not know (those go back
    /// as 0, "keep current")
    #[test]
    fn pad_config_survives_read_then_write() {
        let he = |n: u32, rt_mode: i32| proto::HeKeySettings {
            actuation: 400 + n,
            release_hyst: 50 + n,
            top_reset: 60 + n,
            rt_press: 70 + n,
            rt_release: 80 + n,
            bottom_dead_zone: Some(5 + n),
            rt_mode,
            allow_below_noise_floor: Some(true),
        };
        let reported = proto::ConfigPayload {
            key1_hid_usage: 0x04,
            key2_hid_usage: 0x05,
            debounce_us: 1500,
            brightness: 40,
            display_sleep_seconds: 30,
            gameplay_display_hz: 20,
            #[allow(deprecated)]
            press_color_rgb: 0,
            key1_gpio: 2,
            key2_gpio: 4,
            swipe_left_action: SwipeAction::Key.stored() as i32,
            swipe_right_action: SwipeAction::Mute.stored() as i32,
            swipe_left_key: 0x3A,
            swipe_right_key: 0x3B,
            swipe_up_action: 99,
            swipe_down_action: SwipeAction::PlayPause.stored() as i32,
            swipe_up_key: 0x3C,
            swipe_down_key: 0x3D,
            swipe_up_modifiers: 0x01,
            swipe_down_modifiers: 0x02,
            swipe_left_modifiers: 0x04,
            swipe_right_modifiers: 0x08,
            key1_he: Some(he(1, proto::HeRtMode::Normal as i32)),
            key2_he: Some(he(2, proto::HeRtMode::Continuous as i32)),
            key3_hid_usage: Some(0x07),
            key3_he: Some(he(3, 42)),
            game_keys: Some(0b101),
        };
        let written = crate::config_payload(&device_config_from(&reported));
        let expected = proto::ConfigPayload {
            swipe_up_action: 0,
            key3_he: Some(he(3, 0)),
            ..reported
        };
        assert_eq!(written, expected);
    }

    /// The model's wire numbers are opad.proto's
    #[test]
    fn model_enums_match_the_proto() {
        use opad_model::{HeCalError as E, HeCalStage as S, HeRtMode as R};
        use proto::{HeCalError as PE, HeCalStage as PS, HeRtMode as PR, SwipeAction as PA};
        for (model, wire) in [
            (SwipeAction::None, PA::None),
            (SwipeAction::PrevTrack, PA::PrevTrack),
            (SwipeAction::NextTrack, PA::NextTrack),
            (SwipeAction::PlayPause, PA::PlayPause),
            (SwipeAction::Mute, PA::Mute),
            (SwipeAction::Key, PA::Key),
            (SwipeAction::VolumeUp, PA::VolumeUp),
            (SwipeAction::VolumeDown, PA::VolumeDown),
        ] {
            assert_eq!(model.to_wire(), wire as u32, "{model:?}");
            assert_eq!(SwipeAction::from_wire(wire as u32), Some(model));
        }
        for (model, wire) in [
            (R::Off, PR::Off),
            (R::Normal, PR::Normal),
            (R::Continuous, PR::Continuous),
        ] {
            assert_eq!(model.to_wire(), wire as u32, "{model:?}");
        }
        for (model, wire) in [
            (S::None, PS::None),
            (S::Rest, PS::Rest),
            (S::Key1, PS::Key1),
            (S::Key2, PS::Key2),
            (S::Success, PS::Success),
            (S::Failed, PS::Failed),
            (S::Key3, PS::Key3),
        ] {
            assert_eq!(S::from_wire(wire as u32), model, "{wire:?}");
        }
        for (model, wire) in [
            (E::None, PE::None),
            (E::RestNotStill, PE::RestNotStill),
            (E::RestOutOfRange, PE::RestOutOfRange),
            (E::RestPressed, PE::RestPressed),
            (E::SignalNotRising, PE::SignalNotRising),
            (E::SpanTooSmall, PE::SpanTooSmall),
            (E::PeaksInconsistent, PE::PeaksInconsistent),
            (E::TooFewPeaks, PE::TooFewPeaks),
            (E::TooManyPeaks, PE::TooManyPeaks),
            (E::Timeout, PE::Timeout),
        ] {
            assert_eq!(E::from_wire(wire as u32), model, "{wire:?}");
        }
    }

    #[test]
    fn test_fit_nanopb_string() {
        assert_eq!(fit_nanopb_string("Lunatic", 32), "Lunatic");
        assert_eq!(fit_nanopb_string(&"a".repeat(100), 64).len(), 63);
        // Never splits a multi-byte UTF-8 character
        let jp = "灰".repeat(30); // 3 bytes each
        let fitted = fit_nanopb_string(&jp, 64);
        assert!(fitted.len() <= 63 && fitted.chars().all(|c| c == '灰'));
    }
}
