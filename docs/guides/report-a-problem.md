---
title: Reporting a Problem
description: Save OPad's report file for a bug report and, for a problem with the keys, record it with the debug firmware first.
sidebar:
  order: 9
---

When something does not work, the app can put everything a developer needs in one file. For a problem with the keys themselves (a press you did not make, one that was missed, a key that lets go) the pad can also record what it reads, with the debug firmware.

## Save the report

1. Open OPad and go to **Troubleshooting**, then the **Report** tab.
2. Press **Save report…** and choose where to save it.

The file is a `.zip` with three things in it: <!-- src: /desktop/gui/src/report.rs#archive -->

| File | What it holds |
|---|---|
| `summary.txt` | The app version and system, whether the service runs, the pad's firmware, slot, board and input module, and for Hall Effect which keys are calibrated and whether readings were lost. |
| `report.json` | The same in detail: the pad's settings and calibration, counters, the board test and key test results, latency figures and the latest log lines. |
| `he-debug.log` | Only if the pad ran the debug firmware on this PC: what the pad recorded, the newest 40 MB of it. |
<!-- src: /desktop/gui/src/troubleshooting/report.rs#generate_diagnostic_bundle, /desktop/gui/src/troubleshooting/mod.rs#report_summary, /desktop/gui/src/report.rs#debug_log -->

It holds no text you typed and no files of yours. It does hold the pad's ID and log lines, which can name folders on your PC. A GitHub issue is public, and so is a file attached to one: open the `.zip` first if you want to see what you are sending.

## Open a bug report

Press **Report a bug on GitHub**. The bug form opens in your browser with the summary, your system and your input module filled in. Drag the saved `.zip` into its **Report file** box, and write what happened and how to make it happen again. <!-- src: /desktop/gui/src/report.rs#Summary, /.github/ISSUE_TEMPLATE/bug_report.yml -->

**Copy summary** puts the same summary on the clipboard, for a message somewhere else.

## Record a key problem with the debug firmware

The debug firmware is the pad's normal firmware with a recorder added: it writes down every press and release with the twelve readings before it, each key's range once a second, and what else the pad was doing. <!-- src: /firmware/main/input/he_debug.h --> It adds latency, so it is for finding a problem, not for playing.

1. In **Troubleshooting → Report**, under **Debug Firmware**, press **Install debug firmware…** and confirm. The pad keeps working while it installs and restarts once. Your settings, calibration and counters are kept. <!-- src: /desktop/crates/opad-update/src/firmware.rs#debug_consent_text -->
2. Use the pad until the problem happens again. OPad's service must be running: it is what saves the recording. <!-- src: /desktop/daemon/src/he_debug_log.rs -->
3. Press **Save report…**. The recording is added to the report.
4. Press **Back to normal firmware…** (also in the yellow bar at the top of the app).

While the debug firmware is installed, the app shows a yellow bar on every page that says so. <!-- src: /desktop/gui/src/main.rs#on_debug_firmware -->

If you forget to go back, OPad does it for you: the debug firmware stays through one newer firmware version, and when a second one is published OPad installs the normal firmware once the pad has gone 30 minutes unused, even with automatic firmware updates turned off. <!-- src: /desktop/crates/opad-update/src/firmware.rs#debug_stay, /desktop/daemon/src/firmware_update.rs#unasked -->

The button is off, with the reason under it, when the debug firmware cannot be installed right now: during a map, with no pad connected, or when the published firmware is from before debug builds existed. <!-- src: /desktop/daemon/src/firmware_update.rs#switch_refusal -->

From a terminal the same is `opadctl update debug-firmware on` and `opadctl update debug-firmware off` ([opadctl reference](../reference/opadctl.md)).

The debug firmware is also a file on every firmware release's page, `opad-firmware-debug.bin`, next to the normal `opad-firmware.bin`. Downloaded by hand, either installs with `opadctl flash <file>` ([Updating the firmware](update-firmware.md)). <!-- src: /.github/workflows/release-firmware.yml -->
