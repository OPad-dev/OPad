//! The firmware updater's decision layer (§U-3b).
//!
//! **The device is a keyboard. A firmware update is the only operation in this
//! entire project that can stop it being one.** Everything here follows from
//! that, and the shape is deliberately different from the other two updaters:
//!
//! - It never runs while the pad is in use. Update now shows a person what
//!   will happen and asks every time; the automatic path (on by default) waits
//!   until the pad has gone 30 minutes unused, never during a map
//!   (`daemon/src/firmware_update.rs`, `auto_wait`).
//! - The app partition is written and nothing else. `erase-flash` would take
//!   NVS with it, and NVS holds the lifetime counters and the owner record.
//! - Counters are synced to the host first, so the worst case is that the pad
//!   comes back blank and the host puts them back (`docs/recovery.md` §3).
//! - The image is checked twice before it goes anywhere near the pad: the
//!   SHA-256 from the signed manifest, and then the ESP32-S3 chip ID in the
//!   image header itself. A correctly-signed image for another chip is still
//!   an image that would not boot.
//!
//! The image goes to the OTA slot the pad is not running, and the pad goes
//! back to the running one unless the new firmware brings USB up: an
//! interrupted write leaves the old firmware in charge. A pad that does not
//! enumerate at all is recovered over USB (docs/recovery.md).

use crate::manifest::{Artifact, ArtifactKind, ReleaseManifest, FIRMWARE};
use crate::version::is_newer;
use crate::{DeferReason, UpdateError};

/// The `target` firmware artifacts carry. Unlike the app and tosu, a firmware
/// image is for a chip, not for the host that flashes it: the same `.bin` is
/// written from Windows and from Linux.
pub const FIRMWARE_TARGET: &str = "esp32s3";

/// The `target` of the debug build of the same firmware version
/// (`CONFIG_OPAD_HE_DEBUG`, firmware/main/input/he_debug.h): the image a
/// person installs from Troubleshooting to record what their keys do, never
/// an update. A target of its own, like `PACMAN_TARGET`: builds that do not
/// know it look for [`FIRMWARE_TARGET`] only, so they never see this entry.
pub const FIRMWARE_DEBUG_TARGET: &str = "esp32s3-debug";

/// What a debug build adds to the version it reports in `HelloAck`
/// (`protocol_send_hello_ack`, firmware/main/protocol/protocol.c)
pub const DEBUG_SUFFIX: &str = "+hedebug";

/// True for the version a debug build reports
pub fn is_debug(version: &str) -> bool {
    version.trim().ends_with(DEBUG_SUFFIX)
}

/// The board the published images are built for, as the pad names itself in
/// `HelloAck.board_profile` (`firmware/main/protocol/protocol_tx.c`)
pub const FIRMWARE_BOARD: &str = "waveshare_esp32s3_touch_lcd_2";

/// Roughly how long the pad is not a keyboard, for the consent prompt. Erase
/// plus write of a ~1 MB app image at 460800 baud, rounded up, plus the
/// re-enumeration. Deliberately pessimistic: a prompt that under-promises is
/// worse than one that over-promises.
pub const TYPICAL_OUTAGE_SECONDS: u32 = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirmwareAction {
    /// No pad connected, or one whose firmware version is not known yet.
    /// Nothing can be decided, and nothing is offered.
    Unknown,
    UpToDate {
        version: String,
    },
    Defer {
        reason: DeferReason,
    },
    /// There is a newer image, but this app is older than the oldest one
    /// that can drive it (`min_app`, docs/specs/release-and-updates.md §3.2).
    /// The app is updated first; the firmware is offered afterwards.
    NeedsNewerApp {
        available: String,
        min_app: String,
    },
    /// There is a newer image and it could be applied. **Nothing happens until
    /// a person consents** — this is an offer, not a decision.
    Available {
        installed: String,
        available: String,
        notes: Option<String>,
        artifact: Artifact,
    },
}

/// Everything that must be true before a flash may start (§U-3b).
///
/// Separate from [`plan`] because "is there an update" and "may we apply one
/// right now" are different questions asked at different times: the first is
/// answered when the manifest arrives, the second at the moment a person
/// presses the button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocker {
    /// No pad on the USB bus
    NotConnected,
    /// Not IDLE. Flashing mid-map is the worst version of the P1-3 hazard.
    NotIdle(DeferReason),
    /// The host has not got the pad's current counters, so a pad that came
    /// back blank could not be restored
    CountersNotSynced,
    /// Nobody said yes
    NoConsent,
    /// The daemon has no database, so there is nowhere to sync counters to
    NoStorage,
    /// The pad is not running from an OTA slot: a legacy single-app layout
    /// (app at 0x10000, no OTA slots), firmware too old to report its slot, or
    /// a `factory` or unknown partition. An update writes the slot the pad is
    /// not running and `otadata` (`opad_device::flash::plan_app_update`),
    /// which only means something on the two-slot layout.
    NeedsFullReflash,
}

impl std::fmt::Display for Blocker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Blocker::NotConnected => f.write_str("the pad is not connected"),
            Blocker::NotIdle(r) => write!(f, "the pad is busy: {r}"),
            Blocker::CountersNotSynced => f.write_str(
                "the lifetime counters have not been synced to this PC yet, and a firmware \
                 update must never be the reason they are lost",
            ),
            Blocker::NoConsent => {
                f.write_str("a firmware update needs explicit confirmation every time")
            }
            Blocker::NoStorage => f.write_str(
                "the database is unavailable, so the counters cannot be saved before flashing",
            ),
            Blocker::NeedsFullReflash => f.write_str(
                "the pad's partition layout does not match this update (it is not running \
                 from ota_0 or ota_1); it needs a one-time full reflash with \
                 `opadctl flash --full`, see docs/recovery.md",
            ),
        }
    }
}

/// The facts the daemon knows at the moment someone presses Update.
#[derive(Debug, Clone, Copy)]
pub struct Preconditions {
    pub connected: bool,
    pub gate: Result<(), DeferReason>,
    pub counters_synced: bool,
    pub storage_available: bool,
    pub consented: bool,
    /// What the pad's HelloAck reported as its running partition
    pub running_from_ota_slot: bool,
}

/// The only layout a host-driven update may write to: the two OTA slots of
/// `firmware/partitions.csv` (§U-3a). The update goes to the slot the pad is
/// not running, either way round (`opad_device::flash::plan_app_update`), so
/// a pad on `ota_1` after one update takes the next one into `ota_0`. `None`
/// is firmware too old to report, i.e. the legacy single-app layout.
pub fn is_ota_slot(running_partition: Option<&str>) -> bool {
    matches!(running_partition, Some("ota_0") | Some("ota_1"))
}

/// Every reason a flash may not start, in the order a user should hear them.
pub fn blockers(p: Preconditions) -> Vec<Blocker> {
    let mut out = Vec::new();
    if !p.connected {
        out.push(Blocker::NotConnected);
    } else if !p.running_from_ota_slot {
        out.push(Blocker::NeedsFullReflash);
    }
    if let Err(reason) = p.gate {
        out.push(Blocker::NotIdle(reason));
    }
    if !p.storage_available {
        out.push(Blocker::NoStorage);
    } else if !p.counters_synced {
        out.push(Blocker::CountersNotSynced);
    }
    if !p.consented {
        out.push(Blocker::NoConsent);
    }
    out
}

/// Is there a newer firmware image for this pad, and which artifact is it?
///
/// `installed` is what the pad reported in its `HelloAck`. `None` means no pad,
/// or firmware too old to say, and in both cases the answer is [`FirmwareAction::Unknown`]:
/// guessing that an unknown version is older would offer a downgrade as an
/// update.
/// `board` is what the pad reported as `board_profile`; empty or `None` from
/// firmware that predates it, which only ever ran on the one board OPad had.
/// `app_version` is this app's own version, for the feed's `min_app`.
pub fn plan(
    manifest: &ReleaseManifest,
    installed: Option<&str>,
    board: Option<&str>,
    app_version: &str,
    gate: Result<(), DeferReason>,
) -> Result<FirmwareAction, UpdateError> {
    let Some(installed) = installed.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(FirmwareAction::Unknown);
    };

    let Some(component) = manifest.component(FIRMWARE) else {
        // A release that ships no firmware is normal: most do not change it.
        return Ok(FirmwareAction::UpToDate {
            version: installed.to_string(),
        });
    };

    if !is_newer(&component.version, installed) {
        return Ok(FirmwareAction::UpToDate {
            version: installed.to_string(),
        });
    }

    if let Some(min_app) = component.min_app.as_deref() {
        if is_newer(min_app, app_version) {
            return Ok(FirmwareAction::NeedsNewerApp {
                available: component.version.clone(),
                min_app: min_app.to_string(),
            });
        }
    }

    if let Err(reason) = gate {
        return Ok(FirmwareAction::Defer { reason });
    }

    // The image for this chip and this board. An artifact that names no
    // board, or a pad too old to name one, matches: until a second board
    // exists there is only one.
    let board = board.map(str::trim).filter(|b| !b.is_empty());
    let artifact = component
        .artifacts
        .iter()
        .find(|a| {
            a.target == FIRMWARE_TARGET
                && a.kind == ArtifactKind::Firmware
                && match (a.board.as_deref(), board) {
                    (Some(wanted), Some(pad)) => wanted == pad,
                    _ => true,
                }
        })
        .ok_or_else(|| UpdateError::NoArtifact {
            component: FIRMWARE.to_string(),
            target: "this pad's chip and board",
        })?;

    Ok(FirmwareAction::Available {
        installed: installed.to_string(),
        available: component.version.clone(),
        notes: component.notes.clone(),
        artifact: artifact.clone(),
    })
}

/// The two builds of one firmware version a person can move a pad between
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Build {
    /// The debug build: logs every press, costs latency
    Debug,
    /// The release build, from a pad on the debug one
    Normal,
}

/// What moving a pad to the other build of the feed's firmware would do
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchAction {
    /// No pad, or one that does not report its version
    Unknown,
    /// The pad already runs that build
    AlreadyThere {
        version: String,
    },
    /// The feed's firmware release has no such build: one from before debug
    /// builds were published, or a feed with no firmware at all
    NotPublished,
    /// The pad runs something newer than the feed (a build made by hand);
    /// the feed's image would be a downgrade
    WouldDowngrade {
        installed: String,
        published: String,
    },
    NeedsNewerApp {
        available: String,
        min_app: String,
    },
    Defer {
        reason: DeferReason,
    },
    /// `available` is what the pad reports once it runs the image, so a
    /// debug build's carries [`DEBUG_SUFFIX`]
    Available {
        installed: String,
        available: String,
        artifact: Artifact,
    },
}

/// Can this pad be moved to the debug build of the feed's firmware, or from a
/// debug build back to the release one?
///
/// Unlike [`plan`] this is not an update: the same version is the usual case
/// (1.2.0 to 1.2.0+hedebug and back), and a newer feed version comes along
/// with it. Only a person asks for [`Build::Debug`]; [`Build::Normal`] is also
/// what the daemon does by itself once [`debug_stay`] says [`DebugStay::Force`].
pub fn plan_switch(
    manifest: &ReleaseManifest,
    installed: Option<&str>,
    board: Option<&str>,
    app_version: &str,
    gate: Result<(), DeferReason>,
    to: Build,
) -> SwitchAction {
    let Some(installed) = installed.map(str::trim).filter(|v| !v.is_empty()) else {
        return SwitchAction::Unknown;
    };
    let Some(component) = manifest.component(FIRMWARE) else {
        return SwitchAction::NotPublished;
    };
    let published = component.version.as_str();
    let on_debug = is_debug(installed);

    // Build metadata does not order versions, so 1.2.0+hedebug and 1.2.0 are
    // the same age here
    if is_newer(installed, published) {
        return SwitchAction::WouldDowngrade {
            installed: installed.to_string(),
            published: published.to_string(),
        };
    }
    let same_version = !is_newer(published, installed);
    match to {
        Build::Debug if on_debug && same_version => {
            return SwitchAction::AlreadyThere {
                version: installed.to_string(),
            }
        }
        Build::Normal if !on_debug => {
            return SwitchAction::AlreadyThere {
                version: installed.to_string(),
            }
        }
        _ => {}
    }

    let target = match to {
        Build::Debug => FIRMWARE_DEBUG_TARGET,
        Build::Normal => FIRMWARE_TARGET,
    };
    let board = board.map(str::trim).filter(|b| !b.is_empty());
    let Some(artifact) = component.artifacts.iter().find(|a| {
        a.target == target
            && a.kind == ArtifactKind::Firmware
            && match (a.board.as_deref(), board) {
                (Some(wanted), Some(pad)) => wanted == pad,
                _ => true,
            }
    }) else {
        return SwitchAction::NotPublished;
    };

    if let Some(min_app) = component.min_app.as_deref() {
        if is_newer(min_app, app_version) {
            return SwitchAction::NeedsNewerApp {
                available: published.to_string(),
                min_app: min_app.to_string(),
            };
        }
    }
    if let Err(reason) = gate {
        return SwitchAction::Defer { reason };
    }

    SwitchAction::Available {
        installed: installed.to_string(),
        available: match to {
            Build::Debug => format!("{published}{DEBUG_SUFFIX}"),
            Build::Normal => published.to_string(),
        },
        artifact: artifact.clone(),
    }
}

/// What the automatic firmware update does with a pad on the debug build.
///
/// A person installed it to record a problem, and the next firmware release
/// must not end that by itself after half an hour away from the desk. Left
/// installed for good it would cost latency for ever, so it lasts one newer
/// release: at the second the pad goes back to the release build, whatever
/// the automatic-update setting says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DebugStay {
    /// Not a debug build: the normal update rules
    NotDebug,
    /// Nothing newer than the debug build's own version
    Current,
    /// One newer firmware version has been published: the debug build stays.
    /// `first_newer` is to be remembered for the next call
    Hold { first_newer: String },
    /// A second newer version: the release build is installed
    Force,
}

/// `first_newer_seen` is what the last [`DebugStay::Hold`] gave back, if
/// anything. One left from an earlier stay on an older debug build is not
/// newer than `installed` any more, and counts for nothing.
pub fn debug_stay(installed: &str, published: &str, first_newer_seen: Option<&str>) -> DebugStay {
    if !is_debug(installed) {
        return DebugStay::NotDebug;
    }
    if !is_newer(published, installed) {
        return DebugStay::Current;
    }
    match first_newer_seen
        .map(str::trim)
        .filter(|first| is_newer(first, installed))
    {
        Some(first) if is_newer(published, first) => DebugStay::Force,
        Some(first) => DebugStay::Hold {
            first_newer: first.to_string(),
        },
        None => DebugStay::Hold {
            first_newer: published.to_string(),
        },
    }
}

/// What a person agrees to before the debug build is installed
pub fn debug_consent_text(installed: &str, available: &str) -> String {
    format!(
        "Install the debug firmware {available} on the pad (it runs {installed})?\n\
         \n\
         The debug firmware records every key press and what the sensors read just before it, \
         for a bug report. It adds latency, so it is not for normal play: go back to the normal \
         firmware when you have what you need. OPad goes back by itself after two newer firmware \
         versions.\n\
         \n\
         The pad keeps working while it installs and restarts once. Your settings, calibration \
         and counters are kept."
    )
}

/// What a person agrees to before a pad on the debug build gets the release
/// build back
pub fn leave_debug_consent_text(installed: &str, available: &str) -> String {
    format!(
        "Go back to the normal firmware {available} (the pad runs {installed})?\n\
         \n\
         The pad stops recording key presses and loses the debug firmware's extra latency. \
         What it recorded stays on this PC, in the report.\n\
         \n\
         The pad keeps working while it installs and restarts once. Your settings, calibration \
         and counters are kept."
    )
}

/// What the consent prompt says. Kept here rather than in the GUI so the CLI
/// and the GUI cannot drift into promising different things (§U-3b).
pub fn consent_text(installed: &str, available: &str) -> String {
    format!(
        "Update the pad's firmware from {installed} to {available}?\n\
         \n\
         Your pad will be unusable as a keyboard for about {TYPICAL_OUTAGE_SECONDS} seconds. \
         Do not unplug it.\n\
         \n\
         The new firmware goes beside the one the pad runs now, so your lifetime counters are \
         kept, and if the update is interrupted the pad goes back to its current firmware. If \
         it ever does not come back as OPad, docs/recovery.md explains how to recover it over \
         USB.\n\
         \n\
         Plug the pad straight into the PC rather than through a hub you might disturb."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Component;
    use std::collections::BTreeMap;

    fn manifest(version: &str, target: &str) -> ReleaseManifest {
        let mut components = BTreeMap::new();
        components.insert(
            FIRMWARE.to_string(),
            Component {
                version: version.to_string(),
                upstream_tag: None,
                notes: Some("Faster debounce".to_string()),
                artifacts: vec![Artifact {
                    target: target.to_string(),
                    kind: ArtifactKind::Firmware,
                    url: "https://x/opad-firmware.bin".to_string(),
                    sha256: "00".to_string(),
                    size: None,
                    board: None,
                }],
                ..Default::default()
            },
        );
        ReleaseManifest {
            schema: crate::manifest::SUPPORTED_SCHEMA,
            generated: "2026-09-17T00:00:00Z".to_string(),
            components,
            ..Default::default()
        }
    }

    #[test]
    fn a_newer_image_is_offered_never_applied() {
        let action = plan(
            &manifest("1.1.0", FIRMWARE_TARGET),
            Some("1.0.0"),
            None,
            "1.0.0",
            Ok(()),
        )
        .unwrap();
        match action {
            FirmwareAction::Available {
                installed,
                available,
                artifact,
                ..
            } => {
                assert_eq!((installed.as_str(), available.as_str()), ("1.0.0", "1.1.0"));
                assert_eq!(artifact.kind, ArtifactKind::Firmware);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_same_or_an_older_image_is_not_an_update() {
        for installed in ["1.1.0", "1.2.0"] {
            assert_eq!(
                plan(
                    &manifest("1.1.0", FIRMWARE_TARGET),
                    Some(installed),
                    None,
                    "1.0.0",
                    Ok(())
                )
                .unwrap(),
                FirmwareAction::UpToDate {
                    version: installed.to_string()
                }
            );
        }
    }

    #[test]
    fn a_pad_that_does_not_report_its_version_is_never_offered_one() {
        // Treating "unknown" as "old" would push a downgrade, or flash a pad
        // we know nothing about.
        for installed in [None, Some(""), Some("   ")] {
            assert_eq!(
                plan(
                    &manifest("1.1.0", FIRMWARE_TARGET),
                    installed,
                    None,
                    "1.0.0",
                    Ok(())
                )
                .unwrap(),
                FirmwareAction::Unknown
            );
        }
    }

    #[test]
    fn a_release_with_no_firmware_component_changes_nothing() {
        let m = ReleaseManifest {
            schema: crate::manifest::SUPPORTED_SCHEMA,
            generated: "2026-09-17T00:00:00Z".to_string(),
            components: BTreeMap::new(),
            ..Default::default()
        };
        assert_eq!(
            plan(&m, Some("1.0.0"), None, "1.0.0", Ok(())).unwrap(),
            FirmwareAction::UpToDate {
                version: "1.0.0".to_string()
            }
        );
    }

    #[test]
    fn an_image_for_another_chip_is_not_silently_accepted() {
        // The manifest's target is the first of the two chip checks; the
        // image header is the second, in opad_device::flash.
        let err = plan(
            &manifest("1.1.0", "esp32c3"),
            Some("1.0.0"),
            None,
            "1.0.0",
            Ok(()),
        )
        .unwrap_err();
        assert!(matches!(err, UpdateError::NoArtifact { .. }));
    }

    #[test]
    fn nothing_is_offered_while_a_map_is_running() {
        for reason in [DeferReason::Playing, DeferReason::Cooldown] {
            assert_eq!(
                plan(
                    &manifest("1.1.0", FIRMWARE_TARGET),
                    Some("1.0.0"),
                    None,
                    "1.0.0",
                    Err(reason)
                )
                .unwrap(),
                FirmwareAction::Defer { reason }
            );
        }
    }

    #[test]
    fn an_image_for_another_board_is_not_offered() {
        let mut m = manifest("1.1.0", FIRMWARE_TARGET);
        m.components.get_mut(FIRMWARE).unwrap().artifacts[0].board =
            Some(FIRMWARE_BOARD.to_string());
        // The board the image is for, or a pad too old to say: offered
        for board in [Some(FIRMWARE_BOARD), None, Some("")] {
            assert!(matches!(
                plan(&m, Some("1.0.0"), board, "1.0.0", Ok(())).unwrap(),
                FirmwareAction::Available { .. }
            ));
        }
        // Another board: never the wrong image
        let err = plan(&m, Some("1.0.0"), Some("some_other_board"), "1.0.0", Ok(())).unwrap_err();
        assert!(matches!(err, UpdateError::NoArtifact { .. }));
    }

    #[test]
    fn firmware_that_needs_a_newer_app_asks_for_the_app_first() {
        let mut m = manifest("2.0.0", FIRMWARE_TARGET);
        m.components.get_mut(FIRMWARE).unwrap().min_app = Some("1.5.0".to_string());
        assert_eq!(
            plan(&m, Some("1.0.0"), None, "1.4.0", Ok(())).unwrap(),
            FirmwareAction::NeedsNewerApp {
                available: "2.0.0".to_string(),
                min_app: "1.5.0".to_string(),
            }
        );
        assert!(matches!(
            plan(&m, Some("1.0.0"), None, "1.5.0", Ok(())).unwrap(),
            FirmwareAction::Available { .. }
        ));
    }

    fn with_debug_build(mut m: ReleaseManifest) -> ReleaseManifest {
        let fw = m.components.get_mut(FIRMWARE).unwrap();
        let mut debug = fw.artifacts[0].clone();
        debug.target = FIRMWARE_DEBUG_TARGET.to_string();
        debug.url = "https://x/opad-firmware-debug.bin".to_string();
        fw.artifacts.push(debug);
        m
    }

    fn switch(m: &ReleaseManifest, installed: &str, to: Build) -> SwitchAction {
        plan_switch(m, Some(installed), None, "1.0.0", Ok(()), to)
    }

    #[test]
    fn a_debug_build_is_never_an_update() {
        // What every build does with a feed that carries one, this one and
        // the ones from before debug builds were published
        let m = with_debug_build(manifest("1.1.0", FIRMWARE_TARGET));
        match plan(&m, Some("1.0.0"), None, "1.0.0", Ok(())).unwrap() {
            FirmwareAction::Available { artifact, .. } => {
                assert_eq!(artifact.target, FIRMWARE_TARGET);
                assert_eq!(artifact.url, "https://x/opad-firmware.bin");
            }
            other => panic!("{other:?}"),
        }
        // Listed first, it is still not the update
        let mut first = m.clone();
        first
            .components
            .get_mut(FIRMWARE)
            .unwrap()
            .artifacts
            .reverse();
        match plan(&first, Some("1.0.0"), None, "1.0.0", Ok(())).unwrap() {
            FirmwareAction::Available { artifact, .. } => {
                assert_eq!(artifact.target, FIRMWARE_TARGET)
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_debug_build_of_the_same_version_can_be_installed_and_left() {
        let m = with_debug_build(manifest("1.1.0", FIRMWARE_TARGET));
        match switch(&m, "1.1.0", Build::Debug) {
            SwitchAction::Available {
                installed,
                available,
                artifact,
            } => {
                assert_eq!(installed, "1.1.0");
                assert_eq!(
                    available, "1.1.0+hedebug",
                    "what the pad reports afterwards"
                );
                assert_eq!(artifact.target, FIRMWARE_DEBUG_TARGET);
            }
            other => panic!("{other:?}"),
        }
        match switch(&m, "1.1.0+hedebug", Build::Normal) {
            SwitchAction::Available {
                available,
                artifact,
                ..
            } => {
                assert_eq!(available, "1.1.0");
                assert_eq!(artifact.target, FIRMWARE_TARGET);
            }
            other => panic!("{other:?}"),
        }
        // Already there, both ways
        assert_eq!(
            switch(&m, "1.1.0+hedebug", Build::Debug),
            SwitchAction::AlreadyThere {
                version: "1.1.0+hedebug".to_string()
            }
        );
        assert_eq!(
            switch(&m, "1.1.0", Build::Normal),
            SwitchAction::AlreadyThere {
                version: "1.1.0".to_string()
            }
        );
    }

    #[test]
    fn a_switch_brings_a_newer_version_with_it_and_never_an_older_one() {
        let m = with_debug_build(manifest("1.1.0", FIRMWARE_TARGET));
        for (installed, to, back) in [
            ("1.0.0", Build::Debug, "1.1.0+hedebug"),
            ("1.0.0+hedebug", Build::Debug, "1.1.0+hedebug"),
            ("1.0.0+hedebug", Build::Normal, "1.1.0"),
        ] {
            match switch(&m, installed, to) {
                SwitchAction::Available { available, .. } => assert_eq!(available, back),
                other => panic!("{installed} {to:?}: {other:?}"),
            }
        }
        // A pad on a build newer than anything published keeps it
        for to in [Build::Debug, Build::Normal] {
            assert_eq!(
                switch(&m, "1.2.0+hedebug", to),
                SwitchAction::WouldDowngrade {
                    installed: "1.2.0+hedebug".to_string(),
                    published: "1.1.0".to_string(),
                }
            );
        }
    }

    #[test]
    fn a_firmware_release_without_a_debug_build_offers_none() {
        let m = manifest("1.1.0", FIRMWARE_TARGET);
        assert_eq!(
            switch(&m, "1.1.0", Build::Debug),
            SwitchAction::NotPublished
        );
        // ...but a pad on a debug build made by hand can still leave it
        assert!(matches!(
            switch(&m, "1.1.0+hedebug", Build::Normal),
            SwitchAction::Available { .. }
        ));
        let none = ReleaseManifest::default();
        assert_eq!(
            switch(&none, "1.1.0", Build::Debug),
            SwitchAction::NotPublished
        );
        assert_eq!(
            plan_switch(&m, None, None, "1.0.0", Ok(()), Build::Debug),
            SwitchAction::Unknown
        );
    }

    #[test]
    fn a_switch_waits_for_the_map_and_for_the_app_like_an_update() {
        let mut m = with_debug_build(manifest("1.1.0", FIRMWARE_TARGET));
        assert_eq!(
            plan_switch(
                &m,
                Some("1.1.0"),
                None,
                "1.0.0",
                Err(DeferReason::Playing),
                Build::Debug
            ),
            SwitchAction::Defer {
                reason: DeferReason::Playing
            }
        );
        m.components.get_mut(FIRMWARE).unwrap().min_app = Some("1.5.0".to_string());
        assert_eq!(
            switch(&m, "1.1.0", Build::Debug),
            SwitchAction::NeedsNewerApp {
                available: "1.1.0".to_string(),
                min_app: "1.5.0".to_string(),
            }
        );
        // Another board's image is not this pad's debug build either
        let mut other = with_debug_build(manifest("1.1.0", FIRMWARE_TARGET));
        for a in &mut other.components.get_mut(FIRMWARE).unwrap().artifacts {
            a.board = Some("some_other_board".to_string());
        }
        assert_eq!(
            plan_switch(
                &other,
                Some("1.1.0"),
                Some(FIRMWARE_BOARD),
                "1.0.0",
                Ok(()),
                Build::Debug
            ),
            SwitchAction::NotPublished
        );
    }

    #[test]
    fn the_debug_build_lasts_one_newer_release_and_not_two() {
        let hold = |v: &str| DebugStay::Hold {
            first_newer: v.to_string(),
        };
        assert_eq!(debug_stay("1.1.0", "1.2.0", None), DebugStay::NotDebug);
        assert_eq!(
            debug_stay("1.1.0+hedebug", "1.1.0", None),
            DebugStay::Current
        );
        assert_eq!(
            debug_stay("1.1.0+hedebug", "1.0.0", Some("1.0.0")),
            DebugStay::Current
        );
        // The first newer release: remembered, nothing installed
        assert_eq!(debug_stay("1.1.0+hedebug", "1.2.0", None), hold("1.2.0"));
        assert_eq!(
            debug_stay("1.1.0+hedebug", "1.2.0", Some("1.2.0")),
            hold("1.2.0")
        );
        // The second: back to the release build
        assert_eq!(
            debug_stay("1.1.0+hedebug", "1.3.0", Some("1.2.0")),
            DebugStay::Force
        );
        assert_eq!(
            debug_stay("1.0.0-rc.4+hedebug", "1.0.0-rc.6", Some("1.0.0-rc.5")),
            DebugStay::Force
        );
        // What an earlier stay on an older debug build remembered is not
        // newer than this one, and starts the count again
        assert_eq!(
            debug_stay("1.2.0+hedebug", "1.3.0", Some("1.2.0")),
            hold("1.3.0")
        );
        assert_eq!(
            debug_stay("1.2.0+hedebug", "1.3.0", Some("  ")),
            hold("1.3.0")
        );
    }

    #[test]
    fn only_the_suffix_makes_a_debug_build() {
        assert!(is_debug("1.0.0-rc.4+hedebug") && is_debug(" 1.0.0+hedebug "));
        assert!(!is_debug("1.0.0") && !is_debug("1.0.0+build.5") && !is_debug(""));
    }

    #[test]
    fn the_debug_consent_says_what_it_costs_and_how_it_ends() {
        let text = debug_consent_text("1.1.0", "1.1.0+hedebug");
        assert!(text.contains("1.1.0+hedebug") && text.contains("latency"));
        assert!(text.contains("two newer firmware"));
        let back = leave_debug_consent_text("1.1.0+hedebug", "1.2.0");
        assert!(back.contains("1.2.0") && back.contains("stays on this PC"));
    }

    fn ok_preconditions() -> Preconditions {
        Preconditions {
            connected: true,
            gate: Ok(()),
            counters_synced: true,
            storage_available: true,
            consented: true,
            running_from_ota_slot: true,
        }
    }

    #[test]
    fn a_pad_not_on_an_ota_slot_needs_a_full_reflash_not_an_update() {
        for slot in [None, Some("factory"), Some("ota_2"), Some("")] {
            let p = Preconditions {
                running_from_ota_slot: is_ota_slot(slot),
                ..ok_preconditions()
            };
            assert_eq!(blockers(p), vec![Blocker::NeedsFullReflash], "{slot:?}");
        }
    }

    #[test]
    fn a_pad_on_either_ota_slot_can_be_updated() {
        // After one update the pad runs from ota_1; the next goes to ota_0
        for slot in [Some("ota_0"), Some("ota_1")] {
            assert!(is_ota_slot(slot), "{slot:?}");
            let p = Preconditions {
                running_from_ota_slot: is_ota_slot(slot),
                ..ok_preconditions()
            };
            assert!(blockers(p).is_empty(), "{slot:?}");
        }
    }

    #[test]
    fn everything_in_place_blocks_nothing() {
        assert!(blockers(ok_preconditions()).is_empty());
    }

    #[test]
    fn consent_is_required_every_single_time() {
        let p = Preconditions {
            consented: false,
            ..ok_preconditions()
        };
        assert_eq!(blockers(p), vec![Blocker::NoConsent]);
    }

    #[test]
    fn counters_must_be_on_the_host_before_the_pad_is_flashed() {
        let p = Preconditions {
            counters_synced: false,
            ..ok_preconditions()
        };
        assert_eq!(blockers(p), vec![Blocker::CountersNotSynced]);
    }

    #[test]
    fn no_database_means_no_flash_and_says_so_instead_of_blaming_the_sync() {
        let p = Preconditions {
            storage_available: false,
            counters_synced: false,
            ..ok_preconditions()
        };
        assert_eq!(blockers(p), vec![Blocker::NoStorage]);
    }

    #[test]
    fn a_running_map_blocks_a_flash() {
        for reason in [
            DeferReason::Playing,
            DeferReason::Cooldown,
            DeferReason::Syncing,
        ] {
            let p = Preconditions {
                gate: Err(reason),
                ..ok_preconditions()
            };
            assert_eq!(blockers(p), vec![Blocker::NotIdle(reason)]);
        }
    }

    #[test]
    fn a_disconnected_pad_blocks_a_flash() {
        let p = Preconditions {
            connected: false,
            ..ok_preconditions()
        };
        assert_eq!(blockers(p), vec![Blocker::NotConnected]);
    }

    #[test]
    fn every_blocker_reads_as_a_sentence() {
        for b in [
            Blocker::NotConnected,
            Blocker::NotIdle(DeferReason::Playing),
            Blocker::CountersNotSynced,
            Blocker::NoConsent,
            Blocker::NoStorage,
            Blocker::NeedsFullReflash,
        ] {
            assert!(!b.to_string().is_empty());
        }
    }

    #[test]
    fn the_consent_text_says_what_it_costs_and_where_to_go_when_it_breaks() {
        let text = consent_text("1.0.0", "1.1.0");
        assert!(text.contains("1.0.0") && text.contains("1.1.0"));
        assert!(text.contains("Do not unplug"));
        assert!(text.contains("counters are kept"));
        assert!(text.contains("docs/recovery.md"));
    }
}
