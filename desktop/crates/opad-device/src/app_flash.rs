//! Flashing an app image safely, once: the image goes to the slot the pad is
//! not running, the port is taken from whoever holds it and always given
//! back, and the pad's return decides the verdict. Back on the new slot is
//! an update; back on the old one means the bootloader rolled the image back
//! (it never came up on USB, AGENTS.md §1.5); not back at all needs
//! `opadctl recover`.
//!
//! The daemon calls it for its own firmware updates, and `opadctl flash`
//! calls it with or without a daemon. What differs between them sits behind
//! two seams: [`PortLease`] (who holds the serial port) and [`PadWatcher`]
//! (how the pad is seen coming back).

use crate::flash::{self, FlashError};
use crate::DeviceEvent;
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

/// How long a pad has to come back after a flash. A rejected image restarts
/// into the old one about 20 s after the host gives up on it
/// (IMAGE_CONFIRM_TIMEOUT_US in firmware/main/app_main.c); this covers that,
/// a plain reboot, and a first boot that initialises NVS and the display.
pub const ROLLBACK_WINDOW: Duration = Duration::from_secs(45);

/// The pad as it came back after a flash
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PadBack {
    /// `ota_0`/`ota_1`; `None` from firmware that does not say
    pub running_partition: Option<String>,
    /// Empty when the watcher could not tell
    pub firmware_version: String,
    pub protocol_version: u32,
    /// The port it came back on, when the watcher knows it
    pub port: Option<String>,
}

/// What became of a written image
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Back, on the slot that was written (or with no slot to tell by)
    Updated(PadBack),
    /// Back on another slot: the bootloader rolled the new image back
    RolledBack { slot: String },
    /// Not back within [`ROLLBACK_WINDOW`]
    NotBack,
}

impl Outcome {
    /// What to tell a person about an outcome that is not an update
    pub fn problem(&self) -> Option<String> {
        match self {
            Outcome::Updated(_) => None,
            Outcome::RolledBack { slot } => Some(format!(
                "The pad did not accept the new firmware (it never came up as a working USB \
                 device) and went back to the previous one on {slot}. It works as before; \
                 nothing else is needed."
            )),
            Outcome::NotBack => Some(format!(
                "The firmware was written, but the pad did not come back within {} s. Run \
                 `opadctl recover` and replug it; see docs/recovery.md.",
                ROLLBACK_WINDOW.as_secs()
            )),
        }
    }
}

/// The verdict on a pad that was given `target` (`None`: no slot to tell
/// by, so coming back is enough)
pub fn judge(target: Option<&str>, back: Option<PadBack>) -> Outcome {
    let Some(back) = back else {
        return Outcome::NotBack;
    };
    match (target, back.running_partition.as_deref()) {
        (Some(target), Some(slot)) if slot != target => Outcome::RolledBack {
            slot: slot.to_string(),
        },
        _ => Outcome::Updated(back),
    }
}

/// The slot an over-the-connection update writes: the other one
pub fn other_slot(running: Option<&str>) -> Option<&'static str> {
    match running {
        Some("ota_0") => Some("ota_1"),
        Some("ota_1") => Some("ota_0"),
        _ => None,
    }
}

/// How the pad is seen coming back after a flash
#[allow(async_fn_in_trait)]
pub trait PadWatcher {
    /// The pad as it next comes back, or `None` if it does not within `within`
    async fn wait_back(&mut self, within: Duration) -> Option<PadBack>;
}

/// The device manager's events: the pad is back when it says Hello again.
/// Subscribe before the port is given back, so its Connected is not missed.
impl PadWatcher for broadcast::Receiver<DeviceEvent> {
    async fn wait_back(&mut self, within: Duration) -> Option<PadBack> {
        let wait = async {
            loop {
                match self.recv().await {
                    Ok(DeviceEvent::Connected(info, _)) => {
                        return Some(PadBack {
                            running_partition: info.running_partition,
                            firmware_version: info.firmware_version,
                            protocol_version: info.protocol_version,
                            port: None,
                        })
                    }
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            }
        };
        tokio::time::timeout(within, wait).await.ok().flatten()
    }
}

/// The pad on `path`, asked with one Hello the way the discovery probe does
pub fn probe_pad(path: &str) -> Option<PadBack> {
    let mut port = serialport::new(path, 115200)
        .timeout(crate::WORKER_READ_TIMEOUT)
        .open()
        .ok()?;
    let _ = port.write_data_terminal_ready(true);
    let _ = port.write_request_to_send(true);
    let (ack, _) = crate::probe_handshake(&mut port)?;
    Some(PadBack {
        running_partition: (!ack.running_partition.is_empty()).then_some(ack.running_partition),
        firmware_version: ack.firmware_version,
        protocol_version: ack.protocol_version,
        port: Some(path.to_string()),
    })
}

/// Whoever holds the pad's serial port lends it for the flash
#[allow(async_fn_in_trait)]
pub trait PortLease {
    /// Take the port; `Ok` carries the app port to reboot through (`None`
    /// when the pad already sits in the ROM bootloader)
    async fn take(&mut self) -> Result<Option<String>, String>;
    /// Give it back; called after every flash, failed or not
    async fn give_back(&mut self);
}

/// A pad nothing else holds (`opadctl flash` without a daemon): its port is
/// free to take, and it is seen coming back by looking for its app port and
/// asking it one Hello, once a second
#[derive(Debug, Default)]
pub struct LocalPad {
    /// The app port to use, when the person named one
    pub port: Option<String>,
}

impl PortLease for LocalPad {
    async fn take(&mut self) -> Result<Option<String>, String> {
        Ok(self.port.clone().or_else(crate::find_target_port))
    }
    async fn give_back(&mut self) {}
}

impl PadWatcher for LocalPad {
    async fn wait_back(&mut self, within: Duration) -> Option<PadBack> {
        let deadline = Instant::now() + within;
        while Instant::now() < deadline {
            if let Some(port) = crate::find_target_port() {
                let probed = tokio::task::spawn_blocking(move || probe_pad(&port))
                    .await
                    .ok()
                    .flatten();
                if probed.is_some() {
                    return probed;
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        None
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AppFlashError {
    /// The port could not be taken; nothing was written
    #[error("{0}")]
    PortNotTaken(String),
    #[error(transparent)]
    Flash(#[from] FlashError),
}

/// Writes `app_image` beside the running slot (`flash::plan_app_update`),
/// then judges the pad's return. `running` is the slot the pad runs from,
/// when known; `scratch` holds the generated boot selection until the flash
/// ends. `say` reports each step.
#[allow(clippy::too_many_arguments)]
pub async fn install_app(
    app_image: &Path,
    running: Option<&str>,
    scratch: &Path,
    device_id: Option<&str>,
    pad: &mut (impl PortLease + PadWatcher),
    say: &(dyn Fn(&str) + Sync),
) -> Result<Outcome, AppFlashError> {
    let plan = flash::plan_app_update(app_image, running, scratch)?;
    match plan.target_slot {
        Some(slot) => say(&format!(
            "Writing slot {slot}; {} stays as the fallback if the new firmware never comes up on USB",
            running.unwrap_or("?")
        )),
        None => say(
            "Running slot unknown: writing ota_0 and making it the slot that boots, with no fallback",
        ),
    }
    for (offset, path) in &plan.images {
        say(&format!("  {:#08x}  {}", offset, path.display()));
    }
    let app_port = pad.take().await.map_err(AppFlashError::PortNotTaken)?;
    let flashed = flash::flash(&plan.images, app_port.as_deref(), device_id, say).await;
    // Whatever happened, the port goes back: after a failed write the pad
    // may still be a working keyboard on the old image
    pad.give_back().await;
    flashed?;
    let back = pad.wait_back(ROLLBACK_WINDOW).await;
    Ok(judge(plan.target_slot, back))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn back(slot: Option<&str>) -> Option<PadBack> {
        Some(PadBack {
            running_partition: slot.map(Into::into),
            firmware_version: "1.0.0".into(),
            protocol_version: 1,
            port: None,
        })
    }

    #[test]
    fn the_slot_the_pad_returns_on_is_the_verdict() {
        assert!(matches!(
            judge(Some("ota_1"), back(Some("ota_1"))),
            Outcome::Updated(_)
        ));
        assert_eq!(
            judge(Some("ota_1"), back(Some("ota_0"))),
            Outcome::RolledBack {
                slot: "ota_0".into()
            }
        );
        assert_eq!(judge(Some("ota_1"), None), Outcome::NotBack);
        // No slot to tell by: coming back is enough
        assert!(matches!(
            judge(None, back(Some("ota_0"))),
            Outcome::Updated(_)
        ));
        assert!(matches!(
            judge(Some("ota_1"), back(None)),
            Outcome::Updated(_)
        ));
        assert!(Outcome::NotBack
            .problem()
            .unwrap()
            .contains("opadctl recover"));
    }

    #[test]
    fn an_update_goes_to_the_other_slot() {
        assert_eq!(other_slot(Some("ota_0")), Some("ota_1"));
        assert_eq!(other_slot(Some("ota_1")), Some("ota_0"));
        assert_eq!(other_slot(Some("factory")), None);
        assert_eq!(other_slot(None), None);
    }

    /// The device manager's events: Connected is the pad back, and a
    /// closed stream or silence is no pad
    #[tokio::test]
    async fn the_event_watcher_sees_the_pad_say_hello() {
        let (tx, mut rx) = broadcast::channel(8);
        tx.send(DeviceEvent::Disconnected).unwrap();
        tx.send(DeviceEvent::Connected(
            opad_model::DeviceInfo {
                running_partition: Some("ota_1".into()),
                firmware_version: "1.2.3".into(),
                protocol_version: 1,
                ..Default::default()
            },
            None,
        ))
        .unwrap();
        let got = rx.wait_back(Duration::from_secs(1)).await.unwrap();
        assert_eq!(got.running_partition.as_deref(), Some("ota_1"));
        assert_eq!(got.firmware_version, "1.2.3");
        assert_eq!(rx.wait_back(Duration::from_millis(20)).await, None);
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("opad-app-flash-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    struct Lease {
        taken: bool,
        given_back: bool,
        refuse: bool,
    }

    impl PortLease for Lease {
        async fn take(&mut self) -> Result<Option<String>, String> {
            if self.refuse {
                return Err("busy".into());
            }
            self.taken = true;
            Ok(None)
        }
        async fn give_back(&mut self) {
            self.given_back = true;
        }
    }

    impl PadWatcher for Lease {
        async fn wait_back(&mut self, _: Duration) -> Option<PadBack> {
            panic!("nothing was written, so nothing is waited for")
        }
    }

    /// A port that cannot be taken writes nothing and waits for nothing
    #[tokio::test]
    async fn a_refused_port_writes_nothing() {
        let dir = scratch("refused");
        let mut lease = Lease {
            taken: false,
            given_back: false,
            refuse: true,
        };
        let r = install_app(
            Path::new("app.bin"),
            Some("ota_0"),
            &dir,
            None,
            &mut lease,
            &|_| {},
        )
        .await;
        assert!(matches!(r, Err(AppFlashError::PortNotTaken(_))));
        assert!(!lease.taken && !lease.given_back);
    }

    /// A pad on the old single-app table is refused before its port is taken
    #[tokio::test]
    async fn a_pad_without_ota_slots_is_refused_before_anything() {
        let dir = scratch("factory");
        let mut lease = Lease {
            taken: false,
            given_back: false,
            refuse: false,
        };
        let r = install_app(
            Path::new("app.bin"),
            Some("factory"),
            &dir,
            None,
            &mut lease,
            &|_| {},
        )
        .await;
        assert!(matches!(
            r,
            Err(AppFlashError::Flash(FlashError::NotAnOtaSlot(_)))
        ));
        assert!(!lease.taken);
    }
}
