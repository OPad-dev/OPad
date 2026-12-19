use crate::args::{BootloaderArgs, FlashArgs, RecoverArgs};
use crate::output::{emit, rejected, say};
use anyhow::{bail, Context, Result};
use opad_device::app_flash;
use opad_device::flash::{self, APP_PARTITION_OFFSET};
use opad_ipc::{send_request, IpcRequest, IpcResponse, IpcStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// `pad flash`. `stream` is None when no daemon answered: the pad is then
/// flashed without one.
pub(crate) async fn flash(
    stream: &mut Option<IpcStream>,
    FlashArgs {
        firmware,
        port,
        full,
    }: FlashArgs,
) -> Result<()> {
    let images = resolve_flash_set(&firmware, full)?;
    // The app image is always the last of the set, and it is the one
    // whose header has to match this board
    let (_, app_image) = images.last().cloned().expect("flash set is never empty");
    flash::check_esp32s3_image_file(&app_image)
        .map_err(|e| anyhow::anyhow!("{}: {}", app_image.display(), e))?;

    // A pad that takes the image over its own connection gets it
    // there: it stays a keyboard and shows its update animation. Any
    // other is flashed through the bootloader.
    if !full && port.is_none() {
        if let Some(s) = stream.as_mut() {
            if flash_over_usb(s, &app_image).await? == UsbFlash::Done {
                return Ok(());
            }
        }
    }

    if !full {
        return flash_app(stream.as_mut(), &app_image, port).await;
    }

    for (offset, path) in &images {
        say!("  {:#08x}  {}", offset, path.display());
    }

    let app_port = prepare_flash(stream.as_mut(), port).await?;
    let interrupt = resume_on_interrupt(stream.is_some());
    let result = flash::flash(&images, app_port.as_deref(), None, &|m| say!("{m}")).await;
    // Always hand the port back to the daemon. After a failure the pad
    // is not coming back as the app, so resume without the 15 s
    // verification wait and show the real error straight away.
    if result.is_err() {
        resume_device(stream.as_mut()).await;
        release(&interrupt);
    }
    result?;
    let finish_resp = finish_flash(stream.as_mut()).await;
    release(&interrupt);

    match finish_resp {
        Some(IpcResponse::FlashFinished {
            firmware_version,
            protocol_version,
            compatible,
        }) => print_flash_success(&firmware_version, protocol_version, compatible),
        // The same outcome as the no-daemon branch below, so the same
        // exit status: a script must not read a pad that never came
        // back as success
        Some(IpcResponse::Error(e)) => bail!(
            "Firmware was written, but post-flash verification failed: {}. \
             See docs/recovery.md.",
            e
        ),
        // No daemon to verify through, so watch the pad re-enumerate
        // as the app ourselves — the last step flash_board.sh did
        None => {
            match flash::wait_for_port(opad_device::find_target_port, Duration::from_secs(15)).await
            {
                Some(p) => {
                    say!("✓ Flash succeeded! The pad came back on {}", p);
                    emit(serde_json::json!({ "ok": true, "port": p }));
                }
                None => bail!(
                    "Firmware was written, but the pad did not come back as the OPad app \
                 within 15s. Run `opadctl recover` and replug it; see docs/recovery.md."
                ),
            }
        }
        Some(other) => bail!(
            "Firmware was written, but the daemon answered the verification with \
             {other:?}. See docs/recovery.md."
        ),
    }
    Ok(())
}

/// `pad recover`
pub(crate) async fn recover(args: RecoverArgs) -> Result<()> {
    let port = write_release(args).await?;
    emit(serde_json::json!({ "ok": true, "port": port }));
    Ok(())
}

/// Writes a whole release to a pad caught as it boots; the port it came back on
pub(crate) async fn write_release(
    RecoverArgs { firmware, timeout }: RecoverArgs,
) -> Result<String> {
    let images = resolve_flash_set(&firmware, true)?;
    let (_, app_image) = images.last().expect("flash set is never empty");
    flash::check_esp32s3_image_file(app_image)
        .map_err(|e| anyhow::anyhow!("{}: {}", app_image.display(), e))?;
    for (offset, path) in &images {
        say!("  {:#08x}  {}", offset, path.display());
    }
    say!("Unplug the pad's USB cable and plug it back in (waiting {timeout} s)...");
    let result = tokio::task::spawn_blocking(move || {
        flash::recover(&images, Duration::from_secs(timeout), &|m| say!("{m}"))
    })
    .await?;
    result?;
    match flash::wait_for_port(opad_device::find_target_port, Duration::from_secs(15)).await {
        Some(p) => {
            say!("✓ Recovered: the pad came back as OPad on {p}");
            Ok(p)
        }
        None => bail!(
            "The firmware was written, but the pad did not come back as the OPad app within 15 s"
        ),
    }
}

/// `pad bootloader`
pub(crate) async fn bootloader(
    stream: &mut Option<IpcStream>,
    BootloaderArgs { port }: BootloaderArgs,
) -> Result<()> {
    let app_port = prepare_flash(stream.as_mut(), port).await?;
    let interrupt = resume_on_interrupt(stream.is_some());
    let result = flash::enter_bootloader(app_port.as_deref(), None).await;
    // The daemon only opens the app port (303a:8415), so resuming now cannot
    // interfere with the bootloader; it reconnects once the app is flashed.
    // No FinishFlash: the pad is meant to stay in the bootloader, so a
    // wait for it to come back as the app could only time out.
    resume_device(stream.as_mut()).await;
    release(&interrupt);
    let boot_port = result?;
    say!("✓ Device is in ROM download mode on {}", boot_port);
    emit(serde_json::json!({ "ok": true, "port": boot_port }));
    Ok(())
}

/// Ask the daemon to release the serial port. Returns the app port to trigger,
/// or None if the device is already sitting in the ROM bootloader.
///
/// This is the whole of §W1-3's "the daemon must release the COM port": a
/// Windows serial handle is exclusive (serialport opens with `share_mode = 0`),
/// so a daemon still holding it does not merely slow the flash down, it fails
/// it. The daemon drops the handle before it clears `is_port_open`, so once
/// `ReadyForFlash` comes back the port really is free.
async fn prepare_flash(
    stream: Option<&mut IpcStream>,
    explicit_port: Option<String>,
) -> Result<Option<String>> {
    let Some(stream) = stream else {
        return Ok(explicit_port.or_else(opad_device::find_target_port));
    };
    say!("Asking opad-daemon to release the serial port...");
    match send_request(stream, &IpcRequest::PrepareFlash).await? {
        IpcResponse::ReadyForFlash { port } => Ok(explicit_port
            .or(port)
            .or_else(opad_device::find_target_port)),
        IpcResponse::OperationRejected { reason } => {
            Err(rejected(format!("Rejected by daemon: {reason}")))
        }
        other => bail!("Unexpected response from daemon: {:?}", other),
    }
}

/// The slot the pad runs from, as the daemon last heard it. `None` without a
/// daemon, a pad, or firmware that reports it.
async fn running_slot(stream: Option<&mut IpcStream>) -> Option<String> {
    match send_request(stream?, &IpcRequest::GetStatus).await.ok()? {
        IpcResponse::Status {
            device_connected: true,
            device_info: Some(info),
            ..
        } => info.running_partition,
        _ => None,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum UsbFlash {
    /// Written over USB, and the pad is back running it
    Done,
    /// The pad (or no pad) is flashed through the bootloader; nothing was sent
    Unavailable,
}

async fn flash_over_usb(stream: &mut IpcStream, image: &Path) -> Result<UsbFlash> {
    let image = std::fs::canonicalize(image).unwrap_or_else(|_| image.to_path_buf());
    say!("Sending the firmware to the pad over USB; it keeps working meanwhile...");
    let request = IpcRequest::FlashOverUsb {
        image: image.display().to_string(),
    };
    match send_request(stream, &request).await {
        Ok(IpcResponse::FlashOverUsbFinished {
            firmware_version,
            running_partition,
            protocol_version,
            compatible,
        }) => {
            if let Some(slot) = running_partition {
                say!("The pad restarted into {slot}");
            }
            print_flash_success(&firmware_version, protocol_version, compatible);
            Ok(UsbFlash::Done)
        }
        Ok(IpcResponse::UsbFlashUnavailable { reason }) => {
            say!("Not over USB ({reason}): using the bootloader");
            Ok(UsbFlash::Unavailable)
        }
        Ok(IpcResponse::Error(e)) => bail!("{e}"),
        Ok(IpcResponse::OperationRejected { reason }) => bail!("{reason}"),
        Ok(other) => bail!("Unexpected response from daemon: {other:?}"),
        // The daemon is this same version (the handshake makes sure), so a
        // dropped connection is a fault, not a daemon that predates the
        // request: the pad's state is unknown and is not flashed over
        Err(e) => Err(anyhow::Error::new(e).context("The daemon did not answer the USB flash")),
    }
}

fn print_flash_success(firmware_version: &str, protocol_version: u32, compatible: bool) {
    say!("✓ Flash succeeded!");
    say!("  Firmware Version: {}", firmware_version);
    say!("  Protocol Version: {}", protocol_version);
    emit(serde_json::json!({
        "ok": true,
        "firmware_version": firmware_version,
        "protocol_version": protocol_version,
        "compatible": compatible,
    }));
    if !compatible {
        say!(
            "  ⚠ WARNING: Device reported protocol version {} which is incompatible with host!",
            protocol_version
        );
    }
}

/// An app update (opad_device::app_flash): the image goes beside the
/// running one, which stays as the fallback, and the slot the pad comes back
/// on is the verdict. Through the daemon when one runs; otherwise the pad is
/// asked directly.
async fn flash_app(
    stream: Option<&mut IpcStream>,
    app_image: &Path,
    port: Option<String>,
) -> Result<()> {
    // A directory of this run's own for the generated otadata, not a fixed
    // name in the shared /tmp (D1-14); kept until the flash ends
    let scratch = tempfile::Builder::new()
        .prefix("opadctl-flash-")
        .tempdir()
        .context("Cannot create a temporary directory for the flash")?;
    let say = |m: &str| say!("{m}");
    let outcome = match stream {
        Some(stream) => {
            let running = running_slot(Some(&mut *stream)).await;
            let mut pad = DaemonFlash {
                stream,
                port,
                interrupt: None,
                refused: None,
            };
            let result = app_flash::install_app(
                app_image,
                running.as_deref(),
                scratch.path(),
                None,
                &mut pad,
                &say,
            )
            .await;
            if let Some(refused) = pad.refused.take() {
                return Err(refused);
            }
            result?
        }
        None => {
            // No daemon to ask: ask the pad itself, so the image goes beside
            // the running one instead of over it (D6-01)
            let app_port = port.clone().or_else(opad_device::find_target_port);
            let running = match app_port {
                Some(app_port) => {
                    tokio::task::spawn_blocking(move || opad_device::running_partition(&app_port))
                        .await
                        .ok()
                        .flatten()
                }
                None => None,
            };
            let mut pad = app_flash::LocalPad { port };
            app_flash::install_app(
                app_image,
                running.as_deref(),
                scratch.path(),
                None,
                &mut pad,
                &say,
            )
            .await?
        }
    };
    match outcome {
        app_flash::Outcome::Updated(back) => {
            match &back.port {
                // Seen on its own port: no daemon told us more
                Some(p) => {
                    say!("✓ Flash succeeded! The pad came back on {}", p);
                    emit(serde_json::json!({ "ok": true, "port": p }));
                }
                None => print_flash_success(
                    &back.firmware_version,
                    back.protocol_version,
                    back.protocol_version == opad_protocol::DEVICE_PROTOCOL_VERSION,
                ),
            }
            if let Some(slot) = &back.running_partition {
                say!("  Running Slot:     {slot}");
            }
            Ok(())
        }
        other => bail!("{}", other.problem().unwrap_or_default()),
    }
}

/// The pad as the daemon holds it: it lends the port (`PrepareFlash`, given
/// back with `ResumeDevice`, and on Ctrl-C), and says when the pad is back
struct DaemonFlash<'a> {
    stream: &'a mut IpcStream,
    port: Option<String>,
    interrupt: Option<Arc<AtomicBool>>,
    /// Why the daemon would not lend the port, with its exit status
    refused: Option<anyhow::Error>,
}

impl app_flash::PortLease for DaemonFlash<'_> {
    async fn take(&mut self) -> std::result::Result<Option<String>, String> {
        match prepare_flash(Some(&mut *self.stream), self.port.clone()).await {
            Ok(port) => {
                self.interrupt = resume_on_interrupt(true);
                Ok(port)
            }
            Err(e) => {
                let message = e.to_string();
                self.refused = Some(e);
                Err(message)
            }
        }
    }

    async fn give_back(&mut self) {
        resume_device(Some(&mut *self.stream)).await;
        release(&self.interrupt);
    }
}

impl app_flash::PadWatcher for DaemonFlash<'_> {
    async fn wait_back(&mut self, within: Duration) -> Option<app_flash::PadBack> {
        say!("Waiting for the pad to come back with the new firmware...");
        let deadline = tokio::time::Instant::now() + within;
        while tokio::time::Instant::now() < deadline {
            if let Ok(IpcResponse::Status {
                device_connected: true,
                device_info: Some(info),
                ..
            }) = send_request(&mut *self.stream, &IpcRequest::GetStatus).await
            {
                return Some(app_flash::PadBack {
                    running_partition: info.running_partition,
                    firmware_version: info.firmware_version,
                    protocol_version: info.protocol_version,
                    port: None,
                });
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        None
    }
}

/// Hand the port back to the daemon and let it verify what is now running.
/// `None` means there was no daemon to hand it back to.
async fn finish_flash(stream: Option<&mut IpcStream>) -> Option<IpcResponse> {
    let stream = stream?;
    say!("Resuming daemon device communication and verifying new firmware...");
    send_request(stream, &IpcRequest::FinishFlash).await.ok()
}

/// Hand the port back without verifying: the pad is not expected back as the
/// app (left in the bootloader, or the flash failed).
async fn resume_device(stream: Option<&mut IpcStream>) {
    let Some(stream) = stream else {
        return;
    };
    match send_request(stream, &IpcRequest::ResumeDevice).await {
        Ok(IpcResponse::DeviceResumed) => {}
        Ok(other) => say!("⚠ Unexpected response from daemon to ResumeDevice: {other:?}"),
        Err(e) => say!(
            "⚠ Could not hand the pad back to opad-daemon ({e}); restart the daemon if the pad stays disconnected"
        ),
    }
}

/// While the daemon has the pad paused for us: on Ctrl-C, hand it back
/// before exiting, instead of leaving it paused. (The daemon also resumes by
/// itself when this process's connection drops; this says what is
/// happening.) Clear the returned flag once the pad is handed
/// back. The watcher stays installed, because a SIGINT handler outlives its
/// task: Ctrl-C keeps exiting the process afterwards, just without a resume.
fn resume_on_interrupt(daemon_paused: bool) -> Option<Arc<AtomicBool>> {
    if !daemon_paused {
        return None;
    }
    let paused = Arc::new(AtomicBool::new(true));
    let watching = paused.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            if watching.load(Ordering::SeqCst) {
                eprintln!("Interrupted; handing the pad back to opad-daemon...");
                match opad_ipc::connect_and_handshake().await {
                    Ok((mut stream, _)) => resume_device(Some(&mut stream)).await,
                    Err(e) => eprintln!(
                        "⚠ Could not reach opad-daemon ({e}); restart it if the pad stays disconnected"
                    ),
                }
            }
            std::process::exit(130);
        }
    });
    Some(paused)
}

/// The pad is back with the daemon: Ctrl-C no longer needs to resume it
fn release(interrupt: &Option<Arc<AtomicBool>>) {
    if let Some(paused) = interrupt {
        paused.store(false, Ordering::SeqCst);
    }
}

/// Which images to write, and where. `full` is the recovery flash that
/// `scripts/flash_board.sh` used to perform: bootloader, partition table and a
/// fresh `otadata` as well as the app, and the asset packs
/// (`opad-assets.bin`, `opad-user.bin`) when they are beside it.
///
/// `path` is the app image, or — with `--full` — an ESP-IDF build directory.
fn resolve_flash_set(path: &Path, full: bool) -> Result<Vec<(u32, PathBuf)>> {
    if !path.exists() {
        bail!("No such file or directory: {}", path.display());
    }

    let (build_dir, app_image) = if path.is_dir() {
        (path.to_path_buf(), path.join("opad-firmware.bin"))
    } else {
        let parent = path.parent().unwrap_or(Path::new("."));
        (parent.to_path_buf(), path.to_path_buf())
    };

    if !app_image.exists() {
        bail!("App image not found: {}", app_image.display());
    }
    if !full {
        return Ok(vec![(APP_PARTITION_OFFSET, app_image)]);
    }

    // Offsets come from firmware/partitions.csv and the ESP-IDF defaults; a
    // full flash that skips the partition table would leave the pad reading the
    // app at the old single-app offset (§U-3a).
    // Two layouts have to work: an ESP-IDF build directory, and the flat set of
    // .bin files a firmware release ships (release-firmware.yml).
    // A recovery flash is usually done from a release, not from a build tree.
    let bootloader = first_existing(&[
        build_dir.join("bootloader").join("bootloader.bin"),
        build_dir.join("bootloader.bin"),
    ]);
    let table = first_existing(&[
        build_dir
            .join("partition_table")
            .join("partition-table.bin"),
        build_dir.join("partition-table.bin"),
    ]);
    let ota_data = first_existing(&[build_dir.join("ota_data_initial.bin")]);

    let (Some(bootloader), Some(table)) = (bootloader, table) else {
        bail!(
            "--full needs bootloader.bin and partition-table.bin next to the app image, \
             and {} has neither an ESP-IDF build layout nor a flat one. Build the \
             firmware with `idf.py build`, or point this at an unpacked release.",
            build_dir.display()
        );
    };

    let mut images = vec![(0x0, bootloader), (0x8000, table)];
    if let Some(ota_data) = ota_data {
        // Only present on the two-slot layout. Writing it points the bootloader
        // back at ota_0, which is where the app image below is going.
        images.push((0xf000, ota_data));
    }
    // Asset packs (scripts/build_asset_pack.py) beside the app image are
    // written too; the table above is the one that has their partitions
    for part in [flash::ASSETS_PARTITION, flash::USER_PARTITION] {
        let pack = build_dir.join(part.file_name);
        if !pack.exists() {
            continue;
        }
        let size = std::fs::metadata(&pack)
            .with_context(|| format!("reading {}", pack.display()))?
            .len();
        if size > u64::from(part.size) {
            bail!(
                "{} is {} bytes; its partition holds {}",
                pack.display(),
                size,
                part.size
            );
        }
        images.push((part.offset, pack));
    }
    images.push((APP_PARTITION_OFFSET, app_image));
    Ok(images)
}

fn first_existing(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|p| p.exists()).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn make_test_file(name: &str, content: &[u8]) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("opadctl-test-{}-{}", std::process::id(), name));
        let mut f = std::fs::File::create(&path).unwrap();
        f.write_all(content).unwrap();
        path
    }

    #[test]
    fn app_only_flash_writes_one_image_at_the_ota_0_offset() {
        let path = make_test_file("app-only.bin", &[0xE9; 32]);
        let set = resolve_flash_set(&path, false).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(set.len(), 1);
        assert_eq!(set[0].0, 0x20000, "the app lives in ota_0 now (§U-3a)");
    }

    #[test]
    fn full_flash_covers_the_bootloader_table_otadata_and_app_in_order() {
        let dir = std::env::temp_dir().join(format!("opadctl-full-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bootloader")).unwrap();
        std::fs::create_dir_all(dir.join("partition_table")).unwrap();
        for f in [
            dir.join("bootloader/bootloader.bin"),
            dir.join("partition_table/partition-table.bin"),
            dir.join("ota_data_initial.bin"),
            dir.join("opad-firmware.bin"),
        ] {
            std::fs::write(&f, [0xE9; 32]).unwrap();
        }

        let set = resolve_flash_set(&dir, true).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        let offsets: Vec<u32> = set.iter().map(|(o, _)| *o).collect();
        // Ascending, and the app last: reset_to_app only runs once every image
        // is down, so a failure part-way leaves the pad in download mode
        assert_eq!(offsets, vec![0x0, 0x8000, 0xf000, 0x20000]);
    }

    #[test]
    fn full_flash_accepts_the_flat_layout_a_release_ships() {
        // A firmware release (release-firmware.yml): no bootloader/ or
        // partition_table/ subdirectories, everything side by side.
        let dir = std::env::temp_dir().join(format!("opadctl-flat-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in [
            "bootloader.bin",
            "partition-table.bin",
            "ota_data_initial.bin",
            "opad-firmware.bin",
        ] {
            std::fs::write(dir.join(f), [0xE9; 32]).unwrap();
        }

        let set = resolve_flash_set(&dir, true).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            set.iter().map(|(o, _)| *o).collect::<Vec<_>>(),
            vec![0x0, 0x8000, 0xf000, 0x20000]
        );
    }

    #[test]
    fn full_flash_writes_asset_packs_found_beside_the_app() {
        let dir = std::env::temp_dir().join(format!("opadctl-packs-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bootloader")).unwrap();
        std::fs::create_dir_all(dir.join("partition_table")).unwrap();
        for f in [
            "bootloader/bootloader.bin",
            "partition_table/partition-table.bin",
            "ota_data_initial.bin",
            "opad-firmware.bin",
            "opad-user.bin",
        ] {
            std::fs::write(dir.join(f), [0xE9; 32]).unwrap();
        }

        let set = resolve_flash_set(&dir, true).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        // No opad-assets.bin here: only the user pack, and the app stays last
        assert_eq!(
            set.iter().map(|(o, _)| *o).collect::<Vec<_>>(),
            vec![0x0, 0x8000, 0xf000, 0x930000, 0x20000]
        );
    }

    #[test]
    fn full_flash_without_a_build_directory_is_refused() {
        // A lone app image in a directory of its own: no bootloader, no table.
        let dir = std::env::temp_dir().join(format!("opadctl-lonely-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("opad-firmware.bin");
        std::fs::write(&path, [0xE9; 32]).unwrap();

        let err = resolve_flash_set(&path, true).unwrap_err();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(err.to_string().contains("bootloader.bin"), "got: {}", err);
    }

    #[test]
    fn full_flash_tolerates_a_build_without_ota_data() {
        // A build of the old single-app layout has no ota_data_initial.bin.
        // Writing the other three is still the right recovery flash.
        let dir = std::env::temp_dir().join(format!("opadctl-noota-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bootloader")).unwrap();
        std::fs::create_dir_all(dir.join("partition_table")).unwrap();
        for f in [
            dir.join("bootloader/bootloader.bin"),
            dir.join("partition_table/partition-table.bin"),
            dir.join("opad-firmware.bin"),
        ] {
            std::fs::write(&f, [0xE9; 32]).unwrap();
        }

        let set = resolve_flash_set(&dir, true).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            set.iter().map(|(o, _)| *o).collect::<Vec<_>>(),
            vec![0x0, 0x8000, 0x20000]
        );
    }
}
