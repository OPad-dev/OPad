use anyhow::Result;
use clap::Parser;
use opad_ipc::IpcStream;
use std::sync::atomic::Ordering;

mod args;
mod backup;
mod counters;
mod doctor;
mod factory;
mod flash;
mod logs;
mod output;
mod pad;
mod stats;
mod status;
mod update;

use args::{Action, Cli};
use output::{daemon, fault_of, json_mode, say, Failure, Fault};

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    output::JSON.store(cli.json, Ordering::Relaxed);
    match run(cli.command.into()).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            let fault = fault_of(&error);
            if json_mode() {
                println!(
                    "{}",
                    serde_json::json!({
                        "ok": false,
                        "kind": fault.name(),
                        "error": format!("{error:#}"),
                    })
                );
            } else {
                eprintln!("Error: {error:#}");
            }
            std::process::ExitCode::from(fault as u8)
        }
    }
}

/// The daemon connection a command runs over. None when it works without one:
/// a flash on a machine whose daemon will not start, and recover.
async fn connect(action: &Action) -> Result<Option<IpcStream>> {
    // Flashing has to work on a machine where the daemon will not start: that is
    // the exact situation docs/recovery.md is written for, and it is what
    // scripts/flash_board.sh used to handle by stopping the systemd unit. Every
    // other command is meaningless without the daemon and still fails loudly.
    let flashing = matches!(*action, Action::Flash(_) | Action::Bootloader(_));
    // Recover talks only to the ROM bootloader, a port the daemon never opens,
    // so it does not look for the daemon at all (D6-07)
    let recovering = matches!(*action, Action::Recover(_));
    let connected = if recovering {
        Err(None)
    } else {
        opad_ipc::connect_and_handshake().await.map_err(Some)
    };
    Ok(match connected {
        Ok((s, _)) => Some(s),
        Err(None) => None,
        Err(Some(e)) => {
            // A daemon of another version (the app was just updated) is
            // running and holds the pad's port: flashing past it would fail
            // on the busy port, so say what to do instead (D6-02)
            if flashing && e.to_string().contains("Handshake rejected") {
                return Err(Failure {
                    fault: Fault::ServiceUnavailable,
                    message: format!(
                        "opad-daemon is a different version from this opadctl and still \
                         holds the pad. Restart opad-daemon (or sign out and back in), then \
                         try again. ({e:#})"
                    ),
                }
                .into());
            }
            if !flashing {
                return Err(Failure {
                    fault: Fault::ServiceUnavailable,
                    message: format!(
                        "Failed to connect to opad-daemon. Is the daemon running? ({e:#})"
                    ),
                }
                .into());
            }
            // Not necessarily "not running": a version-mismatched handshake
            // fails here too, and that daemon still holds the port. Say what
            // actually happened so a Windows sharing-violation later reads as
            // a consequence rather than a mystery.
            say!("Could not reach opad-daemon ({e:#}); flashing without it.");
            say!("If a daemon is in fact running, stop it before flashing on Windows.");
            None
        }
    })
}

async fn run(action: Action) -> Result<()> {
    if action == Action::Doctor {
        return doctor::run_doctor();
    }
    if let Action::Factory(args) = action {
        // It can write the firmware first, which wants no daemon connection
        return factory::factory(args).await;
    }
    let mut stream = connect(&action).await?;

    match action {
        Action::Status => status::status(daemon(&mut stream)?).await,
        Action::Sync => counters::sync(daemon(&mut stream)?).await,
        Action::Reset { yes } => counters::reset(daemon(&mut stream)?, yes).await,
        Action::Export(args) => backup::export(daemon(&mut stream)?, args).await,
        Action::Import(args) => backup::import(daemon(&mut stream)?, args).await,
        Action::Logs(args) => logs::logs(daemon(&mut stream)?, args).await,
        Action::Flash(args) => flash::flash(&mut stream, args).await,
        Action::Recover(args) => flash::recover(args).await,
        Action::Bootloader(args) => flash::bootloader(&mut stream, args).await,
        Action::UpdateStatus => update::show_update_status(daemon(&mut stream)?).await,
        Action::UpdateCheck => update::check(daemon(&mut stream)?).await,
        Action::UpdateChannel { channel } => update::channel(daemon(&mut stream)?, channel).await,
        Action::UpdateAuto { part, on } => update::auto(daemon(&mut stream)?, part, on).await,
        Action::UpdateInstall { part, yes } => {
            update::install(daemon(&mut stream)?, part, yes).await
        }
        Action::UpdateDebugFirmware { on, yes } => {
            update::switch_firmware_build(daemon(&mut stream)?, on, yes).await
        }
        Action::UpdateFlags {
            channel,
            check,
            install,
        } => update::flags(daemon(&mut stream)?, channel, check, install).await,
        Action::Latency { reset } => stats::latency(daemon(&mut stream)?, reset).await,
        Action::Stats { period } => stats::tap_stats(daemon(&mut stream)?, period).await,
        Action::BoardTest(args) => pad::test(daemon(&mut stream)?, args).await,
        Action::Animation(args) => pad::animation(daemon(&mut stream)?, args).await,
        Action::Restart => pad::restart(daemon(&mut stream)?).await,
        Action::Doctor | Action::Factory(_) => unreachable!(),
        Action::EasterEgg => pad::easter_egg(daemon(&mut stream)?).await,
    }
}
