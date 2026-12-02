//! Host-driven firmware flash over USB (§U-3b).
//!
//! The v1.0 mechanism, and deliberately the path that already exists rather
//! than new firmware attack surface: the daemon verifies an image against the
//! signed manifest, hands it to the same flashing engine `opadctl flash`
//! uses, and the pad comes back on `reset_to_app`.
//!
//! The order below is the safety argument, and none of it is optional:
//!
//! 1. Consent, connection and IDLE are checked before anything is downloaded.
//! 2. The counters are synced to this PC. If everything after this goes wrong,
//!    the host can still put them back (`docs/recovery.md` §3).
//! 3. The image is verified twice — SHA-256 from the signed manifest, then the
//!    ESP32-S3 chip ID in its own header — and the version is checked to be
//!    newer before either.
//! 4. The daemon releases the serial port. On Windows it is exclusive, so this
//!    is a precondition and not a courtesy (§W1-3).
//! 5. The **app partition only** is written. Never `erase-flash`: that is where
//!    the lifetime counters and the owner record live.
//! 6. The pad is rebooted into the app and has to come back reporting the
//!    version we just wrote. If it does not, that is said loudly.
//!
//! A person starts it (Update now), or, with automatic firmware updates on
//! (the default), the daemon does once the pad has gone [`AUTO_IDLE`] unused
//! ([`auto_wait`]): the pad stops being a keyboard for ~30 s, so it waits
//! until nobody is using it.

use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};

use opad_device::flash;
use opad_ipc::FirmwareOffer;
use opad_model::DeviceInfo;
use opad_storage::Storage;
use opad_update::firmware::{
    blockers, consent_text, is_ota_slot, Blocker, FirmwareAction, Preconditions,
    TYPICAL_OUTAGE_SECONDS,
};
use opad_update::{may_update_now, DeferReason, ReleaseManifest, UpdateError};

use crate::runtime::DaemonState;
use crate::sync::DeviceLink;

/// How long to wait for the pad to come back as the app after the reboot.
/// Generous: a first boot after a flash also initialises NVS and the display.
/// A rejected image restarts into the old one ~20 s after the host gives up
/// on it (IMAGE_CONFIRM_TIMEOUT_US in firmware/main/app_main.c), so this
/// covers that as well as a plain reboot.
const RECONNECT_TIMEOUT: Duration = Duration::from_secs(45);

/// How long the pad must go unused before an automatic firmware update
pub const AUTO_IDLE: Duration = Duration::from_secs(30 * 60);

/// Why an automatic firmware update must wait, or `None` when the pad has
/// gone unused long enough: no key press for [`AUTO_IDLE`] and, unless the
/// pad's screen never sleeps, its screen asleep, which means no touch either
/// for the sleep timeout (the daemon sees touches only through the screen
/// waking). The map and connection checks are `install`'s.
pub fn auto_wait(state: &DaemonState) -> Option<String> {
    unused_long_enough(
        state.pad_activity.idle_for(),
        state.config.display_sleep_seconds,
        state.pad_activity.display_asleep,
    )
}

fn unused_long_enough(
    idle: Option<Duration>,
    display_sleep_seconds: u32,
    display_asleep: bool,
) -> Option<String> {
    let Some(idle) = idle else {
        return Some("the pad has not been seen yet".to_string());
    };
    if idle < AUTO_IDLE {
        let left = (AUTO_IDLE - idle).as_secs().div_ceil(60);
        return Some(format!(
            "the pad was used {} min ago; {left} min to go",
            idle.as_secs() / 60
        ));
    }
    if display_sleep_seconds != 0 && !display_asleep {
        return Some("the pad's screen is on: it may be in use".to_string());
    }
    None
}

/// The pad a firmware update is for. Normally the adopted one. Otherwise a
/// pad the daemon left alone because it speaks another pad protocol
/// ([`DaemonState::incompatible`]): nothing is read from or written to it, but
/// a flash needs none of that protocol (it goes through the ROM bootloader)
/// and is the only thing that makes such a pad usable again, so it is the
/// one thing still offered for it.
struct Target {
    connected: bool,
    installed: Option<String>,
    board: Option<String>,
    running_partition: Option<String>,
    device_id: Option<String>,
    /// The protocol a left-alone pad speaks; `None` for an adopted pad
    other_protocol: Option<u32>,
}

fn target(st: &DaemonState) -> Target {
    if let Some(pad) = &st.incompatible {
        return Target {
            connected: true,
            installed: Some(pad.firmware_version.clone()),
            board: Some(pad.board_profile.clone()),
            running_partition: pad.running_partition.clone(),
            device_id: Some(pad.device_id.clone()).filter(|id| !id.is_empty()),
            other_protocol: Some(pad.protocol_version),
        };
    }
    let info = st.device_info.as_ref();
    Target {
        connected: st.device_connected,
        installed: info.map(|i| i.firmware_version.clone()),
        board: info.map(|i| i.board_profile.clone()),
        running_partition: info.and_then(|i| i.running_partition.clone()),
        device_id: info.map(|i| i.device_id.clone()),
        other_protocol: None,
    }
}

/// Whether the daemon would flash a pad by itself. Never one it left alone:
/// the daemon does not hear its key presses, so it cannot tell that nobody is
/// using it. That update waits for a person to ask.
pub fn may_install_unasked(state: &DaemonState) -> bool {
    state.incompatible.is_none()
}

/// What a firmware update would do right now, and everything in its way.
///
/// Reads state and writes nothing, so the GUI may poll it.
pub fn offer(
    manifest: Option<&ReleaseManifest>,
    state: &Arc<Mutex<DaemonState>>,
    storage_available: bool,
    auto: bool,
) -> FirmwareOffer {
    let (mode, pad, guard, idle) = {
        let st = state.lock();
        (
            st.mode,
            target(&st),
            st.pad_guard(),
            st.pad_activity.idle_for(),
        )
    };
    let Target {
        connected,
        installed,
        board,
        running_partition,
        other_protocol,
        ..
    } = pad;

    let mut out = FirmwareOffer {
        installed: installed.clone(),
        running_partition,
        outage_seconds: TYPICAL_OUTAGE_SECONDS,
        // A pad left alone is never flashed unasked (`may_install_unasked`)
        auto: auto && other_protocol.is_none(),
        auto_after_minutes: (AUTO_IDLE.as_secs() / 60) as u32,
        idle_minutes: idle
            .filter(|_| other_protocol.is_none())
            .map(|d| (d.as_secs() / 60) as u32),
        ..Default::default()
    };

    // The blockers are worth showing even when there is nothing to install:
    // "your pad is not plugged in" explains an empty offer better than silence.
    out.blockers = blockers(Preconditions {
        connected,
        gate: may_update_now(mode, true),
        counters_synced: true,
        storage_available,
        // Consent is given with the request, not held as state, so it is never
        // one of the things this answer is waiting on.
        consented: true,
        running_from_ota_slot: is_ota_slot(out.running_partition.as_deref()),
    })
    .iter()
    .map(|b| capitalise(&b.to_string()))
    .collect();
    if let Some(reason) = guard {
        out.blockers.push(reason.to_string());
    }

    let Some(manifest) = manifest else {
        return out;
    };
    let action = match opad_update::firmware::plan(
        manifest,
        installed.as_deref(),
        board.as_deref(),
        env!("CARGO_PKG_VERSION"),
        may_update_now(mode, true),
    ) {
        Ok(a) => a,
        Err(e) => {
            out.blockers.push(capitalise(&e.to_string()));
            return out;
        }
    };

    match action {
        FirmwareAction::Available {
            installed,
            available,
            notes,
            ..
        } => {
            out.consent_text = Some(consent_text(&installed, &available));
            out.available = Some(available);
            out.notes = notes;
        }
        // Shown, not offered: the app goes first (§3.2)
        FirmwareAction::NeedsNewerApp { available, min_app } => {
            out.blockers.push(format!(
                "Firmware {available} needs OPad {min_app} or newer; update the app first"
            ));
            out.available = Some(available);
            out.needs_app = Some(min_app);
        }
        _ => {}
    }
    out
}

#[derive(Debug)]
pub enum FirmwareUpdateOutcome {
    /// The pad came back as the version we wrote
    Installed {
        from: String,
        to: String,
        info: DeviceInfo,
    },
    /// Refused before anything was downloaded or written. The pad is untouched.
    Refused { reasons: Vec<String> },
}

#[derive(Debug, thiserror::Error)]
pub enum FirmwareUpdateError {
    #[error("{0}")]
    Update(#[from] UpdateError),
    #[error("The counters could not be synced to this PC, so nothing was flashed: {0}")]
    Sync(String),
    #[error("{0}")]
    Flash(#[from] flash::FlashError),
    /// Sent over USB and given up on: the pad keeps the image it had
    #[error("{0}. The pad keeps its current firmware.")]
    OverUsb(opad_device::ota::OtaError),
    #[error("The serial port could not be released for the flash, so nothing was written")]
    PortNotReleased,
    #[error("{0}, so nothing was flashed")]
    NoLongerSafe(String),
    /// The dangerous one: the image is on the pad and the pad did not come back
    /// as expected. Never silently swallowed.
    #[error("The firmware was written, but the pad came back as {found}, not {expected}. See docs/recovery.md.")]
    WrongVersionBack { expected: String, found: String },
    #[error("The firmware was written, but the pad did not come back within {0:?}. It is not damaged: run `opadctl recover` and replug it (docs/recovery.md).")]
    NoReconnect(Duration),
    /// The new image never came up as a working USB device, and the pad went
    /// back to the image it had. Nothing is broken.
    #[error("The pad did not accept the new firmware and went back to the previous one on {0}. It works as before.")]
    RolledBack(String),
}

/// Flash the pad. `consented` is the person's answer and there is no default.
#[allow(clippy::too_many_arguments)]
pub async fn install<D: DeviceLink>(
    manifest: Option<&ReleaseManifest>,
    consented: bool,
    state: &Arc<Mutex<DaemonState>>,
    storage: &Arc<Mutex<Option<Storage>>>,
    device: &D,
    pending_ops: &Arc<Mutex<crate::runtime::PendingOperations>>,
) -> Result<FirmwareUpdateOutcome, FirmwareUpdateError> {
    let storage_available = storage.lock().is_some();
    let (mode, pad, guard) = {
        let st = state.lock();
        (st.mode, target(&st), st.pad_guard())
    };
    let Target {
        connected,
        installed,
        board,
        running_partition,
        device_id,
        other_protocol,
    } = pad;

    // A pad owned by another install is not ours to sync or flash (§W3-3)
    if let Some(reason) = guard {
        return Ok(FirmwareUpdateOutcome::Refused {
            reasons: vec![reason.to_string()],
        });
    }

    // Everything cheap first. `counters_synced` is false here because the sync
    // has not happened yet — it is the one blocker this function is allowed to
    // clear itself, and it only does so once nothing else is in the way.
    let stopping = blockers(Preconditions {
        connected,
        gate: may_update_now(mode, true),
        counters_synced: false,
        storage_available,
        consented,
        running_from_ota_slot: is_ota_slot(running_partition.as_deref()),
    });
    if stopping.iter().any(|b| *b != Blocker::CountersNotSynced) {
        return Ok(FirmwareUpdateOutcome::Refused {
            reasons: stopping
                .iter()
                .map(|b| capitalise(&b.to_string()))
                .collect(),
        });
    }

    // From here to the end this install has the pad: a second install, an
    // `opadctl flash` and an app install all wait or are refused meanwhile
    let Some(_flash) = FlashClaim::take(state) else {
        let reason = state
            .lock()
            .flash
            .map(|h| h.busy_reason())
            .unwrap_or("The pad is already being flashed");
        return Ok(FirmwareUpdateOutcome::Refused {
            reasons: vec![reason.to_string()],
        });
    };

    let manifest = manifest.ok_or_else(|| {
        UpdateError::Http("No verified release manifest yet; check for updates first".to_string())
    })?;
    let action = opad_update::firmware::plan(
        manifest,
        installed.as_deref(),
        board.as_deref(),
        env!("CARGO_PKG_VERSION"),
        may_update_now(mode, true),
    )?;
    let FirmwareAction::Available {
        installed,
        available,
        artifact,
        ..
    } = action
    else {
        return Ok(FirmwareUpdateOutcome::Refused {
            reasons: vec![format!(
                "There is no firmware update to install ({action:?})"
            )],
        });
    };

    // Step 2. Before a single byte is written to the pad, this PC has its
    // counters. A pad that comes back blank is then recoverable.
    match other_protocol {
        None => {
            info!("Syncing counters to this PC before flashing the pad");
            crate::sync::perform_sync(state, storage, device, pending_ops)
                .await
                .map_err(|e| FirmwareUpdateError::Sync(e.to_string()))?;
        }
        // Its counters cannot be asked for in a protocol this app does not
        // speak. They stay in the pad's own storage, which an app update
        // does not touch, and are synced once it speaks ours.
        Some(protocol) => {
            info!("The pad speaks protocol {protocol}: flashing it without a counter sync first")
        }
    }

    // Step 3. Download, then verify the hash the signed manifest gave, then
    // verify the image is actually for this chip.
    let client = opad_update::client::UpdateClient::for_artifacts()?;
    let bytes = client.fetch_artifact(&artifact).await?;
    let staging = opad_model::paths::state_dir()
        .map_err(|e| UpdateError::Io(std::io::Error::other(e.to_string())))?
        .join("updates");
    let target = staging.join("opad-firmware.bin");
    // stage_bytes checks the SHA-256 and refuses to hand back a file that does
    // not match, so nothing unverified ever reaches the disk under this name.
    let staged =
        opad_update::download::stage_bytes(&target, &bytes, &artifact.sha256, &artifact.url)?;
    flash::check_esp32s3_image(&bytes).map_err(|e| {
        UpdateError::Http(format!(
            "The signed manifest's firmware image is not one this pad can run: {e}"
        ))
    })?;
    staged.install_to(&target)?;

    // The sync and the download took seconds, and a map may have started in
    // them. Flashing reboots the pad and takes the keyboard away, so the
    // checks from step 1 are made again at the last moment (§U-0.1).
    if let Err(reason) = still_safe_to_flash(state) {
        let _ = std::fs::remove_file(&target);
        warn!("Firmware flash abandoned before writing anything: {reason}");
        return Err(FirmwareUpdateError::NoLongerSafe(reason));
    }

    let result = flash_and_verify(
        VerifiedImage {
            path: &target,
            bytes: &bytes,
        },
        &installed,
        &available,
        device_id.as_deref(),
        running_partition.as_deref(),
        state,
        device,
    )
    .await;
    // The image is a megabyte and has done its job either way; §W2-3 should
    // not inherit it as something to clean up.
    let _ = std::fs::remove_file(&target);
    result
}

/// [`DaemonState::flash`] held by this firmware update, given back on drop so
/// no early return or error can leave the pad claimed.
struct FlashClaim<'a>(&'a Arc<Mutex<DaemonState>>);

impl<'a> FlashClaim<'a> {
    fn take(state: &'a Arc<Mutex<DaemonState>>) -> Option<Self> {
        let mut st = state.lock();
        if st.flash.is_some() {
            return None;
        }
        st.flash = Some(crate::runtime::FlashHolder::FirmwareUpdate);
        Some(Self(state))
    }
}

impl Drop for FlashClaim<'_> {
    fn drop(&mut self) {
        self.0.lock().flash = None;
    }
}

/// The step-1 conditions that can change while the image downloads
fn still_safe_to_flash(state: &Arc<Mutex<DaemonState>>) -> Result<(), String> {
    let st = state.lock();
    match may_update_now(st.mode, true) {
        Ok(()) => {}
        Err(DeferReason::Playing | DeferReason::Cooldown) => {
            return Err("A map started while the update was downloading".to_string())
        }
        Err(defer) => return Err(capitalise(&defer.to_string())),
    }
    if let Some(reason) = st.pad_guard() {
        return Err(reason.to_string());
    }
    if !target(&st).connected {
        return Err("The pad disconnected".to_string());
    }
    Ok(())
}

/// A firmware image that passed the signed hash: its bytes, and the file
/// they were written to for espflash
struct VerifiedImage<'a> {
    path: &'a std::path::Path,
    bytes: &'a [u8],
}

async fn flash_and_verify<D: DeviceLink>(
    image: VerifiedImage<'_>,
    installed: &str,
    available: &str,
    device_id: Option<&str>,
    running: Option<&str>,
    state: &Arc<Mutex<DaemonState>>,
    device: &D,
) -> Result<FirmwareUpdateOutcome, FirmwareUpdateError> {
    // Step 4a. A pad that takes the image over its own connection gets it
    // there: it stays a keyboard and shows its update animation while it
    // writes the slot it is not running, then restarts into it on trial
    if device.capabilities().ota_chunk_max > 0 {
        // The bytes that were verified, not the file read back from disk:
        // nothing can change in between (D3-13). The file is for espflash.
        let bytes = image.bytes;
        let events = device.subscribe();
        info!("Sending the firmware over USB");
        match device
            .update_over_usb(bytes, &|done, total| {
                if done % (128 * 1024) < 4096 || done == total {
                    info!("Firmware over USB: {} of {} KB", done / 1024, total / 1024);
                }
            })
            .await
        {
            Ok(()) => {
                let target = match running {
                    Some("ota_0") => Some("ota_1"),
                    Some("ota_1") => Some("ota_0"),
                    _ => None,
                };
                return verify_back(events, target, installed, available).await;
            }
            Err(opad_device::ota::OtaError::Unsupported) => {}
            Err(e) => return Err(FirmwareUpdateError::OverUsb(e)),
        }
    }

    // Step 4. Windows serial handles are exclusive, so this is a precondition
    // for the flash rather than politeness towards the device loop (§W1-3).
    info!("Releasing the serial port for the firmware flash");
    if !device.pause_and_release(Duration::from_secs(2)).await {
        device.resume();
        return Err(FirmwareUpdateError::PortNotReleased);
    }
    state.lock().device_connected = false;
    let app_port = device.port().or_else(opad_device::find_target_port);

    // Step 5. The app image beside the running one, which stays as the
    // fallback (flash::plan_app_update), and nothing else.
    let scratch = image.path.parent().unwrap_or(std::path::Path::new("."));
    let plan = match flash::plan_app_update(image.path, running, scratch) {
        Ok(plan) => plan,
        Err(e) => {
            // Nothing written yet: the pad is still the keyboard it was
            device.resume();
            return Err(e.into());
        }
    };
    let flashed = flash::flash(&plan.images, app_port.as_deref(), device_id, &|m| {
        info!("{m}")
    })
    .await;

    // Step 6. Whatever happened, the device loop gets its port back: if the
    // write failed the pad may still be a working keyboard on the old image,
    // and refusing to talk to it again would help nobody.
    let events = device.subscribe();
    device.resume();
    flashed?;
    verify_back(events, plan.target_slot, installed, available).await
}

/// Step 7: the pad has to come back, from the slot it was given, running the
/// version it was given
async fn verify_back(
    mut events: tokio::sync::broadcast::Receiver<opad_device::DeviceEvent>,
    target_slot: Option<&str>,
    installed: &str,
    available: &str,
) -> Result<FirmwareUpdateOutcome, FirmwareUpdateError> {
    let reconnected = tokio::time::timeout(RECONNECT_TIMEOUT, async {
        loop {
            match events.recv().await {
                Ok(opad_device::DeviceEvent::Connected(info, _)) => return Some(info),
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => return None,
            }
        }
    })
    .await;

    let Ok(Some(info)) = reconnected else {
        warn!("The pad did not come back after the firmware flash");
        return Err(FirmwareUpdateError::NoReconnect(RECONNECT_TIMEOUT));
    };

    if let (Some(target), Some(back)) = (target_slot, info.running_partition.as_deref()) {
        if back != target {
            warn!("The pad rejected the image written to {target} and is back on {back}");
            return Err(FirmwareUpdateError::RolledBack(back.to_string()));
        }
    }

    if info.firmware_version != available {
        warn!(
            "The pad came back running {} after being flashed with {}",
            info.firmware_version, available
        );
        return Err(FirmwareUpdateError::WrongVersionBack {
            expected: available.to_string(),
            found: info.firmware_version.clone(),
        });
    }

    info!(
        "Firmware updated from {} to {} (running from {})",
        installed,
        available,
        info.running_partition.as_deref().unwrap_or("unknown")
    );
    Ok(FirmwareUpdateOutcome::Installed {
        from: installed.to_string(),
        to: available.to_string(),
        info,
    })
}

/// These sentences are shown straight to a person, one per line.
fn capitalise(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opad_model::{CounterState, RuntimeMode};

    fn state_with(mode: RuntimeMode, connected: bool, firmware: &str) -> Arc<Mutex<DaemonState>> {
        let controller = crate::runtime::RuntimeController::new(
            opad_model::DeviceConfig::default(),
            Some(DeviceInfo {
                key_count: 2,
                input_module: Default::default(),
                device_id: "OPAD-TEST".to_string(),
                board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
                firmware_version: firmware.to_string(),
                protocol_version: 1,
                running_partition: Some("ota_0".to_string()),
                he_input: false,
                he_calibration: false,
            }),
            CounterState::default(),
            Default::default(),
            None,
            Vec::new(),
            std::time::Instant::now(),
        );
        let mut st = controller.state.clone();
        st.mode = mode;
        st.device_connected = connected;
        Arc::new(Mutex::new(st))
    }

    fn manifest(version: &str) -> ReleaseManifest {
        use opad_update::manifest::{Artifact, ArtifactKind, Component};
        let mut components = std::collections::BTreeMap::new();
        components.insert(
            opad_update::FIRMWARE.to_string(),
            Component {
                version: version.to_string(),
                upstream_tag: None,
                notes: None,
                artifacts: vec![Artifact {
                    target: opad_update::firmware::FIRMWARE_TARGET.to_string(),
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
            schema: 1,
            generated: "2026-09-17T00:00:00Z".to_string(),
            components,
            ..Default::default()
        }
    }

    #[test]
    fn an_offer_carries_the_consent_wording_and_the_running_slot() {
        let st = state_with(RuntimeMode::Idle, true, "1.0.0");
        let offer = offer(Some(&manifest("1.1.0")), &st, true, true);
        assert_eq!(offer.installed.as_deref(), Some("1.0.0"));
        assert_eq!(offer.available.as_deref(), Some("1.1.0"));
        assert_eq!(offer.running_partition.as_deref(), Some("ota_0"));
        assert!(offer.blockers.is_empty());
        let text = offer.consent_text.expect("an offer must say what it costs");
        assert!(text.contains("Do not unplug"));
        assert!(offer.outage_seconds > 0);
    }

    #[test]
    fn a_pad_on_ota_1_after_an_update_is_offered_the_next_one_into_ota_0() {
        let st = state_with(RuntimeMode::Idle, true, "1.0.0");
        if let Some(info) = st.lock().device_info.as_mut() {
            info.running_partition = Some("ota_1".to_string());
        }
        let offer = offer(Some(&manifest("1.1.0")), &st, true, true);
        assert_eq!(offer.running_partition.as_deref(), Some("ota_1"));
        assert!(offer.blockers.is_empty(), "{:?}", offer.blockers);
        assert_eq!(offer.available.as_deref(), Some("1.1.0"));

        // What install() then writes: the slot the pad is not running
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("opad-firmware.bin");
        let plan =
            flash::plan_app_update(&image, offer.running_partition.as_deref(), dir.path()).unwrap();
        assert_eq!(plan.target_slot, Some("ota_0"));
        assert_eq!(plan.images[0], (flash::APP_PARTITION_OFFSET, image));
        assert_eq!(plan.images[1].0, flash::OTADATA_OFFSET);
    }

    #[test]
    fn an_offer_made_mid_map_lists_that_as_the_blocker_and_offers_nothing() {
        let st = state_with(RuntimeMode::Playing, true, "1.0.0");
        let offer = offer(Some(&manifest("1.1.0")), &st, true, true);
        assert!(offer.available.is_none(), "nothing is offered mid-map");
        assert!(offer.consent_text.is_none());
        assert_eq!(offer.blockers.len(), 1);
        assert!(
            offer.blockers[0].contains("map ends"),
            "{:?}",
            offer.blockers
        );
    }

    #[test]
    fn an_offer_without_a_manifest_still_explains_itself() {
        let st = state_with(RuntimeMode::Idle, false, "1.0.0");
        let offer = offer(None, &st, true, true);
        assert!(offer.available.is_none());
        assert!(
            offer.blockers.iter().any(|b| b.contains("not connected")),
            "{:?}",
            offer.blockers
        );
    }

    #[test]
    fn an_up_to_date_pad_is_offered_nothing_but_is_not_an_error() {
        let st = state_with(RuntimeMode::Idle, true, "1.1.0");
        let offer = offer(Some(&manifest("1.1.0")), &st, true, true);
        assert!(offer.available.is_none());
        assert!(offer.consent_text.is_none());
        assert!(offer.blockers.is_empty());
    }

    #[test]
    fn the_last_moment_check_stops_a_flash_once_a_map_has_started() {
        let st = state_with(RuntimeMode::Idle, true, "1.0.0");
        assert!(still_safe_to_flash(&st).is_ok());
        for mode in [RuntimeMode::Playing, RuntimeMode::Cooldown] {
            st.lock().mode = mode;
            let reason = still_safe_to_flash(&st).unwrap_err();
            assert!(reason.contains("map started"), "{reason}");
        }
        st.lock().mode = RuntimeMode::Sync;
        assert!(still_safe_to_flash(&st).is_err());
        st.lock().mode = RuntimeMode::Idle;
        st.lock().device_connected = false;
        assert!(still_safe_to_flash(&st).is_err());
    }

    #[test]
    fn a_foreign_pad_is_neither_offered_nor_flashed() {
        let st = state_with(RuntimeMode::Idle, true, "1.0.0");
        st.lock().foreign_pad = true;
        assert!(still_safe_to_flash(&st)
            .unwrap_err()
            .contains("another install"));
        let offer = offer(Some(&manifest("1.1.0")), &st, true, true);
        assert!(
            offer.blockers.iter().any(|b| b.contains("another install")),
            "{:?}",
            offer.blockers
        );
    }

    #[test]
    fn a_pad_speaking_another_protocol_is_still_offered_its_firmware_update() {
        // Nothing connected as far as the rest of the daemon goes, and the
        // pad it knew before ran something else
        let st = state_with(RuntimeMode::Idle, false, "1.1.0");
        st.lock().incompatible = Some(opad_model::IncompatibleDevice {
            firmware_version: "0.9.0".to_string(),
            protocol_version: 0,
            device_id: "OPAD-OLD".to_string(),
            board_profile: "waveshare_esp32s3_touch_lcd_2".to_string(),
            running_partition: Some("ota_1".to_string()),
        });

        let offer = offer(Some(&manifest("1.1.0")), &st, true, true);
        assert_eq!(offer.installed.as_deref(), Some("0.9.0"));
        assert_eq!(offer.available.as_deref(), Some("1.1.0"));
        assert_eq!(offer.running_partition.as_deref(), Some("ota_1"));
        assert!(offer.blockers.is_empty(), "{:?}", offer.blockers);
        assert!(offer.consent_text.is_some());
        // Only when a person asks: the daemon cannot tell whether it is in use
        assert!(!offer.auto);
        assert!(!may_install_unasked(&st.lock()));
        assert!(still_safe_to_flash(&st).is_ok());

        // Not mid-map, like any other pad
        st.lock().mode = RuntimeMode::Playing;
        assert!(still_safe_to_flash(&st).is_err());
        st.lock().mode = RuntimeMode::Idle;

        // Unplugged: back to "not connected"
        st.lock().incompatible = None;
        assert!(still_safe_to_flash(&st).is_err());
    }

    #[test]
    fn blockers_are_shown_as_sentences_starting_with_a_capital() {
        let st = state_with(RuntimeMode::Cooldown, false, "1.0.0");
        let offer = offer(Some(&manifest("1.1.0")), &st, false, true);
        assert!(!offer.blockers.is_empty());
        for b in &offer.blockers {
            let first = b.chars().next().unwrap();
            assert!(first.is_uppercase(), "{b}");
        }
    }
}

#[cfg(test)]
mod auto_tests {
    use super::{unused_long_enough, AUTO_IDLE};
    use std::time::Duration;

    #[test]
    fn it_waits_for_thirty_minutes_without_a_press_and_a_sleeping_screen() {
        let min = |m: u64| Some(Duration::from_secs(m * 60));
        // Used recently: wait, whatever the screen does
        assert!(unused_long_enough(min(29), 600, true).is_some());
        assert!(unused_long_enough(Some(Duration::ZERO), 600, true).is_some());
        // 30 min without a press, screen asleep (no touch either): now
        assert_eq!(unused_long_enough(Some(AUTO_IDLE), 600, true), None);
        assert_eq!(unused_long_enough(min(90), 600, true), None);
        // ...but a screen that is on may mean someone is touching it
        assert!(unused_long_enough(min(90), 600, false).is_some());
        // A screen that never sleeps says nothing about touches
        assert_eq!(unused_long_enough(min(31), 0, false), None);
        // Never seen: never
        assert!(unused_long_enough(None, 600, true).is_some());
    }
}
