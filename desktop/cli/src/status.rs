use crate::output::{emit, json_mode, not_ok, unwrapped};
use anyhow::Result;
use opad_ipc::{send_request, IpcRequest, IpcResponse, IpcStream};

/// `opadctl status`
pub(crate) async fn status(conn: &mut IpcStream) -> Result<()> {
    let resp = send_request(conn, &IpcRequest::GetStatus).await?;
    if !matches!(resp, IpcResponse::Status { .. }) {
        return Err(not_ok(conn, resp).await);
    }
    if json_mode() {
        emit(unwrapped(&resp));
        return Ok(());
    }
    print!("{}", format_status(resp));
    Ok(())
}

/// The lines `opadctl status` prints for a status reply; nothing for any other
fn format_status(resp: IpcResponse) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    if let IpcResponse::Status {
        mode,
        device_connected,
        device_info,
        counters,
        counters_source,
        config,
        last_sync_time,
        last_sync_error,
        storage_error,
        tosu_connected,
        tosu_offsets_missing,
        latency,
        pending_replacement,
        incompatible,
        last_backup,
        pending_takeover,
        he_calibration,
        key3,
        ..
    } = resp
    {
        let _ = writeln!(out, "=== OPad Status ===");
        let _ = writeln!(out, "Daemon Mode:      {:?}", mode);
        let _ = writeln!(
            out,
            "ESP32 Device:     {}",
            if device_connected {
                "Connected"
            } else {
                "Disconnected"
            }
        );
        let _ = writeln!(out, "Counters Source:  {:?}", counters_source);
        if let Some(info) = &device_info {
            let _ = writeln!(out, "Device ID:        {}", info.device_id);
            let _ = writeln!(out, "Board Profile:    {}", info.board_profile);
            let _ = writeln!(out, "Firmware Version: {}", info.firmware_version);
            // §U-3a. Old firmware does not report it at all, and that
            // is worth seeing: it means the pad is still on the
            // single-app table and needs a serial reflash.
            let _ = writeln!(
                out,
                "Running Slot:     {}",
                info.running_partition
                    .as_deref()
                    .unwrap_or("unknown (firmware predates the OTA layout)")
            );
            // HE lines only for a pad running an HE module; an MX
            // pad's firmware is merely able to (he_input)
            if info.he_calibration {
                let _ = writeln!(out, "Input Module:     Hall Effect");
            }
        }
        let he_active = device_info.as_ref().is_some_and(|i| i.he_calibration);
        if let Some(cal) = he_calibration.as_ref().filter(|_| he_active) {
            let yes = |b: bool| if b { "yes" } else { "no" };
            if key3.is_some() {
                let _ = writeln!(
                    out,
                    "HE Calibrated:    K1: {}, K2: {}, K3: {}",
                    yes(cal.key1_calibrated),
                    yes(cal.key2_calibrated),
                    yes(cal.key3_calibrated)
                );
            } else {
                let _ = writeln!(
                    out,
                    "HE Calibrated:    K1: {}, K2: {}",
                    yes(cal.key1_calibrated),
                    yes(cal.key2_calibrated)
                );
            }
            // Raw counts; firmware that predates the floors reports none
            if cal.noise_floor_rest > 0 && cal.noise_floor_movement > 0 {
                let _ = write!(
                    out,
                    "HE Noise Floors:  {} at rest, {} of movement",
                    cal.noise_floor_rest, cal.noise_floor_movement
                );
                if cal.neighbour_shake > 0 {
                    let _ = write!(out, "; another key's press moves {}", cal.neighbour_shake);
                }
                let _ = writeln!(out, " (raw counts)");
            }
            // Firmware that predates the health counters sends none
            if let Some(h) = &cal.health {
                let problems = h.problems();
                let _ = writeln!(
                    out,
                    "HE Readings:      {}",
                    if problems.is_empty() { "OK" } else { "PROBLEM" }
                );
                for p in &problems {
                    let _ = writeln!(out, "                  - {p}");
                }
                let _ = writeln!(
                    out,
                    "                  {} taken, {} damaged, {} key faults, {} stalls, {} restarts, longest gap {} us ({} over 5 ms)",
                    h.frames,
                    h.crc_errors + h.spi_errors,
                    h.key_faults,
                    h.stalls,
                    h.restarts,
                    h.max_gap_us,
                    h.long_gaps
                );
                if h.mirrored_keys != 0 {
                    let _ = writeln!(
                        out,
                        "HE Magnet:        {} reversed (readings mirrored by the pad)",
                        h.mirrored()
                    );
                }
            }
        }
        let _ = writeln!(
            out,
            "Key 1 (K1):       {} (Total: {} presses)",
            config.key1_char(),
            counters.lifetime_key1
        );
        let _ = writeln!(
            out,
            "Key 2 (K2):       {} (Total: {} presses)",
            config.key2_char(),
            counters.lifetime_key2
        );
        if let Some(k3) = key3 {
            let _ = writeln!(
                out,
                "Key 3 (K3):       {} (Total: {} presses)",
                config.key3_char(),
                k3.lifetime
            );
            let _ = writeln!(
                out,
                "Game Keys:        {}",
                opad_model::game_keys_names(config.game_keys)
            );
        }
        // The game keys' presses (keys 1 and 2 unless others are picked)
        let total: u64 = [
            counters.lifetime_key1,
            counters.lifetime_key2,
            key3.map_or(0, |k| k.lifetime),
        ]
        .iter()
        .enumerate()
        .filter(|(k, _)| config.is_game_key(*k as u8 + 1))
        .map(|(_, v)| v)
        .sum();
        let _ = writeln!(out, "Total Presses:    {}", total);
        let _ = writeln!(out, "Generation:       {}", counters.counter_generation);
        let _ = writeln!(
            out,
            "Last Sync:        {}",
            last_sync_time.as_deref().unwrap_or("Never")
        );
        // Written automatically 20 s after a session settles into
        // IDLE; see docs/recovery.md §5.
        let _ = writeln!(
            out,
            "Last Backup:      {}",
            last_backup.as_deref().unwrap_or("Never")
        );
        if let Some(err) = last_sync_error {
            let _ = writeln!(out, "Last Sync Error:  ⚠ {}", err);
        }
        if let Some(err) = storage_error {
            let _ = writeln!(out, "Database Error:   ⚠ {}", err);
        }
        // §W3-3. Without this the CLI shows a connected pad that
        // simply never syncs, with nothing saying why — the prompt
        // used to exist only in the GUI, so a headless install had no
        // way to even see that a pad belonged to someone else.
        if let Some(t) = &pending_takeover {
            let _ = writeln!(
                out,
                "Ownership:        ⚠ This pad belongs to another OPad install. \
                 Counter sync is paused until you decide."
            );
            let _ = writeln!(
                out,
                "                    pad: {} / {}   this PC: {} / {}",
                t.device_key1, t.device_key2, t.pc_key1, t.pc_key2
            );
            let _ = writeln!(
                out,
                "                    Take it over or leave it alone in the app; \
                 see docs/recovery.md §7 to unbind it entirely."
            );
        }
        if let Some(old_id) = pending_replacement {
            let _ = writeln!(
                out,
                "Replacement:      ⚠ New pad detected (previous: {}). Run GUI to restore or adopt.",
                old_id
            );
        }
        if let Some(incompat) = incompatible {
            let ours = opad_protocol::DEVICE_PROTOCOL_VERSION;
            let fix = if incompat.protocol_version > ours {
                "Update OPad (`opadctl update install app`)."
            } else {
                "Update the pad's firmware (`opadctl update install firmware`)."
            };
            let _ = writeln!(
                out,
                "Incompatible:     ⚠ The pad (firmware {}) speaks protocol {}, this app {}. It works as a keyboard and nothing else until then. {}",
                incompat.firmware_version, incompat.protocol_version, ours, fix
            );
        }
        let _ = match tosu_offsets_missing.filter(|_| tosu_connected) {
            Some(version) => writeln!(
                out,
                "tosu (osu!):      ⚠ Active, but it cannot read osu! {version} yet: it has no offsets for that version. OPad is getting them and restarts tosu when it has them (`opadctl logs`)."
            ),
            None => writeln!(
                out,
                "tosu (osu!):      {}",
                if tosu_connected { "Active" } else { "Offline" }
            ),
        };
        if let Some(l) = latency {
            let _ = writeln!(
                out,
                "Key Latency:      p50 {}µs, p99.9 {}µs, max {}µs ({} samples)",
                l.p50_us, l.p999_us, l.max_us, l.samples
            );
        }
        let _ = writeln!(
            out,
            "Key Pins:         K1 GPIO{}, K2 GPIO{}",
            config.key1_gpio, config.key2_gpio
        );
        let _ = writeln!(out, "Debounce Lockout: {} µs", config.debounce_us);
        use opad_model::swipe::SwipeDir;
        let _ = writeln!(
            out,
            "Swipes:           up {}, down {}, left {}, right {}",
            config.swipe(SwipeDir::Up).describe(),
            config.swipe(SwipeDir::Down).describe(),
            config.swipe(SwipeDir::Left).describe(),
            config.swipe(SwipeDir::Right).describe()
        );
        let _ = writeln!(out, "Brightness:       {}%", config.brightness);
        let _ = writeln!(out, "Sleep Timeout:    {}s", config.display_sleep_seconds);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use opad_model::{CounterState, DeviceConfig, DeviceInfo, HeCalibrationStatus, Key3Counters};

    /// A connected pad with 42 and 99 presses; `he` makes it a Hall Effect V3
    fn status(he: bool) -> IpcResponse {
        IpcResponse::Status {
            mode: opad_model::RuntimeMode::Idle,
            device_connected: true,
            device_info: Some(DeviceInfo {
                key_count: if he { 3 } else { 2 },
                input_module: Default::default(),
                device_id: "OPAD-TEST".to_string(),
                board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
                firmware_version: "1.0.0".to_string(),
                protocol_version: opad_protocol::DEVICE_PROTOCOL_VERSION,
                running_partition: None,
                he_input: he,
                he_calibration: he,
            }),
            counters: CounterState {
                device_id: "OPAD-TEST".to_string(),
                counter_generation: 3,
                lifetime_key1: 42,
                lifetime_key2: 99,
                map_key1: 0,
                map_key2: 0,
            },
            counters_source: opad_model::CounterSource::Device,
            pc_counters: None,
            esp_counters: None,
            config: DeviceConfig::default(),
            last_sync_time: None,
            last_sync_error: None,
            storage_error: None,
            tosu_connected: false,
            tosu_offsets_missing: None,
            latency: None,
            pending_replacement: None,
            pending_takeover: None,
            incompatible: None,
            last_backup: None,
            foreign_pad: false,
            he_calibration: he.then(|| HeCalibrationStatus {
                key1_calibrated: true,
                ..Default::default()
            }),
            key3: he.then_some(Key3Counters {
                lifetime: 7,
                map: 0,
            }),
        }
    }

    #[test]
    fn status_prints_a_two_key_pad_without_key_3_or_hall_effect_lines() {
        let out = format_status(status(false));
        assert!(out.starts_with("=== OPad Status ===\n"), "{out}");
        assert!(out.contains("ESP32 Device:     Connected\n"), "{out}");
        assert!(
            out.contains("Running Slot:     unknown (firmware predates the OTA layout)\n"),
            "{out}"
        );
        assert!(
            out.contains("Key 1 (K1):       Z (Total: 42 presses)\n"),
            "{out}"
        );
        assert!(
            out.contains("Key 2 (K2):       X (Total: 99 presses)\n"),
            "{out}"
        );
        assert!(out.contains("Total Presses:    141\n"), "{out}");
        assert!(out.contains("Last Sync:        Never\n"), "{out}");
        assert!(out.contains("tosu (osu!):      Offline\n"), "{out}");
        assert!(out.ends_with("Sleep Timeout:    600s\n"), "{out}");
        for absent in ["Key 3", "Game Keys", "Input Module", "HE Calibrated", "⚠"] {
            assert!(!out.contains(absent), "{absent} shows: {out}");
        }
    }

    #[test]
    fn status_prints_key_3_and_the_calibration_of_a_hall_effect_pad() {
        let out = format_status(status(true));
        assert!(out.contains("Input Module:     Hall Effect\n"), "{out}");
        assert!(
            out.contains("HE Calibrated:    K1: yes, K2: no, K3: no\n"),
            "{out}"
        );
        assert!(
            out.contains("Key 3 (K3):       C (Total: 7 presses)\n"),
            "{out}"
        );
        assert!(out.contains("Game Keys:        K1 + K2\n"), "{out}");
        // Key 3 is not a game key by default, so its presses stay out
        assert!(out.contains("Total Presses:    141\n"), "{out}");
        // Firmware that predates the noise floors reports none
        assert!(!out.contains("HE Noise Floors"), "{out}");
    }

    #[test]
    fn status_prints_the_noise_floors_the_pad_reports() {
        let with = |shake| {
            let mut reply = status(true);
            if let IpcResponse::Status { he_calibration, .. } = &mut reply {
                let cal = he_calibration.as_mut().unwrap();
                cal.noise_floor_rest = 52;
                cal.noise_floor_movement = 12;
                cal.neighbour_shake = shake;
            }
            format_status(reply)
        };
        let out = with(48);
        assert!(
            out.contains(
                "HE Noise Floors:  52 at rest, 12 of movement; another key's press moves 48 (raw counts)\n"
            ),
            "{out}"
        );
        // Firmware that predates the shake
        let out = with(0);
        assert!(
            out.contains("HE Noise Floors:  52 at rest, 12 of movement (raw counts)\n"),
            "{out}"
        );
    }

    #[test]
    fn status_says_when_tosu_is_connected_but_cannot_read_this_osu() {
        let mut resp = status(false);
        if let IpcResponse::Status {
            tosu_connected,
            tosu_offsets_missing,
            ..
        } = &mut resp
        {
            *tosu_connected = true;
            *tosu_offsets_missing = Some("2026.1215.0".to_string());
        }
        let out = format_status(resp);
        assert!(
            out.contains("tosu (osu!):      ⚠ Active, but it cannot read osu! 2026.1215.0 yet"),
            "{out}"
        );
        assert!(!out.contains("tosu (osu!):      Active\n"), "{out}");

        // Left over from a tosu that has since gone: just offline
        let mut resp = status(false);
        if let IpcResponse::Status {
            tosu_offsets_missing,
            ..
        } = &mut resp
        {
            *tosu_offsets_missing = Some("2026.1215.0".to_string());
        }
        let out = format_status(resp);
        assert!(out.contains("tosu (osu!):      Offline\n"), "{out}");
    }

    #[test]
    fn a_reply_that_is_not_a_status_prints_nothing() {
        assert_eq!(format_status(IpcResponse::PadRestarting), "");
    }
}
