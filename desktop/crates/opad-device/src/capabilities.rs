//! What the connected pad can do, as its HelloAck says

use opad_protocol::proto;

/// The connected pad's optional features, all from one HelloAck. Replaced
/// whole on every HelloAck and back to [`Capabilities::default`] (nothing
/// supported) when the pad goes away, so one pad's features never carry over
/// to the next. Firmware that predates a field leaves it absent, which reads
/// as "not supported".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// Answers `run_board_test` (HelloAck.board_test)
    pub board_test: bool,
    /// Highest built-in result animation id it plays; 0 = none
    pub builtin_animations: u32,
    /// Restarts when asked (HelloAck.restart)
    pub restart: bool,
    /// Shows `FLAG_PER_SECOND` tap rates in keys per second; older firmware
    /// shows them per minute
    pub tap_rate_per_second: bool,
    /// Supports Hall Effect calibration
    pub he_calibration: bool,
    /// Streams the live key view (HelloAck.he_live)
    pub he_live: bool,
    /// Largest firmware piece it takes over this connection; 0 = it is
    /// flashed through the ROM bootloader instead
    pub ota_chunk_max: u32,
}

impl Capabilities {
    pub fn from_hello_ack(ack: &proto::HelloAck) -> Self {
        Self {
            board_test: ack.board_test,
            builtin_animations: ack.builtin_animations,
            restart: ack.restart,
            tap_rate_per_second: ack.tap_rate_per_second,
            he_calibration: ack.he_calibration,
            he_live: ack.he_live,
            ota_chunk_max: ack.ota_chunk_max,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firmware_that_says_nothing_supports_nothing() {
        let old = proto::HelloAck {
            protocol_version: 1,
            device_id: "OPAD-OLD".into(),
            ..Default::default()
        };
        assert_eq!(Capabilities::from_hello_ack(&old), Capabilities::default());
    }

    #[test]
    fn every_field_comes_from_the_hello_ack() {
        let ack = proto::HelloAck {
            board_test: true,
            builtin_animations: 3,
            restart: true,
            tap_rate_per_second: true,
            he_calibration: true,
            he_live: true,
            ota_chunk_max: 4096,
            ..Default::default()
        };
        assert_eq!(
            Capabilities::from_hello_ack(&ack),
            Capabilities {
                board_test: true,
                builtin_animations: 3,
                restart: true,
                tap_rate_per_second: true,
                he_calibration: true,
                he_live: true,
                ota_chunk_max: 4096,
            }
        );
    }
}
