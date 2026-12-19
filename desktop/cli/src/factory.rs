//! `pad factory`: one assembled pad, checked from end to end before it is
//! sold. Every step is judged from what the pad and this computer report; a
//! person only presses the keys and says whether the screen looks right.
//!
//! The keys are read from this terminal, as any program would read them: that
//! tests the pad as a keyboard, switch to USB, with no permission to set up.

use crate::args::{FactoryArgs, RecoverArgs};
use crate::output::{confirm, emit, json_mode, not_ok, say, say_inline, Failure, Fault};
use crate::{flash, pad};
use anyhow::{bail, Context, Result};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use opad_ipc::{send_request, IpcRequest, IpcResponse, IpcStream};
use opad_model::board_test::{self, CheckStatus, InputModule};
use opad_model::{result_anim, DeviceConfig, HeCalStage};
use serde::Serialize;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Clean taps asked of each key
const TAPS: u32 = 20;
/// How long after the last tap a late or doubled one still counts
const SETTLE: Duration = Duration::from_millis(1500);
/// How long a person has to start, and between one tap and the next
const TAP_PATIENCE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Pass,
    Fail,
    Skipped,
}

#[derive(Debug, Clone, Serialize)]
struct Step {
    name: &'static str,
    outcome: Outcome,
    detail: String,
}

#[derive(Debug, Clone, Serialize)]
struct Report {
    ok: bool,
    device_id: String,
    module: InputModule,
    firmware_version: String,
    opadctl_version: &'static str,
    finished: String,
    steps: Vec<Step>,
}

/// A pad passes when every step ran and passed: a skipped one is not a pass
fn passed(steps: &[Step]) -> bool {
    !steps.is_empty() && steps.iter().all(|s| s.outcome == Outcome::Pass)
}

fn step(name: &'static str, result: std::result::Result<String, String>) -> Step {
    let (outcome, detail) = match result {
        Ok(detail) => (Outcome::Pass, detail),
        Err(detail) => (Outcome::Fail, detail),
    };
    let step = Step {
        name,
        outcome,
        detail,
    };
    announce(&step);
    step
}

fn announce(step: &Step) {
    let mark = match step.outcome {
        Outcome::Pass => "✓",
        Outcome::Fail => "✗",
        Outcome::Skipped => "-",
    };
    say!("{mark} {}: {}", step.name, step.detail);
}

/// What the pad and the service say now, as far as this command needs it
struct Now {
    device_id: String,
    module: InputModule,
    firmware_version: String,
    config: DeviceConfig,
    tosu_connected: bool,
    foreign_pad: bool,
    pending_replacement: bool,
    he: Option<opad_model::HeCalibrationStatus>,
    latency: Option<opad_model::LatencyStats>,
    presses: [u64; 3],
}

async fn now(conn: &mut IpcStream) -> Result<Now> {
    match send_request(conn, &IpcRequest::GetStatus).await? {
        IpcResponse::Status {
            device_connected: true,
            device_info: Some(info),
            config,
            tosu_connected,
            foreign_pad,
            pending_replacement,
            he_calibration,
            latency,
            esp_counters,
            counters,
            key3,
            ..
        } => {
            let pad = esp_counters.unwrap_or(counters);
            Ok(Now {
                device_id: info.device_id,
                module: info.input_module,
                firmware_version: info.firmware_version,
                config,
                tosu_connected,
                foreign_pad,
                pending_replacement: pending_replacement.is_some(),
                he: he_calibration,
                latency,
                presses: [
                    pad.lifetime_key1,
                    pad.lifetime_key2,
                    key3.map_or(0, |k| k.lifetime),
                ],
            })
        }
        IpcResponse::Status { .. } => Err(Failure {
            fault: Fault::NoPad,
            message: "No pad is connected".into(),
        }
        .into()),
        other => Err(not_ok(conn, other).await),
    }
}

/// The service, with the pad on it: after a flash both take a few seconds
async fn connect_to_pad() -> Result<(IpcStream, Now)> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let tried = match opad_ipc::connect_and_handshake().await {
            Ok((mut conn, _)) => now(&mut conn).await.map(|n| (conn, n)),
            Err(e) => Err(Failure {
                fault: Fault::ServiceUnavailable,
                message: format!(
                    "Failed to connect to opad-daemon. Is the daemon running? ({e:#})"
                ),
            }
            .into()),
        };
        if tried.is_ok() || Instant::now() >= deadline {
            return tried;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// What this PC would leave on the pad, which a buyer must not get: the
/// service writes its own layouts and settings to every pad it meets
fn leftovers(config: &DeviceConfig, custom_layouts: bool) -> Vec<&'static str> {
    let new = DeviceConfig::default();
    let mut out = Vec::new();
    if (
        config.key1_hid_usage,
        config.key2_hid_usage,
        config.key3_hid_usage,
        config.game_keys,
    ) != (
        new.key1_hid_usage,
        new.key2_hid_usage,
        new.key3_hid_usage,
        new.game_keys,
    ) {
        out.push("the keys are not the default Z, X and C");
    }
    if (
        config.debounce_us,
        config.brightness,
        config.display_sleep_seconds,
    ) != (new.debounce_us, new.brightness, new.display_sleep_seconds)
    {
        out.push("the debounce, brightness or sleep time is not the default");
    }
    let swipes = |c: &DeviceConfig| {
        (
            c.swipe_up_action,
            c.swipe_down_action,
            c.swipe_left_action,
            c.swipe_right_action,
        )
    };
    if swipes(config) != swipes(&new) {
        out.push("the swipes are not the default ones");
    }
    if custom_layouts {
        out.push("this computer has its own screen layouts, which the service puts on every pad");
    }
    out
}

/// A press as the terminal sees it: which of the pad's keys typed it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Typed {
    Key(usize),
    /// Anything else the pad can send here: Quick Retry, whose character
    /// depends on this computer's keyboard layout
    Other,
}

fn typed(c: char) -> Typed {
    match c.to_ascii_lowercase() {
        'z' => Typed::Key(0),
        'x' => Typed::Key(1),
        'c' => Typed::Key(2),
        _ => Typed::Other,
    }
}

/// The verdict on one key's taps: `counts` is keys 1 to 3, then everything else
fn judge_taps(key: usize, counts: &[u32; 4]) -> std::result::Result<String, String> {
    let others: u32 = counts
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != key)
        .map(|(_, n)| n)
        .sum();
    if others > 0 {
        return Err(format!("{others} press(es) came from something else"));
    }
    match counts[key] {
        0 => Err("no press arrived".into()),
        n if n < TAPS => Err(format!("{n} of {TAPS} taps arrived")),
        n if n > TAPS => Err(format!("{n} presses for {TAPS} taps: a key that doubles")),
        n => Ok(format!("{n} taps, {n} presses")),
    }
}

/// The terminal handing over each press as it comes, until dropped
struct Keys;

impl Keys {
    fn open() -> Result<Self> {
        crossterm::terminal::enable_raw_mode().context("This terminal cannot read single keys")?;
        let keys = Keys;
        // What was typed before the question does not answer it
        while event::poll(Duration::ZERO)? {
            event::read()?;
        }
        Ok(keys)
    }

    /// The next press within `wait`, or `None`. Ctrl-C ends the command.
    fn next(&self, wait: Duration) -> Result<Option<Typed>> {
        let until = Instant::now() + wait;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if !event::poll(left)? {
                return Ok(None);
            }
            let Event::Key(key) = event::read()? else {
                continue;
            };
            if key.kind != KeyEventKind::Press {
                continue;
            }
            if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                bail!("stopped with Ctrl-C: the pad was not finished");
            }
            return Ok(Some(match key.code {
                KeyCode::Char(c) => typed(c),
                _ => Typed::Other,
            }));
        }
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        let _ = crossterm::terminal::disable_raw_mode();
    }
}

fn tap_key(key: usize) -> Result<std::result::Result<String, String>> {
    say!("\nTap key {} exactly {TAPS} times, then stop.", key + 1);
    let keys = Keys::open()?;
    let mut counts = [0u32; 4];
    loop {
        let wait = if counts[key] >= TAPS {
            SETTLE
        } else {
            TAP_PATIENCE
        };
        match keys.next(wait)? {
            Some(Typed::Key(k)) => counts[k] += 1,
            Some(Typed::Other) => counts[3] += 1,
            None => break,
        }
        say_inline!("\r{:>3} / {TAPS} ", counts[key]);
        std::io::stdout().flush().ok();
        if counts.iter().sum::<u32>() > counts[key] {
            break;
        }
    }
    drop(keys);
    say!("");
    Ok(judge_taps(key, &counts))
}

fn touch_screen() -> Result<std::result::Result<String, String>> {
    say!("\nTouch the screen once with a finger and lift it.");
    let keys = Keys::open()?;
    let first = keys.next(TAP_PATIENCE)?;
    let second = keys.next(SETTLE)?;
    drop(keys);
    Ok(match (first, second) {
        (Some(Typed::Other), None) => Ok("one touch, one Quick Retry".into()),
        (None, _) => Err("no press arrived from the touchscreen".into()),
        (Some(Typed::Key(k)), _) => Err(format!("key {} was pressed instead", k + 1)),
        (Some(Typed::Other), Some(_)) => Err("one touch sent more than one press".into()),
    })
}

fn stay_quiet(minutes: u64) -> Result<std::result::Result<String, String>> {
    say!("\nLeave the pad and this keyboard alone for {minutes} minute(s). Any press fails it.");
    let keys = Keys::open()?;
    let start = Instant::now();
    let end = Duration::from_secs(minutes * 60);
    while start.elapsed() < end {
        let left = end - start.elapsed();
        say_inline!("\r{:>4} s left ", left.as_secs());
        std::io::stdout().flush().ok();
        if let Some(press) = keys.next(left.min(Duration::from_secs(1)))? {
            let who = match press {
                Typed::Key(k) => format!("key {}", k + 1),
                Typed::Other => "the touchscreen, or this keyboard,".into(),
            };
            drop(keys);
            say!("");
            return Ok(Err(format!(
                "{who} sent a press nobody made after {} s",
                start.elapsed().as_secs()
            )));
        }
    }
    drop(keys);
    say!("");
    Ok(Ok(format!("{minutes} minute(s) without a press")))
}

async fn calibrate(conn: &mut IpcStream) -> Result<std::result::Result<String, String>> {
    match send_request(conn, &IpcRequest::StartHeCalibration).await? {
        IpcResponse::HeCalibrationStarted => {}
        other => return Err(not_ok(conn, other).await),
    }
    say!("\nCalibration: do what the pad's screen says.");
    let mut shown = String::new();
    loop {
        tokio::time::sleep(Duration::from_millis(150)).await;
        let progress = match send_request(conn, &IpcRequest::GetHeCalibrationProgress).await? {
            IpcResponse::HeCalibrationProgress(p) => p.unwrap_or_default(),
            other => return Err(not_ok(conn, other).await),
        };
        let line = match progress.stage {
            HeCalStage::None => String::new(),
            HeCalStage::Rest => "Keep every key released".into(),
            HeCalStage::Key1 | HeCalStage::Key2 | HeCalStage::Key3 => format!(
                "Press key {} all the way: {} / 5",
                progress.key_index, progress.presses_done
            ),
            HeCalStage::Unknown(_) => "Follow the pad's screen".into(),
            HeCalStage::Failed => {
                let why = if progress.error_message.is_empty() {
                    format!("{:?}", progress.error)
                } else {
                    progress.error_message
                };
                return Ok(Err(why));
            }
            HeCalStage::Success => break,
        };
        if line != shown && !line.is_empty() {
            say!("  {line}");
            shown = line;
        }
    }
    // The status the pad sends next carries what it saved
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let he = now(conn).await?.he.unwrap_or_default();
        if he.key1_calibrated && he.key2_calibrated && he.key3_calibrated && !he.is_locked {
            let span = |rest: u32, full: u32| full.saturating_sub(rest);
            return Ok(Ok(format!(
                "travel {} / {} / {} counts",
                span(he.key1_rest, he.key1_full),
                span(he.key2_rest, he.key2_full),
                span(he.key3_rest, he.key3_full)
            )));
        }
        if Instant::now() >= deadline {
            return Ok(Err("the pad does not report every key as calibrated".into()));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Runs an interactive check, and offers it again when it fails: a person
/// miscounts. What is recorded is the last try, and how many there were.
fn with_retries(
    mut check: impl FnMut() -> Result<std::result::Result<String, String>>,
) -> Result<std::result::Result<String, String>> {
    let mut tries = 1;
    loop {
        let result = check()?;
        let Err(why) = &result else {
            return Ok(result.map(|d| match tries {
                1 => d,
                n => format!("{d} (try {n})"),
            }));
        };
        say!("  {why}");
        if !confirm("Try it again? [y/N] ", "No terminal to ask on")? {
            return Ok(result);
        }
        tries += 1;
    }
}

fn save(report: &Report, folder: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(folder)
        .with_context(|| format!("Cannot create {}", folder.display()))?;
    // The time is in the name: a repaired pad keeps its earlier reports
    let stamp: String = report
        .finished
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    let path = folder.join(format!("{}-{stamp}.json", report.device_id));
    std::fs::write(&path, serde_json::to_string_pretty(report)? + "\n")
        .with_context(|| format!("Cannot write {}", path.display()))?;
    Ok(path)
}

pub(crate) async fn factory(args: FactoryArgs) -> Result<()> {
    if !std::io::stdin().is_terminal() {
        bail!("`pad factory` reads the pad's keys from this terminal: run it in one");
    }
    if let Some(firmware) = args.firmware.clone() {
        flash::write_release(RecoverArgs {
            firmware,
            timeout: 300,
        })
        .await?;
    }
    let (mut conn, mut pad_now) = connect_to_pad().await?;
    if pad_now.pending_replacement {
        // "Is this pad a replacement for the last one?" It is the next one.
        match send_request(
            &mut conn,
            &IpcRequest::ResolveReplacement { restore: false },
        )
        .await?
        {
            IpcResponse::OperationRejected { reason } | IpcResponse::Error(reason) => {
                bail!("the service would not keep this pad apart from the last one: {reason}")
            }
            _ => pad_now = now(&mut conn).await?,
        }
    }
    if pad_now.foreign_pad {
        bail!("this pad belongs to another computer's OPad: answer that in the app first");
    }
    if pad_now.tosu_connected {
        bail!(
            "tosu is connected, so the touchscreen would not answer outside a map. Close osu! \
             and tosu, or stop tosu in Settings, and start again"
        );
    }
    say!(
        "{}, {}, firmware {}",
        pad_now.device_id,
        pad_now.module.label(),
        pad_now.firmware_version
    );

    let report = run(&mut conn, &args, &pad_now).await?;
    let path = save(&report, &args.reports)?;
    say!(
        "\n{}: {} ({})",
        report.device_id,
        if report.ok { "PASS" } else { "NOT PASSED" },
        path.display()
    );
    emit(serde_json::to_value(&report)?);
    if !report.ok {
        if json_mode() {
            std::process::exit(Fault::Failed as i32);
        }
        bail!("this pad did not pass");
    }
    Ok(())
}

async fn run(conn: &mut IpcStream, args: &FactoryArgs, pad_now: &Now) -> Result<Report> {
    let mut steps = vec![step(
        "Firmware",
        match &args.expect {
            _ if pad_now.firmware_version.contains('+') => {
                Err(format!("{} is a debug build", pad_now.firmware_version))
            }
            Some(want) if *want != pad_now.firmware_version => Err(format!(
                "{} is installed, {want} was expected",
                pad_now.firmware_version
            )),
            _ => Ok(pad_now.firmware_version.clone()),
        },
    )];

    let custom_layouts = match send_request(conn, &IpcRequest::GetLayouts).await? {
        IpcResponse::Layouts { idle, playing } => idle.is_some() || playing.is_some(),
        other => return Err(not_ok(conn, other).await),
    };
    let left = leftovers(&pad_now.config, custom_layouts);
    steps.push(step(
        "Settings",
        if left.is_empty() {
            Ok("as a new pad's".into())
        } else {
            Err(left.join("; "))
        },
    ));

    let boards = pad::run_board_test(conn).await?;
    let checks = board_test::evaluate(&boards);
    let result = board_test::overall(&checks);
    if result == CheckStatus::Fail {
        say!("{}", pad::format_board_test(&boards, &checks));
    }
    steps.push(step(
        "Boards",
        if !pad_now.module.is_v3() {
            Err(format!("{} is not one OPad sells", pad_now.module.label()))
        } else if result == CheckStatus::Fail {
            Err("the board test found problems, above".into())
        } else {
            Ok(result.label().to_string())
        },
    ));

    let hall = pad_now.module == InputModule::HallEffectV3;
    if hall {
        let result = calibrate(conn).await?;
        steps.push(step("Calibration", result));
    }

    const KEYS: [&str; 3] = ["Key 1", "Key 2", "Key 3"];
    for (key, name) in KEYS.into_iter().enumerate() {
        steps.push(step(name, with_retries(|| tap_key(key))?));
    }
    steps.push(step("Touchscreen", with_retries(touch_screen)?));

    let shown = send_request(
        conn,
        &IpcRequest::PlayAnimation {
            animation: result_anim::BUILTINS[0].0,
            grade: "S".into(),
        },
    )
    .await?;
    steps.push(step(
        "Screen",
        if !matches!(shown, IpcResponse::AnimationPlayed) {
            Err(format!("{:#}", not_ok(conn, shown).await))
        } else if confirm(
            "\nDid the screen play the S grade, clean and with no dead pixels? [y/N] ",
            "No terminal to ask on",
        )? {
            Ok("looks right".into())
        } else {
            Err("it does not look right".into())
        },
    ));

    if args.quiet == 0 {
        steps.push(Step {
            name: "Quiet",
            outcome: Outcome::Skipped,
            detail: "not run (--quiet 0)".into(),
        });
        announce(steps.last().expect("just added"));
    } else {
        steps.push(step("Quiet", stay_quiet(args.quiet)?));
    }

    let after = now(conn).await?;
    steps.push(step(
        "Same pad",
        if after.device_id == pad_now.device_id {
            Ok(after.device_id.clone())
        } else {
            Err(format!("{} was connected midway", after.device_id))
        },
    ));
    steps.push(step(
        "Latency",
        match after.latency.filter(|l| l.samples > 0) {
            None => Err("the pad measured none".into()),
            Some(l) => Ok(format!(
                "p50 {} µs, p99.9 {} µs, max {} µs over {} samples",
                l.p50_us, l.p999_us, l.max_us, l.samples
            )),
        },
    ));
    if hall {
        steps.push(step(
            "Sensors",
            match after.he.and_then(|he| he.health) {
                None => Err("the pad reports no sensor health".into()),
                Some(h) if h.problems().is_empty() => Ok(format!("{} readings, OK", h.frames)),
                Some(h) => Err(h.problems().join("; ")),
            },
        ));
    }

    // Last: the taps above count too
    let zeroed = match send_request(conn, &IpcRequest::ResetCounters { confirm: true }).await? {
        IpcResponse::CountersReset { .. } => wait_for_zero(conn).await?,
        other => Err(format!("{:#}", not_ok(conn, other).await)),
    };
    steps.push(step("Counters", zeroed));

    Ok(Report {
        ok: passed(&steps),
        device_id: pad_now.device_id.clone(),
        module: pad_now.module,
        firmware_version: pad_now.firmware_version.clone(),
        opadctl_version: env!("CARGO_PKG_VERSION"),
        finished: format!("{:.0}", jiff::Timestamp::now()),
        steps,
    })
}

/// The reset is done once the pad itself says zero, not when it was asked
async fn wait_for_zero(conn: &mut IpcStream) -> Result<std::result::Result<String, String>> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let presses = now(conn).await?.presses;
        if presses == [0; 3] {
            return Ok(Ok("zero".into()));
        }
        if Instant::now() >= deadline {
            return Ok(Err(format!("the pad still counts {presses:?}")));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made(outcome: Outcome) -> Step {
        Step {
            name: "Key 1",
            outcome,
            detail: String::new(),
        }
    }

    #[test]
    fn a_pad_passes_only_when_every_step_ran_and_passed() {
        assert!(passed(&[made(Outcome::Pass), made(Outcome::Pass)]));
        assert!(!passed(&[made(Outcome::Pass), made(Outcome::Fail)]));
        assert!(!passed(&[made(Outcome::Pass), made(Outcome::Skipped)]));
        assert!(!passed(&[]));
    }

    #[test]
    fn taps_must_arrive_one_for_one_and_from_that_key_alone() {
        assert!(judge_taps(0, &[TAPS, 0, 0, 0]).is_ok());
        assert!(judge_taps(2, &[0, 0, TAPS, 0]).is_ok());
        for (counts, why) in [
            ([0, 0, 0, 0], "no press arrived"),
            ([TAPS - 1, 0, 0, 0], "19 of 20"),
            ([TAPS + 1, 0, 0, 0], "doubles"),
            ([TAPS, 1, 0, 0], "something else"),
            ([TAPS, 0, 0, 1], "something else"),
            // A crossed cable: the right number of presses, from the wrong key
            ([0, TAPS, 0, 0], "something else"),
        ] {
            let said = judge_taps(0, &counts).unwrap_err();
            assert!(said.contains(why), "{counts:?}: {said}");
        }
    }

    #[test]
    fn the_pads_keys_are_told_apart_from_quick_retry() {
        assert_eq!(typed('z'), Typed::Key(0));
        assert_eq!(typed('X'), Typed::Key(1));
        assert_eq!(typed('c'), Typed::Key(2));
        // The same key on a US and on a Spanish layout
        assert_eq!(typed('`'), Typed::Other);
        assert_eq!(typed('º'), Typed::Other);
    }

    #[test]
    fn this_computers_own_settings_do_not_go_to_a_buyer() {
        let mut config = DeviceConfig::default();
        assert!(leftovers(&config, false).is_empty());
        assert_eq!(leftovers(&config, true).len(), 1);
        config.key1_hid_usage += 1;
        config.brightness = 40;
        assert_eq!(leftovers(&config, false).len(), 2);
    }

    #[test]
    fn a_report_is_saved_under_the_serial_and_keeps_earlier_ones() {
        let folder = tempfile::tempdir().unwrap();
        let mut report = Report {
            ok: true,
            device_id: "OPAD-001122334455".into(),
            module: InputModule::MxV3,
            firmware_version: "1.0.0".into(),
            opadctl_version: "1.0.0",
            finished: "2026-12-19T22:00:00Z".into(),
            steps: vec![made(Outcome::Pass)],
        };
        let first = save(&report, folder.path()).unwrap();
        assert_eq!(
            first.file_name().unwrap(),
            "OPAD-001122334455-20261219T220000Z.json"
        );
        report.finished = "2026-12-20T09:30:00Z".into();
        assert_ne!(save(&report, folder.path()).unwrap(), first);
        let back: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(first).unwrap()).unwrap();
        assert_eq!(back["steps"][0]["outcome"], "pass");
        assert_eq!(back["module"], "mx_v3");
    }
}
