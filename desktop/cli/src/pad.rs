use crate::args::{AnimationArgs, TestArgs};
use crate::output::{emit, json_mode, refusal, rejected, say, say_inline, Fault};
use anyhow::{bail, Context, Result};
use opad_ipc::{send_request, IpcRequest, IpcResponse, IpcStream};
use opad_model::board_test;
use opad_model::result_anim;
use std::time::Duration;

pub(crate) async fn run_board_test(stream: &mut IpcStream) -> Result<board_test::BoardTestReport> {
    let resp = send_request(stream, &IpcRequest::RunBoardTest)
        .await
        .context("The daemon did not answer")?;
    match resp {
        IpcResponse::BoardTest(report) => Ok(report),
        IpcResponse::Error(e) => Err(refusal(stream, Fault::Failed, e).await),
        other => bail!("Unexpected response from daemon: {:?}", other),
    }
}

pub(crate) fn format_board_test(
    report: &board_test::BoardTestReport,
    checks: &[board_test::BoardCheck],
) -> String {
    use board_test::CheckStatus;
    let mut out = String::from("=== Board test (carrier + input module) ===\n");
    let mut group = None;
    for c in checks {
        if group != Some(c.group) {
            group = Some(c.group);
            out += &format!("\n[{}]\n", c.group.label());
        }
        let mark = match c.status {
            CheckStatus::Pass => "✓",
            CheckStatus::Warn => "!",
            CheckStatus::Fail => "✗",
            CheckStatus::Skip => "-",
        };
        out += &format!("{mark} {:<18} {}\n", c.name, c.detail);
    }
    if report.ran {
        let mv = |v: Option<u32>| v.map_or("-".to_string(), |v| format!("{v} mV"));
        out += &format!(
            "\nMeasured: module {} (boot: {}), ID {} / {} loaded, keys GPIO{} / GPIO{}{}\n",
            report.module.label(),
            report.boot_module.label(),
            mv(report.id_mv),
            mv(report.id_loaded_mv),
            report.key1_gpio,
            report.key2_gpio,
            if report.cable_reversed {
                ", cable turned over"
            } else {
                ""
            }
        );
        if let Some(a) = &report.he_adc {
            let hex = |v: Option<u8>| v.map_or("-".to_string(), |v| format!("0x{v:02X}"));
            out += &format!(
                "ADC: status {} / {} / {} (reset / cleared / end), walk {}/{} wrong bits 0x{:02X}, cal {}\n",
                hex(a.status_after_reset),
                hex(a.status_after_clear),
                hex(a.status_end),
                a.walk_mismatches,
                a.walk_writes,
                a.walk_wrong_bits,
                if a.cal_done { "done" } else { "not done" }
            );
            for (i, c) in a.channels.iter().enumerate() {
                out += &format!(
                    "Key {} sensor: AIN{} {:.3} V ({:.1} codes), min {} max {}, noise {:.2} rms\n",
                    i + 1,
                    c.ain,
                    c.volts(),
                    c.mean(),
                    c.min,
                    c.max,
                    c.noise()
                );
            }
        }
    }
    out += &format!(
        "Result: {}\n",
        board_test::overall(checks).label().to_uppercase()
    );
    out
}

/// Run the board test over and over while the person moves a magnet over each
/// Hall Effect V3 key, printing the sensors live
async fn magnet_test(stream: &mut IpcStream) -> Result<board_test::MagnetTest> {
    use std::io::Write;
    let mut test = board_test::MagnetTest::new();
    say!(
        "\nMagnet test: hold a magnet over key 1, then key 2, then key 3 (a key's own magnet \
         or any small magnet). Each sensor must move {:.0} codes on its own.",
        board_test::MAGNET_MOVE_CODES
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while tokio::time::Instant::now() < deadline {
        let report = run_board_test(stream).await?;
        test.update(&report);
        let Some(adc) = report
            .he_adc
            .as_ref()
            .filter(|a| a.ran && !a.channels.is_empty())
        else {
            bail!("the pad returned no sensor readings: is a Hall Effect V3 module connected?");
        };
        let base = test.baseline().unwrap_or(&[]);
        let line: Vec<String> = adc
            .channels
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let d = c.mean() - base.get(i).copied().unwrap_or(c.mean());
                let mark = match test.key(i) {
                    board_test::MagnetKey::Waiting { .. } => " ",
                    board_test::MagnetKey::Seen { .. } => "✓",
                    board_test::MagnetKey::Crosstalk { .. } => "!",
                };
                format!("{mark} K{} {:.3} V ({:+5.0})", i + 1, c.volts(), d)
            })
            .collect();
        say_inline!("\r{}   ", line.join("   "));
        std::io::stdout().flush().ok();
        if test.done() {
            break;
        }
    }
    say!("\n");
    Ok(test)
}

/// `pad test`
pub(crate) async fn test(
    stream: &mut IpcStream,
    TestArgs { fix_pins, magnet }: TestArgs,
) -> Result<()> {
    let mut report = run_board_test(stream).await?;
    let mut checks = board_test::evaluate(&report);
    let needs_pins = checks
        .iter()
        .any(|c| c.fix == Some(board_test::BoardFix::UseCarrierKeyPins));
    if fix_pins && needs_pins {
        let mut config = match send_request(stream, &IpcRequest::GetStatus).await? {
            IpcResponse::Status { config, .. } => config,
            other => bail!("Unexpected response from daemon: {:?}", other),
        };
        config.key1_gpio = board_test::CARRIER_KEY1_GPIO;
        config.key2_gpio = board_test::CARRIER_KEY2_GPIO;
        match send_request(stream, &IpcRequest::UpdateConfig(config)).await? {
            IpcResponse::ConfigUpdated { .. } => {
                say!("✓ Keys moved to GPIO10 / GPIO7; testing again\n")
            }
            IpcResponse::OperationRejected { reason } => {
                return Err(rejected(format!("Could not set the key pins: {reason}")));
            }
            IpcResponse::Error(e) => bail!("Could not set the key pins: {}", e),
            other => bail!("Unexpected response from daemon: {:?}", other),
        }
        // The pad moves the pins once both keys are released
        tokio::time::sleep(Duration::from_millis(300)).await;
        report = run_board_test(stream).await?;
        checks = board_test::evaluate(&report);
    }
    say_inline!("{}", format_board_test(&report, &checks));
    if magnet {
        let test = magnet_test(stream).await?;
        for c in test.checks() {
            say!(
                "{} {:<18} {}",
                c.status.label().to_uppercase(),
                c.name,
                c.detail
            );
        }
        checks.extend(test.checks());
    }
    let result = board_test::overall(&checks);
    emit(serde_json::json!({
        "ok": result != board_test::CheckStatus::Fail,
        "result": result,
        "report": report,
        "checks": checks,
    }));
    if result == board_test::CheckStatus::Fail {
        if !fix_pins && needs_pins {
            say!("Run `opadctl pad test --fix-pins` to set the key pins.");
        }
        // The result above already says so
        if json_mode() {
            std::process::exit(Fault::Failed as i32);
        }
        bail!("the board test found problems")
    }
    Ok(())
}

/// `pad animation`
pub(crate) async fn animation(
    conn: &mut IpcStream,
    AnimationArgs { name, grade }: AnimationArgs,
) -> Result<()> {
    let animation = match name.to_ascii_lowercase().as_str() {
        "none" => result_anim::NONE,
        other => match result_anim::BUILTINS
            .iter()
            .find(|(_, n)| n.eq_ignore_ascii_case(other))
        {
            Some((id, _)) => *id,
            None => other.parse().map_err(|_| {
                anyhow::anyhow!("Unknown animation {name:?}: pop, drop, burst or none")
            })?,
        },
    };
    let req = IpcRequest::PlayAnimation {
        animation,
        grade: grade.to_ascii_uppercase(),
    };
    match send_request(conn, &req).await? {
        IpcResponse::AnimationPlayed => {
            say!("Playing {} on the pad", result_anim::name(animation));
            emit(serde_json::json!({ "ok": true }));
        }
        IpcResponse::Error(e) => return Err(refusal(conn, Fault::Failed, e).await),
        other => bail!("Unexpected response from daemon: {:?}", other),
    }
    Ok(())
}

/// `pad restart`
pub(crate) async fn restart(conn: &mut IpcStream) -> Result<()> {
    match send_request(conn, &IpcRequest::RestartPad).await? {
        IpcResponse::PadRestarting => {
            say!("The pad is restarting; it reconnects in a few seconds");
            emit(serde_json::json!({ "ok": true }));
        }
        IpcResponse::Error(e) => return Err(refusal(conn, Fault::Failed, e).await),
        other => bail!("Unexpected response from daemon: {:?}", other),
    }
    Ok(())
}

/// The hidden `freaky67`
pub(crate) async fn easter_egg(conn: &mut IpcStream) -> Result<()> {
    match send_request(conn, &IpcRequest::TriggerEasterEgg).await? {
        IpcResponse::EasterEggTriggered => {
            say!("✓ Sent. It plays only if the pad's firmware has an easter egg");
            emit(serde_json::json!({ "ok": true }));
        }
        IpcResponse::Error(e) => return Err(refusal(conn, Fault::Failed, e).await),
        other => bail!("Unexpected response from daemon: {:?}", other),
    }
    Ok(())
}
