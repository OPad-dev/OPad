use crate::output::{emit, say, say_inline};
use anyhow::Result;

/// Where a hand install goes (the admin's directory, which overrides the
/// package's).
const UDEV_RULE_PATH: &str = "/etc/udev/rules.d/70-opad.rules";
/// Every place the rule may already live: the admin's directory, then where
/// the .deb/.rpm/AppImage/`make install` put it. udev reads both.
const UDEV_RULE_PATHS: [&str; 2] = [UDEV_RULE_PATH, "/usr/lib/udev/rules.d/70-opad.rules"];

#[derive(Debug, PartialEq, Eq)]
enum UdevRuleState {
    /// An installed copy is byte-for-byte the rule this build ships.
    Installed(&'static str),
    /// A copy exists but none matches (older package, hand edit).
    Differs,
    /// Nothing installed anywhere udev looks.
    Missing,
}

fn udev_rule_state(
    installed: impl IntoIterator<Item = (&'static str, Option<String>)>,
    embedded: &str,
) -> UdevRuleState {
    let mut found_any = false;
    for (path, content) in installed {
        if let Some(current) = content {
            if current.trim_end() == embedded.trim_end() {
                return UdevRuleState::Installed(path);
            }
            found_any = true;
        }
    }
    if found_any {
        UdevRuleState::Differs
    } else {
        UdevRuleState::Missing
    }
}

/// The install command is built from the embedded rule, so it works from any
/// directory — the packaged binary has no `packaging/` tree next to it.
fn print_udev_install_hint(udev_rule: &str, lead: &str) {
    if let Some(appimage) = std::env::var_os("APPIMAGE") {
        say!("This is the AppImage; it can install the rule itself:");
        say!(
            "  \"{}\" install-udev",
            std::path::Path::new(&appimage).display()
        );
        return;
    }
    say!("{lead}");
    say!("  sudo tee {UDEV_RULE_PATH} >/dev/null <<'EOF'");
    say_inline!("{}", udev_rule);
    if !udev_rule.ends_with('\n') {
        say!();
    }
    say!("EOF");
    say!("  sudo udevadm control --reload-rules && sudo udevadm trigger");
}

/// `doctor`: what this computer still needs for the pad's serial port and for
/// tosu to read osu!. It reports and changes nothing, so it always succeeds;
/// `--json` carries `ok: false` when something is missing.
pub(crate) fn run_doctor() -> Result<()> {
    // udev is Linux's; on Windows the pad binds to inbox drivers with no setup
    // step at all, so saying nothing would read as "something is missing".
    if !cfg!(target_os = "linux") {
        say!("=== OPad Setup ===");
        say!("Nothing to do on this platform: the pad uses the inbox USB");
        say!("drivers, so HID and the CDC port work with no setup step.");
        emit(serde_json::json!({ "ok": true, "checks": [] }));
        return Ok(());
    }

    say!("=== OPad Linux Setup ===");
    // The same file the packages install, so the two cannot drift apart
    let udev_rule = include_str!("../../../packaging/linux/udev/70-opad.rules");

    let installed = UDEV_RULE_PATHS
        .iter()
        .map(|p| (*p, std::fs::read_to_string(p).ok()));
    let udev = udev_rule_state(installed, udev_rule);
    let udev_json = match &udev {
        UdevRuleState::Installed(path) => serde_json::json!({
            "name": "udev_rule", "ok": true, "state": "installed", "path": path,
        }),
        UdevRuleState::Differs => serde_json::json!({
            "name": "udev_rule", "ok": false, "state": "differs",
        }),
        UdevRuleState::Missing => serde_json::json!({
            "name": "udev_rule", "ok": false, "state": "missing",
        }),
    };
    match udev {
        UdevRuleState::Installed(path) => {
            say!("✓ udev rule for non-root CDC access is installed ({path})");
        }
        UdevRuleState::Differs => {
            say!("⚠ an installed udev rule differs from the rule this build ships.");
            print_udev_install_hint(udev_rule, "To update it, run:");
        }
        UdevRuleState::Missing => {
            // Packages and `make install` ship the rule; only a source build
            // installed per-user (make install-user) lands here.
            say!("udev rule for non-root CDC access is not installed.");
            print_udev_install_hint(udev_rule, "To install it, run:");
        }
    }

    // Yama: can tosu read osu!'s memory at all?
    let ptrace = opad_tosu::ptrace_access();
    let ptrace_json = match &ptrace {
        opad_tosu::PtraceAccess::Blocked { scope, fix } => serde_json::json!({
            "name": "osu_memory_access", "ok": false, "state": "blocked",
            "ptrace_scope": scope.to_string(), "fix": fix.to_string(),
        }),
        opad_tosu::PtraceAccess::Unknown { scope, fix } => serde_json::json!({
            "name": "osu_memory_access", "ok": true, "state": "unknown",
            "ptrace_scope": scope.to_string(), "fix": fix.to_string(),
        }),
        opad_tosu::PtraceAccess::Capable { scope } => serde_json::json!({
            "name": "osu_memory_access", "ok": true, "state": "capable",
            "ptrace_scope": scope.to_string(),
        }),
        opad_tosu::PtraceAccess::Unrestricted => serde_json::json!({
            "name": "osu_memory_access", "ok": true, "state": "unrestricted",
        }),
    };
    match ptrace {
        opad_tosu::PtraceAccess::Blocked { scope, fix } => {
            say!();
            say!("⚠ kernel.yama.ptrace_scope is {scope}: tosu cannot read osu!'s memory,");
            say!("  so the pad shows no live gameplay data. To fix:");
            say!("    {fix}");
            say!("  See docs/troubleshooting.md §2.");
        }
        opad_tosu::PtraceAccess::Unknown { scope, fix } => {
            say!();
            say!("kernel.yama.ptrace_scope is {scope} and `getcap` is not installed, so");
            say!("whether tosu may read osu!'s memory is unknown. If the pad shows no live data:");
            say!("    {fix}");
        }
        opad_tosu::PtraceAccess::Capable { scope } => {
            say!("✓ Yama ptrace_scope {scope}, and tosu has cap_sys_ptrace");
        }
        opad_tosu::PtraceAccess::Unrestricted => {}
    }

    say!("Setup check completed.");
    let ok = udev_json["ok"] == true && ptrace_json["ok"] == true;
    emit(serde_json::json!({ "ok": ok, "checks": [udev_json, ptrace_json] }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_udev_rule_check_compares_against_the_embedded_rule() {
        let rule = "SUBSYSTEM==\"tty\", ATTRS{idVendor}==\"303a\", MODE=\"0666\"\n";
        let etc = "/etc/udev/rules.d/70-opad.rules";
        let lib = "/usr/lib/udev/rules.d/70-opad.rules";
        let state = |e: Option<&str>, l: Option<&str>| {
            udev_rule_state(
                [(etc, e.map(str::to_owned)), (lib, l.map(str::to_owned))],
                rule,
            )
        };
        assert_eq!(state(None, None), UdevRuleState::Missing);
        // A package install (usr/lib only) counts as installed
        assert_eq!(state(None, Some(rule)), UdevRuleState::Installed(lib));
        assert_eq!(state(Some(rule), None), UdevRuleState::Installed(etc));
        // A trailing newline difference is not a real difference
        assert_eq!(
            state(Some(rule.trim_end()), None),
            UdevRuleState::Installed(etc)
        );
        // An old copy in one place does not hide a current one in the other
        assert_eq!(
            state(Some("# old rule\n"), Some(rule)),
            UdevRuleState::Installed(lib)
        );
        assert_eq!(state(Some("# old rule\n"), None), UdevRuleState::Differs);
    }
}
