use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "opadctl", version, about = "OPad from the command line")]
pub(crate) struct Cli {
    #[arg(
        long,
        global = true,
        help = "Print the result as JSON on stdout; progress and questions go to stderr"
    )]
    pub(crate) json: bool,
    #[command(subcommand)]
    pub(crate) command: Cmd,
}

#[derive(Subcommand)]
pub(crate) enum Cmd {
    /// Show the pad, its counters and the OPad service at a glance
    Status,
    /// Check this computer's setup (USB permissions, osu! memory access) and
    /// say how to fix what is missing. It changes nothing.
    #[command(alias = "setup")]
    Doctor,
    /// The lifetime press counters
    Counters {
        #[command(subcommand)]
        action: CountersCmd,
    },
    /// Save the pad's settings and counters to a file, or put them back
    Backup {
        #[command(subcommand)]
        action: BackupCmd,
    },
    /// Show your tap rate in KPM (keys per minute, not the map's BPM):
    /// the current or last attempt and the history
    Stats {
        #[arg(
            long,
            value_name = "DAYS",
            help = "Set the history period first, in days (0 = all time). It is kept for the \
                    app and the pad too."
        )]
        period: Option<u32>,
    },
    /// Show key-press-to-HID latency measured on the device
    Latency {
        #[command(subcommand)]
        action: Option<LatencyCmd>,
        #[arg(long, hide = true)]
        reset: bool,
    },
    /// Show the log of the pad, the OPad service and tosu
    #[command(alias = "monitor")]
    Logs(LogsArgs),
    /// Updates of OPad, tosu and the pad's firmware. With nothing after it,
    /// shows their status.
    Update {
        #[command(subcommand)]
        action: Option<UpdateCmd>,
        #[arg(long, hide = true, value_name = "CHANNEL")]
        channel: Option<String>,
        #[arg(long, hide = true)]
        check: bool,
        #[arg(long, hide = true)]
        install: bool,
    },
    /// The pad itself: restart it, test its boards, flash or recover it
    Pad {
        #[command(subcommand)]
        action: PadCmd,
    },
    // These two are also under `pad`. They stay here under the names they
    // always had, because the instructions for a pad that does not start have
    // to work with whichever opadctl is installed.
    /// Flash new firmware binary onto the ESP32-S3 using espflash (same as
    /// `pad flash`)
    Flash(FlashArgs),
    /// Recover a pad that no longer shows up as OPad: replug it, and its next
    /// boot is caught over USB and flashed with the full set. No buttons
    /// (same as `pad recover`)
    Recover(RecoverArgs),

    // The names these had before the commands were grouped. They keep working
    // and are left out of --help.
    /// Same as `counters sync`
    #[command(hide = true)]
    Sync,
    /// Same as `counters reset`
    #[command(hide = true)]
    Reset {
        #[arg(long, help = "Confirm destructive reset of lifetime key counters")]
        yes: bool,
    },
    /// Same as `backup export`
    #[command(hide = true)]
    Export(ExportArgs),
    /// Same as `backup import`
    #[command(hide = true)]
    Import(ImportArgs),
    /// Same as `update install firmware`
    #[command(hide = true)]
    FirmwareUpdate {
        #[arg(long, help = "Consent without the interactive prompt")]
        yes: bool,
    },
    /// Same as `pad restart`
    #[command(hide = true)]
    Restart,
    /// Same as `pad test`
    #[command(hide = true)]
    BoardTest(TestArgs),
    /// Same as `pad animation`
    #[command(hide = true)]
    Animation(AnimationArgs),
    /// Same as `pad bootloader`
    #[command(hide = true)]
    Bootloader(BootloaderArgs),
    /// Hidden command: play the 67 easter egg on the pad
    #[command(hide = true, alias = "easter-egg")]
    Freaky67,
}

#[derive(Subcommand)]
pub(crate) enum CountersCmd {
    /// Bring the pad's counters, this PC's counters and the pad's clock into line now
    Sync,
    /// Set the lifetime key counters back to zero, for good
    Reset {
        #[arg(long, help = "Confirm destructive reset of lifetime key counters")]
        yes: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum BackupCmd {
    /// Export device configuration and lifetime counters to a JSON file
    Export(ExportArgs),
    /// Import configuration and counters from a validated JSON backup
    Import(ImportArgs),
}

#[derive(Subcommand)]
pub(crate) enum LatencyCmd {
    /// Clear the collected samples (e.g. right before playing a map)
    Reset,
}

#[derive(Subcommand)]
pub(crate) enum UpdateCmd {
    /// Show what is installed and what is available, as the app's Updates
    /// tab does
    Status,
    /// Check the update feed now, wait for the answer and show it
    Check,
    /// Install the available update of one part
    Install {
        #[arg(value_enum, help = "What to update")]
        part: Part,
        #[arg(
            long,
            help = "Firmware only: consent without the interactive prompt. The firmware is \
                    still only flashed because you said so."
        )]
        yes: bool,
    },
    /// Install the debug firmware (`on`), which records every key press for
    /// a bug report and adds latency, or go back to the normal one (`off`)
    DebugFirmware {
        #[arg(value_enum)]
        state: Switch,
        #[arg(long, help = "Consent without the interactive prompt")]
        yes: bool,
    },
    /// Show the update channel, or follow another one from now on
    Channel {
        #[arg(help = "stable, or beta for release candidates")]
        channel: Option<String>,
    },
    /// Turn one part's automatic updates on or off
    Auto {
        #[arg(value_enum, help = "Whose automatic updates")]
        part: Part,
        #[arg(value_enum)]
        state: Switch,
    },
}

/// The three things that update on their own
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Part {
    /// OPad itself: the app, the service and opadctl
    App,
    /// tosu, the program that reads osu!
    Tosu,
    /// The firmware on the pad
    Firmware,
}

impl Part {
    pub(crate) fn component(self) -> opad_ipc::UpdateComponent {
        match self {
            Part::App => opad_ipc::UpdateComponent::App,
            Part::Tosu => opad_ipc::UpdateComponent::Tosu,
            Part::Firmware => opad_ipc::UpdateComponent::Firmware,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Part::App => "OPad",
            Part::Tosu => "tosu",
            Part::Firmware => "the pad's firmware",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Switch {
    On,
    Off,
}

#[derive(Subcommand)]
pub(crate) enum PadCmd {
    /// Restart the pad, e.g. after swapping its input module. It saves its
    /// counters and restarts once no map is being played
    Restart,
    /// Test the carrier and input module PCBs: module ID, cable direction,
    /// key lines, connector shorts, and a Hall Effect V3 module's ADC and
    /// sensors. Release both keys while it runs.
    Test(TestArgs),
    /// Play a result animation on the pad, as osu!'s results screen would
    Animation(AnimationArgs),
    /// Flash new firmware binary onto the ESP32-S3 using espflash
    Flash(FlashArgs),
    /// Recover a pad that no longer shows up as OPad: replug it, and its next
    /// boot is caught over USB and flashed with the full set. No buttons.
    Recover(RecoverArgs),
    /// Reboot device into ROM download bootloader mode hands-free over USB
    Bootloader(BootloaderArgs),
    /// Check one assembled pad before it is sold: boards, calibration, every
    /// key, the screen and a quiet time, then zero its counters and save a
    /// report under its serial
    Factory(FactoryArgs),
}

#[derive(clap::Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExportArgs {
    #[arg(help = "Path to write backup JSON file")]
    pub(crate) file: PathBuf,
}

#[derive(clap::Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImportArgs {
    #[arg(help = "Path to JSON backup file")]
    pub(crate) file: PathBuf,
    #[arg(long, help = "Skip preview and confirmation prompt")]
    pub(crate) yes: bool,
}

#[derive(clap::Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct LogsArgs {
    #[arg(short, long, default_value_t = 50)]
    pub(crate) limit: usize,
    #[arg(short, long, help = "Follow log stream in real time")]
    pub(crate) follow: bool,
    #[arg(
        long,
        value_enum,
        ignore_case = true,
        help = "Only this severity and above"
    )]
    pub(crate) level: Option<opad_model::LogLevel>,
    #[arg(long, value_enum, ignore_case = true, help = "Only this source")]
    pub(crate) source: Option<opad_model::LogSource>,
}

#[derive(clap::Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct TestArgs {
    #[arg(
        long,
        help = "If the keys are on the wrong pins for the carrier, set Key 1 = GPIO10 and \
                Key 2 = GPIO7, then test again"
    )]
    pub(crate) fix_pins: bool,
    #[arg(
        long,
        help = "Hall Effect V3: then watch the sensors live while you hold a magnet over \
                each key in turn (up to 60 s, Ctrl-C to stop)"
    )]
    pub(crate) magnet: bool,
}

#[derive(clap::Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct AnimationArgs {
    #[arg(help = "pop, drop or burst (or an animation id); none stops the one playing")]
    pub(crate) name: String,
    #[arg(default_value = "S", help = "The grade it shows: SS, S, A, B, C or D")]
    pub(crate) grade: String,
}

#[derive(clap::Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct FlashArgs {
    #[arg(help = "Path to the app image (.bin), or an ESP-IDF build directory with --full")]
    pub(crate) firmware: PathBuf,
    #[arg(
        long,
        help = "The pad's app port, or its ROM bootloader port when several are connected (default: auto-detect)"
    )]
    pub(crate) port: Option<String>,
    #[arg(
        long,
        help = "Recovery flash: also write the bootloader, partition table and OTA data"
    )]
    pub(crate) full: bool,
}

#[derive(clap::Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecoverArgs {
    #[arg(help = "An ESP-IDF build directory or an unpacked release (as for flash --full)")]
    pub(crate) firmware: PathBuf,
    #[arg(
        long,
        default_value_t = 300,
        help = "How long to wait for the replug, in seconds"
    )]
    pub(crate) timeout: u64,
}

#[derive(clap::Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct BootloaderArgs {
    #[arg(long, help = "Explicit serial port (default: auto-detect)")]
    pub(crate) port: Option<String>,
}

#[derive(clap::Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct FactoryArgs {
    #[arg(
        long,
        value_name = "FOLDER",
        help = "First write this unpacked firmware release to the pad (as `recover`: you \
                replug it when asked)"
    )]
    pub(crate) firmware: Option<PathBuf>,
    #[arg(
        long,
        value_name = "VERSION",
        help = "The firmware version the pad must run, e.g. 1.0.0"
    )]
    pub(crate) expect: Option<String>,
    #[arg(
        long,
        default_value_t = 30,
        value_name = "MINUTES",
        help = "How long the pad must stay quiet with nobody touching it. 0 skips it, and the \
                pad then does not pass"
    )]
    pub(crate) quiet: u64,
    #[arg(
        long,
        default_value = "opad-factory",
        value_name = "FOLDER",
        help = "Where the reports go"
    )]
    pub(crate) reports: PathBuf,
}

/// What a command line asks for, whichever of its names was typed
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Action {
    Status,
    Doctor,
    Sync,
    Reset {
        yes: bool,
    },
    Export(ExportArgs),
    Import(ImportArgs),
    Stats {
        period: Option<u32>,
    },
    Latency {
        reset: bool,
    },
    Logs(LogsArgs),
    UpdateStatus,
    UpdateCheck,
    UpdateInstall {
        part: Part,
        yes: bool,
    },
    UpdateDebugFirmware {
        on: bool,
        yes: bool,
    },
    UpdateChannel {
        channel: Option<String>,
    },
    UpdateAuto {
        part: Part,
        on: bool,
    },
    /// `update --channel --check --install`, in that order, then the status
    UpdateFlags {
        channel: Option<String>,
        check: bool,
        install: bool,
    },
    Restart,
    BoardTest(TestArgs),
    Animation(AnimationArgs),
    Flash(FlashArgs),
    Recover(RecoverArgs),
    Bootloader(BootloaderArgs),
    Factory(FactoryArgs),
    EasterEgg,
}

impl From<Cmd> for Action {
    fn from(cmd: Cmd) -> Self {
        match cmd {
            Cmd::Status => Action::Status,
            Cmd::Doctor => Action::Doctor,
            Cmd::Counters {
                action: CountersCmd::Sync,
            }
            | Cmd::Sync => Action::Sync,
            Cmd::Counters {
                action: CountersCmd::Reset { yes },
            }
            | Cmd::Reset { yes } => Action::Reset { yes },
            Cmd::Backup {
                action: BackupCmd::Export(args),
            }
            | Cmd::Export(args) => Action::Export(args),
            Cmd::Backup {
                action: BackupCmd::Import(args),
            }
            | Cmd::Import(args) => Action::Import(args),
            Cmd::Stats { period } => Action::Stats { period },
            Cmd::Latency { action, reset } => Action::Latency {
                reset: reset || action.is_some(),
            },
            Cmd::Logs(args) => Action::Logs(args),
            Cmd::Update {
                action: Some(action),
                ..
            } => match action {
                UpdateCmd::Status => Action::UpdateStatus,
                UpdateCmd::Check => Action::UpdateCheck,
                UpdateCmd::Install { part, yes } => Action::UpdateInstall { part, yes },
                UpdateCmd::DebugFirmware { state, yes } => Action::UpdateDebugFirmware {
                    on: state == Switch::On,
                    yes,
                },
                UpdateCmd::Channel { channel } => Action::UpdateChannel { channel },
                UpdateCmd::Auto { part, state } => Action::UpdateAuto {
                    part,
                    on: state == Switch::On,
                },
            },
            Cmd::Update {
                action: None,
                channel: None,
                check: false,
                install: false,
            } => Action::UpdateStatus,
            Cmd::Update {
                action: None,
                channel,
                check,
                install,
            } => Action::UpdateFlags {
                channel,
                check,
                install,
            },
            Cmd::FirmwareUpdate { yes } => Action::UpdateInstall {
                part: Part::Firmware,
                yes,
            },
            Cmd::Pad { action } => match action {
                PadCmd::Restart => Action::Restart,
                PadCmd::Test(args) => Action::BoardTest(args),
                PadCmd::Animation(args) => Action::Animation(args),
                PadCmd::Flash(args) => Action::Flash(args),
                PadCmd::Recover(args) => Action::Recover(args),
                PadCmd::Bootloader(args) => Action::Bootloader(args),
                PadCmd::Factory(args) => Action::Factory(args),
            },
            Cmd::Restart => Action::Restart,
            Cmd::BoardTest(args) => Action::BoardTest(args),
            Cmd::Animation(args) => Action::Animation(args),
            Cmd::Flash(args) => Action::Flash(args),
            Cmd::Recover(args) => Action::Recover(args),
            Cmd::Bootloader(args) => Action::Bootloader(args),
            Cmd::Freaky67 => Action::EasterEgg,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(args: &[&str]) -> Action {
        use clap::Parser;
        let line = [&["opadctl"], args].concat();
        match Cli::try_parse_from(&line) {
            Ok(cli) => cli.command.into(),
            Err(e) => panic!("{line:?}: {e}"),
        }
    }

    #[test]
    fn every_old_command_name_still_means_the_same() {
        for (old, new) in [
            (&["setup"][..], &["doctor"][..]),
            (&["sync"], &["counters", "sync"]),
            (&["reset", "--yes"], &["counters", "reset", "--yes"]),
            (&["reset"], &["counters", "reset"]),
            (&["export", "b.json"], &["backup", "export", "b.json"]),
            (
                &["import", "b.json", "--yes"],
                &["backup", "import", "b.json", "--yes"],
            ),
            (&["latency", "--reset"], &["latency", "reset"]),
            (
                &["monitor", "--follow", "--level", "warning"],
                &["logs", "--follow", "--level", "warning"],
            ),
            (&["update"], &["update", "status"]),
            (
                &["firmware-update", "--yes"],
                &["update", "install", "firmware", "--yes"],
            ),
            (&["restart"], &["pad", "restart"]),
            (
                &["board-test", "--fix-pins", "--magnet"],
                &["pad", "test", "--fix-pins", "--magnet"],
            ),
            (
                &["animation", "pop", "SS"],
                &["pad", "animation", "pop", "SS"],
            ),
            (
                &["flash", "build", "--full", "--port", "/dev/ttyACM1"],
                &["pad", "flash", "build", "--full", "--port", "/dev/ttyACM1"],
            ),
            (
                &["recover", "build", "--timeout", "60"],
                &["pad", "recover", "build", "--timeout", "60"],
            ),
            (&["bootloader"], &["pad", "bootloader"]),
        ] {
            assert_eq!(action(old), action(new), "{old:?}");
        }
    }

    #[test]
    fn the_old_update_flags_still_run_in_their_order() {
        assert_eq!(
            action(&["update", "--channel", "beta", "--check", "--install"]),
            Action::UpdateFlags {
                channel: Some("beta".into()),
                check: true,
                install: true,
            }
        );
        assert_eq!(action(&["update", "check"]), Action::UpdateCheck);
        assert_eq!(
            action(&["update", "channel"]),
            Action::UpdateChannel { channel: None }
        );
        assert_eq!(
            action(&["update", "auto", "tosu", "off"]),
            Action::UpdateAuto {
                part: Part::Tosu,
                on: false,
            }
        );
        assert_eq!(
            action(&["update", "install", "app"]),
            Action::UpdateInstall {
                part: Part::App,
                yes: false,
            }
        );
    }

    #[test]
    fn json_is_accepted_before_and_after_the_command() {
        use clap::Parser;
        for line in [
            &["opadctl", "--json", "status"][..],
            &["opadctl", "status", "--json"],
            &["opadctl", "pad", "restart", "--json"],
            &["opadctl", "sync", "--json"],
        ] {
            assert!(Cli::try_parse_from(line).unwrap().json, "{line:?}");
        }
        assert!(!Cli::try_parse_from(["opadctl", "status"]).unwrap().json);
    }

    #[test]
    fn the_old_names_are_left_out_of_help() {
        use clap::CommandFactory;
        let help = Cli::command().render_help().to_string();
        for shown in [
            "doctor", "counters", "backup", "logs", "update", "pad", "flash", "recover",
        ] {
            assert!(
                help.contains(&format!("\n  {shown} ")),
                "{shown} is missing"
            );
        }
        for hidden in [
            "sync",
            "firmware-update",
            "board-test",
            "bootloader",
            "monitor",
        ] {
            assert!(!help.contains(&format!("\n  {hidden} ")), "{hidden} shows");
        }
    }

    #[test]
    fn stats_period_is_optional() {
        use clap::Parser;
        assert!(Cli::try_parse_from(["opadctl", "stats"]).is_ok());
        assert!(Cli::try_parse_from(["opadctl", "stats", "--period", "0"]).is_ok());
        assert!(Cli::try_parse_from(["opadctl", "stats", "--period", "week"]).is_err());
    }

    #[test]
    fn log_filters_reject_unknown_values() {
        use clap::Parser;
        let parse = |args: &[&str]| Cli::try_parse_from([&["opadctl", "monitor"], args].concat());
        assert!(parse(&["--level", "err"]).is_err());
        assert!(parse(&["--source", "firmware"]).is_err());
        for ok in [
            &["--level", "error"][..],
            &["--level", "WARNING"],
            &["--source", "daemon"],
            &["--source", "device"],
            &["--source", "gui"],
            &["--source", "tosu"],
        ] {
            assert!(parse(ok).is_ok(), "{ok:?}");
        }
    }
}
