use crate::args::Part;
use crate::output::{confirm, emit, json_mode, refusal, rejected, say, unwrapped, Fault};
use anyhow::{bail, Result};
use opad_ipc::{send_request, IpcRequest, IpcResponse, IpcStream};
use std::time::Duration;

/// `update check`
pub(crate) async fn check(conn: &mut IpcStream) -> Result<()> {
    check_for_updates(conn).await?;
    show_update_status(conn).await
}

/// `update channel`: follow another one, or show the one followed
pub(crate) async fn channel(conn: &mut IpcStream, channel: Option<String>) -> Result<()> {
    match channel {
        Some(channel) => {
            set_update_channel(conn, channel.clone()).await?;
            say!("✓ Following the {channel} channel; checking it now");
            emit(serde_json::json!({ "ok": true, "channel": channel }));
        }
        None => {
            let channel = match send_request(conn, &IpcRequest::GetUpdateStatus).await? {
                IpcResponse::UpdateStatus { channel, .. } => channel,
                IpcResponse::Error(e) => bail!("{}", e),
                other => bail!("Unexpected response from daemon: {:?}", other),
            };
            say!("Channel:          {channel}");
            emit(serde_json::json!({ "channel": channel }));
        }
    }
    Ok(())
}

/// `update auto`
pub(crate) async fn auto(conn: &mut IpcStream, part: Part, on: bool) -> Result<()> {
    let request = IpcRequest::SetUpdateEnabled {
        component: part.component(),
        enabled: on,
    };
    match send_request(conn, &request).await? {
        IpcResponse::ConfigUpdated { .. } => {
            say!(
                "✓ Automatic updates of {} are {}",
                part.label(),
                if on { "on" } else { "off" }
            );
            emit(serde_json::json!({ "ok": true, "automatic": on }));
        }
        IpcResponse::OperationRejected { reason } | IpcResponse::OperationDeferred { reason } => {
            return Err(rejected(reason))
        }
        IpcResponse::Error(e) => bail!("{}", e),
        other => bail!("Unexpected response from daemon: {:?}", other),
    }
    Ok(())
}

/// `update install`
pub(crate) async fn install(conn: &mut IpcStream, part: Part, yes: bool) -> Result<()> {
    match part {
        Part::Firmware => install_firmware(conn, yes).await?,
        Part::App | Part::Tosu => install_update(conn, part).await?,
    }
    Ok(())
}

/// The flags `update` took before it had subcommands
pub(crate) async fn flags(
    conn: &mut IpcStream,
    channel: Option<String>,
    check: bool,
    install: bool,
) -> Result<()> {
    if let Some(channel) = channel {
        set_update_channel(conn, channel).await?;
    }
    if check {
        check_for_updates(conn).await?;
    }
    if install {
        // The status is for a person here; with --json the install's
        // own result is the one answer
        if !json_mode() {
            show_update_status(conn).await?;
        }
        install_update(conn, Part::App).await?;
    } else {
        show_update_status(conn).await?;
    }
    Ok(())
}

/// `update channel <name>`. Changing the channel starts a check of the new one.
async fn set_update_channel(conn: &mut IpcStream, channel: String) -> Result<()> {
    match send_request(conn, &IpcRequest::SetUpdateChannel { channel }).await? {
        IpcResponse::UpdateCheckStarted => Ok(()),
        IpcResponse::OperationRejected { reason } | IpcResponse::OperationDeferred { reason } => {
            Err(rejected(reason))
        }
        IpcResponse::Error(e) => bail!("{}", e),
        other => bail!("Unexpected response from daemon: {:?}", other),
    }
}

/// `update check`: ask for a check of the feed and wait until it has an answer
async fn check_for_updates(conn: &mut IpcStream) -> Result<()> {
    let before = match send_request(conn, &IpcRequest::GetUpdateStatus).await? {
        IpcResponse::UpdateStatus { check_seq, .. } => check_seq,
        IpcResponse::Error(e) => bail!("{}", e),
        other => bail!("Unexpected response from daemon: {:?}", other),
    };
    match send_request(conn, &IpcRequest::CheckForUpdates).await? {
        IpcResponse::UpdateCheckStarted => {}
        IpcResponse::OperationDeferred { reason } => return Err(rejected(reason)),
        IpcResponse::Error(e) => bail!("{}", e),
        other => bail!("Unexpected response from daemon: {:?}", other),
    }
    // The check runs in the daemon's update worker: done once it is not
    // running and a check finished after it was asked for (D6-04). An old
    // error or an unchanged time no longer decide it.
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if let IpcResponse::UpdateStatus {
            checking,
            check_seq,
            ..
        } = send_request(conn, &IpcRequest::GetUpdateStatus).await?
        {
            if !checking && check_seq > before {
                return Ok(());
            }
        }
        if std::time::Instant::now() > deadline {
            bail!("The update check did not finish within 120 s");
        }
    }
}

/// What the three updaters know: the service's update status and the pad's
/// firmware offer, which is None when the service could not give one
async fn update_status(
    conn: &mut IpcStream,
) -> Result<(IpcResponse, Option<opad_ipc::FirmwareOffer>)> {
    let status = send_request(conn, &IpcRequest::GetUpdateStatus).await?;
    if !matches!(status, IpcResponse::UpdateStatus { .. }) {
        bail!("Unexpected response from daemon: {:?}", status);
    }
    let offer = match send_request(conn, &IpcRequest::GetFirmwareUpdate).await {
        Ok(IpcResponse::FirmwareUpdateOffer(offer)) => Some(offer),
        _ => None,
    };
    Ok((status, offer))
}

/// `update status --json`: the update status with the offer under `firmware`
fn update_json(status: &IpcResponse, offer: &Option<opad_ipc::FirmwareOffer>) -> serde_json::Value {
    let mut value = unwrapped(status);
    if let Some(fields) = value.as_object_mut() {
        fields.insert(
            "firmware".into(),
            serde_json::to_value(offer).unwrap_or_default(),
        );
    }
    value
}

/// One updater's lines in `update status`
fn say_component(update: &opad_ipc::ComponentUpdate) {
    say!(
        "Installed:        {}",
        update.installed.as_deref().unwrap_or("unknown")
    );
    let offer = match (&update.available, update.notify_only, update.with_app) {
        (None, _, _) => "none, up to date".to_string(),
        (Some(v), _, true) => format!("{} (comes with OPad's own update)", v),
        (Some(v), true, _) => format!("{} (this install cannot update itself)", v),
        (Some(v), false, _) if update.ready_to_install => format!("{} (ready to install)", v),
        (Some(v), false, _) => v.clone(),
    };
    say!("Available:        {}", offer);
    say!(
        "Automatic:        {}",
        if update.enabled { "on" } else { "off" }
    );
}

/// `update status`: OPad, tosu and the pad's firmware, as the app's Updates
/// tab shows them
pub(crate) async fn show_update_status(conn: &mut IpcStream) -> Result<()> {
    let (status, offer) = update_status(conn).await?;
    if json_mode() {
        emit(update_json(&status, &offer));
        return Ok(());
    }
    let IpcResponse::UpdateStatus {
        app,
        tosu,
        last_check,
        last_error,
        restart_required,
        pending_version,
        channel,
        last_result,
        ..
    } = status
    else {
        bail!("Unexpected response from daemon: {:?}", status);
    };
    println!("=== OPad Updates ===");
    println!("Channel:          {}", channel);
    say_component(&app);
    println!(
        "Last check:       {}",
        last_check.as_deref().unwrap_or("never")
    );
    if let Some(e) = &last_error {
        println!("Last error:       {}", e);
    }
    if let Some(r) = &last_result {
        println!("Last install:     {}", r);
    }
    if restart_required {
        match &pending_version {
            Some(v) => println!("Installed:        {v}, runs the next time OPad starts"),
            None => println!("Restart OPad to run the installed version."),
        }
    }

    println!("\n=== tosu ===");
    say_component(&tosu);

    println!("\n=== Pad firmware ===");
    match offer {
        Some(offer) => {
            println!(
                "Installed:        {}",
                offer.installed.as_deref().unwrap_or("unknown (no pad?)")
            );
            println!(
                "Available:        {}",
                offer.available.as_deref().unwrap_or("nothing newer")
            );
            println!(
                "Automatic:        {}",
                if offer.auto {
                    format!(
                        "on, once the pad has gone {} min unused",
                        offer.auto_after_minutes
                    )
                } else {
                    "off".to_string()
                }
            );
            if let Some(debug) = offer.debug.as_ref().filter(|d| d.installed) {
                println!(
                    "Debug firmware:   installed, adds latency; \
                     `opadctl update debug-firmware off` goes back"
                );
                if debug.leaving_by_itself {
                    println!(
                        "                  two versions behind: OPad installs the normal \
                         firmware once the pad is unused"
                    );
                } else if let Some(newer) = &debug.held_back {
                    println!(
                        "                  {newer} is out; the version after it ends the \
                         debug firmware"
                    );
                }
            }
            if offer.available.is_some() {
                for blocker in &offer.blockers {
                    println!("  ⚠ {}", blocker);
                }
            }
        }
        None => println!("Installed:        unknown (the service gave no answer)"),
    }
    Ok(())
}

/// `update install app` or `tosu`
async fn install_update(conn: &mut IpcStream, part: Part) -> Result<()> {
    let update = match send_request(conn, &IpcRequest::GetUpdateStatus).await? {
        IpcResponse::UpdateStatus { app, tosu, .. } => {
            if part == Part::App {
                app
            } else {
                tosu
            }
        }
        IpcResponse::Error(e) => bail!("{}", e),
        other => bail!("Unexpected response from daemon: {:?}", other),
    };
    // OPad's own update is downloaded first and installed from disk. tosu's
    // is fetched by the install itself, so it only needs to exist.
    let ready = match part {
        Part::App => update.ready_to_install,
        _ => update.available.is_some() && !update.with_app,
    };
    if !ready {
        return Err(rejected(format!(
            "There is no update of {} ready to install (run opadctl update check)",
            part.label()
        )));
    }
    let request = IpcRequest::InstallUpdate {
        component: part.component(),
    };
    match send_request(conn, &request).await? {
        IpcResponse::UpdateStarted { .. } => {
            let version = update.available.as_deref().unwrap_or("?");
            match part {
                Part::App => say!("✓ Installing OPad {version}; OPad restarts when it is done"),
                _ => say!("✓ Updating {} to {version}", part.label()),
            }
            emit(serde_json::json!({ "ok": true, "version": update.available }));
            Ok(())
        }
        IpcResponse::OperationRejected { reason } | IpcResponse::OperationDeferred { reason } => {
            Err(rejected(reason))
        }
        IpcResponse::Error(e) => bail!("{}", e),
        other => bail!("Unexpected response from daemon: {:?}", other),
    }
}

/// `update install firmware`: flash the pad from the signed release manifest
/// (§U-3b)
async fn install_firmware(conn: &mut IpcStream, yes: bool) -> Result<()> {
    let offer = match send_request(conn, &IpcRequest::GetFirmwareUpdate).await? {
        IpcResponse::FirmwareUpdateOffer(o) => o,
        IpcResponse::Error(e) => bail!("{}", e),
        other => bail!("Unexpected response from daemon: {:?}", other),
    };

    say!("=== OPad Firmware ===");
    say!(
        "Installed:        {}",
        offer.installed.as_deref().unwrap_or("unknown (no pad?)")
    );
    say!(
        "Running Slot:     {}",
        offer
            .running_partition
            .as_deref()
            .unwrap_or("unknown (firmware predates the OTA layout)")
    );

    for blocker in &offer.blockers {
        say!("  ⚠ {}", blocker);
    }

    let Some(available) = offer.available.as_deref() else {
        say!("Available:        nothing newer");
        emit(serde_json::json!({ "ok": true, "updated": false, "installed": offer.installed }));
        return Ok(());
    };
    say!("Available:        {}", available);
    if let Some(notes) = &offer.notes {
        say!("Notes:            {}", notes);
    }
    if !offer.blockers.is_empty() {
        let message = format!(
            "The pad cannot be flashed right now: {}",
            offer.blockers.join(" ")
        );
        return Err(refusal(conn, Fault::Rejected, message).await);
    }

    // §U-3b: explicit consent every time. --yes is the person saying so
    // in a script; it is not a way of skipping the decision.
    if let Some(text) = &offer.consent_text {
        say!();
        say!("{}", text);
    }
    if !yes
        && !confirm(
            "\nFlash the pad now? [y/N]: ",
            "A firmware update needs confirmation. Re-run with --yes.",
        )?
    {
        say!("Cancelled. Nothing was written to the pad.");
        emit(serde_json::json!({ "ok": true, "updated": false, "installed": offer.installed }));
        return Ok(());
    }

    say!("Flashing. Do not unplug the pad.");
    flash_and_report(conn, IpcRequest::InstallFirmwareUpdate { confirm: true }).await
}

/// `update debug-firmware on|off`: the debug build of the published firmware,
/// or the normal one from a pad on a debug build
pub(crate) async fn switch_firmware_build(
    conn: &mut IpcStream,
    debug: bool,
    yes: bool,
) -> Result<()> {
    let offer = match send_request(conn, &IpcRequest::GetFirmwareUpdate).await? {
        IpcResponse::FirmwareUpdateOffer(o) => o,
        IpcResponse::Error(e) => bail!("{}", e),
        other => bail!("Unexpected response from daemon: {:?}", other),
    };
    let Some(build) = offer.debug.clone() else {
        bail!("The OPad service predates the debug firmware; update OPad first");
    };

    say!("=== OPad Debug Firmware ===");
    say!(
        "Installed:        {}{}",
        offer.installed.as_deref().unwrap_or("unknown (no pad?)"),
        if build.installed { " (debug)" } else { "" }
    );
    for blocker in &offer.blockers {
        say!("  ⚠ {}", blocker);
    }

    // Asking for the build the pad already runs is not a failure
    if debug == build.installed {
        if let (true, Some(newer)) = (build.installed, &build.held_back) {
            say!("Firmware {newer} is out; the version after it ends the debug firmware.");
        }
        say!(
            "{}",
            if debug {
                "The pad already runs the debug firmware."
            } else {
                "The pad already runs the normal firmware."
            }
        );
        emit(serde_json::json!({ "ok": true, "updated": false, "installed": offer.installed }));
        return Ok(());
    }
    let available = if debug { &build.install } else { &build.leave };
    let Some(available) = available else {
        let reason = build
            .unavailable
            .clone()
            .unwrap_or_else(|| "It is not on offer for this pad right now".to_string());
        return Err(refusal(conn, Fault::Rejected, reason).await);
    };
    say!("Would install:    {}", available);
    if !offer.blockers.is_empty() {
        let message = format!(
            "The pad cannot be flashed right now: {}",
            offer.blockers.join(" ")
        );
        return Err(refusal(conn, Fault::Rejected, message).await);
    }
    let consent = if debug {
        &build.install_consent
    } else {
        &build.leave_consent
    };
    if let Some(text) = consent {
        say!();
        say!("{}", text);
    }
    if !yes
        && !confirm(
            "\nFlash the pad now? [y/N]: ",
            "Changing the pad's firmware needs confirmation. Re-run with --yes.",
        )?
    {
        say!("Cancelled. Nothing was written to the pad.");
        emit(serde_json::json!({ "ok": true, "updated": false, "installed": offer.installed }));
        return Ok(());
    }

    say!("Flashing. Do not unplug the pad.");
    flash_and_report(
        conn,
        IpcRequest::SwitchFirmwareBuild {
            debug,
            confirm: true,
        },
    )
    .await
}

/// Sends a request that flashes the pad and reports how it came back
async fn flash_and_report(conn: &mut IpcStream, request: IpcRequest) -> Result<()> {
    match send_request(conn, &request).await? {
        IpcResponse::FirmwareUpdateFinished {
            from,
            to,
            running_partition,
            protocol_version,
            compatible,
            ..
        } => {
            say!("✓ Firmware updated from {} to {}", from, to);
            say!(
                "  Running Slot:     {}",
                running_partition.as_deref().unwrap_or("unknown")
            );
            if !compatible {
                say!("  ⚠ WARNING: the pad reports protocol version {} which this host does not speak!", protocol_version);
            }
            emit(serde_json::json!({
                "ok": true,
                "updated": true,
                "from": from,
                "to": to,
                "running_slot": running_partition,
                "compatible": compatible,
            }));
            Ok(())
        }
        IpcResponse::OperationRejected { reason } => {
            Err(refusal(conn, Fault::Rejected, format!("Rejected: {reason}")).await)
        }
        IpcResponse::Error(e) => bail!("{}", e),
        other => bail!("Unexpected response from daemon: {:?}", other),
    }
}
