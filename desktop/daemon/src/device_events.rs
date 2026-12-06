use opad_device::DeviceEvent;
use opad_layout::Screen;
use tracing::{info, warn};

use crate::runtime::RuntimeEvent;

/// What the runtime controller is told about an event from the pad. None for
/// the events it has no part in: the answers read by whoever asked for them,
/// and the ones that are only logged.
pub fn runtime_event(dev_event: DeviceEvent) -> Option<RuntimeEvent> {
    match dev_event {
        DeviceEvent::Connected(info, dev_cfg) => {
            info!(
                "ESP32 Device Connected: ID={}, Board={}, Firmware={}, Slot={}",
                info.device_id,
                info.board_profile,
                info.firmware_version,
                info.running_partition.as_deref().unwrap_or("unknown"),
            );
            Some(RuntimeEvent::DeviceConnected(info, dev_cfg))
        }
        DeviceEvent::Ownership { owner_id } => Some(RuntimeEvent::DeviceOwnership(owner_id)),
        DeviceEvent::Disconnected => {
            warn!("ESP32 Device Disconnected");
            Some(RuntimeEvent::DeviceDisconnected)
        }
        DeviceEvent::Counters(c) => Some(RuntimeEvent::DeviceCounters(c)),
        DeviceEvent::StatusUpdate(status) => {
            let cal = status
                .he_calibration
                .map(|c| opad_model::HeCalibrationStatus {
                    key3_calibrated: c.key3_calibrated,
                    key3_full: c.key3_full,
                    key3_rest: c.key3_rest,
                    key1_calibrated: c.key1_calibrated,
                    key2_calibrated: c.key2_calibrated,
                    key1_rest: c.key1_rest,
                    key1_full: c.key1_full,
                    key2_rest: c.key2_rest,
                    key2_full: c.key2_full,
                    is_locked: c.is_locked,
                    is_calibrating: c.is_calibrating,
                    noise_floor_rest: c.noise_floor_rest,
                    noise_floor_movement: c.noise_floor_movement,
                    actuation_kept: c.actuation_kept,
                    neighbour_shake: c.neighbour_shake,
                    health: c.health.map(|h| opad_model::HeHealth {
                        frames: h.frames,
                        late_frames: h.late_frames,
                        long_gaps: h.long_gaps,
                        max_gap_us: h.max_gap_us,
                        crc_errors: h.crc_errors,
                        spi_errors: h.spi_errors,
                        foreign_words: h.foreign_words,
                        railed_samples: h.railed_samples,
                        key_faults: h.key_faults,
                        stalls: h.stalls,
                        restarts: h.restarts,
                        max_read_us: h.max_read_us,
                        faulted_keys: h.faulted_keys,
                        mirrored_keys: h.mirrored_keys,
                    }),
                });
            Some(RuntimeEvent::DeviceStatus {
                latency: opad_model::LatencyStats {
                    samples: status.latency_samples,
                    p50_us: status.latency_p50_us,
                    p99_us: status.latency_p99_us,
                    p999_us: status.latency_p999_us,
                    max_us: status.latency_max_us,
                    deferred_reports: status.hid_deferred_reports,
                },
                he_calibration: cal,
                display_asleep: status.display_asleep,
                key3: opad_model::Key3Counters {
                    lifetime: status.lifetime_key3,
                    map: status.map_key3,
                },
            })
        }
        DeviceEvent::CounterSyncResult { .. } => None,
        DeviceEvent::ConfigAck { .. } => None,
        DeviceEvent::LayoutAck {
            screen,
            success,
            message,
        } => {
            let note = if message.is_empty() {
                String::new()
            } else {
                format!(" ({})", message)
            };
            info!(
                "Layout {} {}{}",
                Screen::from_wire(screen).map_or("?", |s| s.label()),
                if success { "applied" } else { "rejected" },
                note
            );
            None
        }
        DeviceEvent::LogBatch(batch) => Some(RuntimeEvent::DeviceLogBatch(batch)),
        DeviceEvent::PinDetected { .. } | DeviceEvent::BoardTest(_) => None,
        DeviceEvent::KeyPressTimes(on) => Some(RuntimeEvent::PadPressTimes(on)),
        DeviceEvent::KeyPresses {
            now_us,
            presses,
            dropped,
            received,
        } => Some(RuntimeEvent::PadPresses {
            now_us,
            presses,
            dropped,
            received,
        }),
        // Read by the update that asked for it (opad_device::ota)
        DeviceEvent::OtaStatus(_) => None,
        // A refused claim leaves the previous owner on the pad;
        // the next HelloAck's owner_id decides again (§W3-2)
        DeviceEvent::ClaimOwnershipAck {
            success, message, ..
        } => {
            if success {
                info!("Pad ownership recorded");
            } else {
                warn!("Pad ownership claim not applied: {}", message);
            }
            None
        }
        DeviceEvent::HeCalibrationProgress(prog) => {
            let stage = opad_model::HeCalStage::from_wire(prog.stage as u32);
            let error = opad_model::HeCalError::from_wire(prog.error as u32);
            Some(RuntimeEvent::DeviceHeCalibrationProgress(
                opad_model::HeCalibrationProgress {
                    stage,
                    key_index: prog.key_index,
                    presses_done: prog.presses_done,
                    error,
                    error_message: prog.error_message,
                    raw_value: prog.raw_value,
                    key1_rest: prog.key1_rest,
                    key1_full: prog.key1_full,
                    key2_rest: prog.key2_rest,
                    key2_full: prog.key2_full,
                    key3_rest: prog.key3_rest,
                    key3_full: prog.key3_full,
                },
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opad_protocol::proto;

    #[test]
    fn a_status_update_carries_latency_key_3_and_the_he_calibration() {
        let status = proto::DeviceStatus {
            latency_samples: 9,
            latency_p50_us: 120,
            latency_p99_us: 300,
            latency_p999_us: 410,
            latency_max_us: 500,
            hid_deferred_reports: 2,
            display_asleep: true,
            lifetime_key3: 77,
            map_key3: 5,
            he_calibration: Some(proto::HeCalibrationStatus {
                key1_calibrated: true,
                key1_rest: 100,
                key1_full: 900,
                is_locked: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        let Some(RuntimeEvent::DeviceStatus {
            latency,
            he_calibration,
            display_asleep,
            key3,
        }) = runtime_event(DeviceEvent::StatusUpdate(status))
        else {
            panic!("a status update is for the controller");
        };
        assert_eq!(
            latency,
            opad_model::LatencyStats {
                samples: 9,
                p50_us: 120,
                p99_us: 300,
                p999_us: 410,
                max_us: 500,
                deferred_reports: 2,
            }
        );
        assert!(display_asleep);
        assert_eq!((key3.lifetime, key3.map), (77, 5));
        let cal = he_calibration.expect("the pad reported one");
        assert!(cal.key1_calibrated && cal.is_locked && !cal.key2_calibrated);
        assert_eq!((cal.key1_rest, cal.key1_full), (100, 900));

        // A pad without Hall Effect keys reports none
        assert!(matches!(
            runtime_event(DeviceEvent::StatusUpdate(proto::DeviceStatus::default())),
            Some(RuntimeEvent::DeviceStatus {
                he_calibration: None,
                ..
            })
        ));
    }

    #[test]
    fn the_pads_other_events_reach_the_controller_as_they_came() {
        assert!(matches!(
            runtime_event(DeviceEvent::Disconnected),
            Some(RuntimeEvent::DeviceDisconnected)
        ));
        assert!(matches!(
            runtime_event(DeviceEvent::Ownership { owner_id: vec![7; 16] }),
            Some(RuntimeEvent::DeviceOwnership(owner)) if owner == vec![7; 16]
        ));
        assert!(matches!(
            runtime_event(DeviceEvent::KeyPressTimes(true)),
            Some(RuntimeEvent::PadPressTimes(true))
        ));
        let received = std::time::Instant::now();
        assert!(matches!(
            runtime_event(DeviceEvent::KeyPresses {
                now_us: 4_000_000,
                presses: vec![(1, 3_000_000)],
                dropped: 3,
                received,
            }),
            Some(RuntimeEvent::PadPresses { now_us: 4_000_000, presses, dropped: 3, received: at })
                if presses == vec![(1, 3_000_000)] && at == received
        ));
    }

    #[test]
    fn answers_read_by_whoever_asked_tell_the_controller_nothing() {
        for answer in [
            DeviceEvent::ConfigAck {
                seq: 1,
                success: true,
                message: String::new(),
                current_config: None,
            },
            DeviceEvent::CounterSyncResult {
                seq: 2,
                success: false,
                message: "busy".into(),
                state: None,
            },
            DeviceEvent::LayoutAck {
                screen: 0,
                success: true,
                message: String::new(),
            },
            DeviceEvent::PinDetected {
                key_id: 1,
                gpio: 14,
                success: true,
            },
            DeviceEvent::OtaStatus(proto::OtaStatus::default()),
        ] {
            assert!(runtime_event(answer.clone()).is_none(), "{answer:?}");
        }
    }
}
