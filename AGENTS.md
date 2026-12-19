# AGENTS.md

Rules for anyone working on this repository with the help of an AI tool
(Claude Code, Codex, Copilot, Cursor, Gemini, Aider, ...), and for the AI
itself. Human contributors are welcome to follow it too.

OPad is a low-latency three-key osu! keypad (osu! plays with two; the third is
for play style) on the Waveshare ESP32-S3-Touch-LCD-2,
with a Rust desktop suite (daemon, GUI, `opadctl`) for Linux and Windows 10/11.
See [README.md](README.md) for the overview and [docs/](docs/README.md) for
details.

---

## 1. Product rules (never trade these away)

1. **Latency always wins.** If a feature measurably worsens key latency or
   latency jitter, it is reduced, deferred, frozen during gameplay, or removed.
   Nothing joins the keypress path: the screen, storage, tray and tosu all stay
   off it. If a change touches `firmware/main/input/` or `firmware/main/usb/`,
   say how it affects latency and how you checked.
2. **The pad is a keyboard with no software installed.** It is a 1000 Hz USB
   HID keyboard that needs no driver and no setup on Linux or Windows 10/11.
   The desktop software is optional and only adds features. Never make basic
   typing depend on the daemon, the GUI or a driver.
3. **The app and the pad update independently.** Every protocol or wire-format
   change must work both ways: new app with old firmware, and old app with new
   firmware. Detect and negotiate instead of switching formats (for example,
   the pad answers in the framing the host used). Never tell a user to "update
   both together". State the result in the commit (see §3).
4. **The touchscreen is the fourth button.** It must give a clean press, a held
   state while the finger stays down, and a clean release, not just tap
   detection. During a map a resting finger is Quick Retry (`` ` ``), and a
   swipe never sends it; outside a map a tap sends nothing. Each swipe
   direction runs a configurable action (defaults: up/down volume, osu!'s when
   osu! is active and the system's otherwise; left/right previous/next track).
   Nothing extra is drawn during a map, and swipes never put Alt or another
   key in the keyboard report mid-map. With no host or no tosu, every touch is
   Quick Retry. Keep it cheap on CPU (idle on the touch interrupt, poll only
   while a finger is down). The one exception: an uncalibrated Hall Effect
   pad is locked to its calibration screen, where touch is only that
   screen's button, swipes are off and no key is sent
   (`docs/specs/v2-hall-effect-decisions.md` D7).
5. **Never the BOOT or RESET buttons.** Flashing, updating and recovering a
   pad all happen over USB or serial. Never tell anyone to press them, not even
   as a fallback. An update must not be able to strand a pad: it goes to the
   other OTA slot and rolls back unless the host configures USB, and a pad that
   does not enumerate at all is recovered with `opadctl recover` and a replug
   (see `docs/recovery.md` §7.6–7.7).
6. **Every key comes from a finger.** The pad sends a key only when a
   switch is pressed or the touchscreen is touched. No macros, auto-tap,
   scripted or timed input, and no host-to-pad message that makes the pad
   press a key. Pull requests that add any of these are not accepted, not
   even as an opt-in or a test mode.

## 2. Workflow

- **Maintainer:** work in a worktree on its own branch, then fast-forward
  merge into `main`.
- **Everyone else:** fork the repository, branch in your fork, and open a pull
  request against `main`.
- **History stays linear:** rebase, no merge commits.
- **Branches only exist while work is happening on them.** After merging,
  delete the branch locally and on the remote, and remove its worktree.
- **Test before you call it done** (see §4). If something could not be tested,
  for example no pad was connected, say so in the PR or commit. Never claim it
  works.

## 3. Commits

- **Sign as yourself.** Commit with your own name and email. An AI tool must
  never make itself the author.
- **Disclose AI use** with one trailer at the end of the message:
  - `AI: assisted`: a person wrote or directed the change and an AI helped;
  - `AI: generated`: an AI wrote all of it, a person reviewed and committed it.

  No trailer means no AI was used. Replace tool-specific attribution lines
  (`Co-Authored-By: <model>`, session links) with this trailer.
- **Conventional commits:** `type(scope): subject`. Write the subject as a
  plain statement of the behaviour, for example
  `fix(ppm): replays are not measured, and tosu-timed peaks need 0.4 s`.
- **Reference the issue or review finding** in the subject: `(#2)`, `(DA#9)`.
- **Protocol/IPC compatibility:** when relevant, add a trailer such as
  `Compatibility: no protocol change.` or a line explaining how old and new
  versions interoperate.

Example:

```
feat(touch): hold state survives a missed release read (#14)

The release needs two empty reads in a row, so one noisy read no
longer ends a hold.

Compatibility: no protocol change.
AI: assisted
```

## 4. Build and test

| What | Command |
|---|---|
| Everything CI checks on the desktop side + firmware host tests | `make check` |
| All of CI on the lab's mini PC, then push `main` | `make push` (`make lab-ci` runs the lab only) |
| Desktop | `cd desktop && cargo build` |
| Firmware (ESP-IDF **v5.5.2**) | `cd firmware && idf.py set-target esp32s3 build` |
| Regenerate protobuf | `./scripts/gen_proto.sh` |
| Debug firmware (the build the app installs for a bug report) | `scripts/build_debug_firmware.sh` (into `firmware/build-debug`, published as `opad-firmware-debug.bin`) |
| Flash a pad | `opadctl flash firmware/build/opad-firmware.bin` (other OTA slot, rolls back if it never enumerates) |
| Recover a pad that does not show up as OPad | `opadctl recover firmware/build`, then replug it |

`make check` runs `cargo fmt --check`, clippy with `-D warnings`, the workspace
tests, `cargo deny check` (install it with `cargo install cargo-deny`) and
`firmware/test/host/run_tests.sh`. CI additionally:

- builds and tests on Windows (the GUI is a separate job);
- regenerates protobuf and fails on any diff;
- builds the firmware in `espressif/idf:v5.5.2`;
- checks licences (REUSE via `scripts/check_reuse.py`, cargo-deny, third-party
  notices).

CI does not run on pushes. `main` goes to GitHub only after the lab ran all
of it on that exact commit (`scripts/ci/lab-ci.sh`: Linux jobs in the mini
PC's `ci-linux` VM, Windows jobs on the mini PC); `make hooks` installs the
pre-push hook that enforces it. GitHub runs the same jobs
(`scripts/ci/jobs.sh`, `jobs.ps1`) on pull requests, by hand, and before
every release build. A change to a check goes in those scripts, never only
in `ci.yml`.

The firmware builds on any machine with ESP-IDF v5.5.2. Build it before calling
a firmware change unverified. Changes that touch input, USB, touch or the
screen also need a test on a real pad; `docs/testing-checklist.md` has the rows
to follow.

## 5. Rules that are easy to break

- **Generated protobuf:** `firmware/main/protocol/opad.pb.c/.h` are
  generated. Edit `protocol/opad.proto` (and `opad.options`), then run
  `scripts/gen_proto.sh`. Never hand-edit the generated files. Vendored nanopb
  lives in `firmware/main/protocol/nanopb/`; don't modify it.
- **`sdkconfig.defaults`:** after editing it, delete `firmware/sdkconfig` and
  rebuild. `idf.py fullclean` keeps the old saved config, so the edit silently
  does nothing. A stale one once built firmware with one HID interface fewer
  than the descriptor declares, which the host refuses (`can't set config #1,
  error -32`); `usb_descriptors.c` now fails the build on that.
- **Pinned versions:** don't bump these casually:
  - espflash **4.6.0** (checksum in the `Makefile`): a different version once
    silently stopped resetting the S3 out of download mode;
  - tosu **v4.26.2**;
  - LVGL as locked in `firmware/dependencies.lock`.
- **Licensing:** the repo is REUSE compliant. New files need licence info
  (header or `REUSE.toml`). Nothing of unknown origin or licence goes in,
  memes included; `scripts/embed_easter_egg.py` asks for both.
- **Never commit** `build/`, `target/`, `dist/`, `sdkconfig`,
  `managed_components/`, or anything from `.tools/`.

## 6. Hardware and debugging facts

- **Keys "do nothing" after a pin change:** first compare the GPIO label the
  wire is actually on (silkscreen) with Key Pins in `opadctl status`. Only then
  suspect the firmware. The GUI dropdown names schematic header positions
  ("GPIO14 (P2 pin 11)"), which is easy to mix up with the silkscreen.
- **Serial port busy:** the daemon holds the pad's CDC port (`/dev/ttyACM0`,
  or a COM port on Windows). Stop it, or use `opadctl flash`, which asks it to
  release the port.
- **USB reboot into download mode** (`reboot_to_rom_download()` in
  `firmware/main/usb/usb_cdc.c`, host side in
  `desktop/crates/opad-device/src/flash.rs`). These rules were hard to find:
  - the host must see a real detach (SE0 about 300 ms) and then a re-attach,
    or it fails with `error -71` and the app comes back;
  - set `dp_pullup` back to 1 *before* dropping the pull override, or the board
    vanishes from the bus until a replug and `opadctl recover`;
  - call `tud_disconnect()`, never `tinyusb_driver_uninstall()`, which frees
    mutexes other tasks still use;
  - leaving download mode needs an RTC watchdog reset. espflash's own
    `--after watchdog-reset` is a silent no-op on the S3, so the flasher runs
    with `--after no-reset-no-stub` and resets with its own `WRITE_REG`.
- **USB IDs:** app `303a:8415` (Espressif-granted; release-candidate
  firmware used `303a:4001`), ROM bootloader `303a:1001`.
- **VMs:** with the pad passed through to a VM, flashing fails because the
  pad's USB ID changes mid-flash. Test flashing on bare metal.
- **Board:** Waveshare ESP32-S3-Touch-LCD-2. Schematic:
  <https://files.waveshare.com/wiki/ESP32-S3-Touch-LCD-2/ESP32-S3-Touch-LCD-2-SchDoc.pdf>

  | Pin | P1 | P2 |
  |---|---|---|
  | 1 | IO2 | 3V3 |
  | 2 | IO4 | GND |
  | 3 | IO6 | IO43 (UART0) |
  | 4 | IO16 | IO44 (UART0) |
  | 5 | IO17 (pulled down) | IO47 (touch/IMU I2C) |
  | 6 | IO18 | IO48 (touch/IMU I2C) |
  | 7 | IO21 | IO15 |
  | 8 | IO8 | IO13 |
  | 9 | IO7 | IO11 |
  | 10 | IO10 | IO12 |
  | 11 | IO20 (USB D+) | IO14 (Key 1 default) |
  | 12 | IO19 (USB D-) | IO9 (Key 2 default) |
  | 13 | GND | GND |
  | 14 | 5V (raw VBUS) | VBAT |

## 7. Documentation

- `docs/` was checked against the code, but the code and `git log` are
  always authoritative: when they disagree, the doc is wrong.
- Every factual claim in a doc comes from a source file read while writing it,
  and cites that path.
- When code and docs disagree, the code wins: fix or delete the doc.
- No placeholder pages.
- Old reviews and snapshots belong in `docs/history/`; they record what
  happened, they are not current guidance.

## 8. How an AI should behave here

- Read the code before stating how it works; don't trust these docs over it.
- Keep changes scoped to the task. Ask before changing the protocol, the
  keypress path, pinned versions or the user-facing UX.
- Match the surrounding code's style and comment density.
- Report results honestly: failing tests, skipped steps and untested hardware
  are said plainly.
- Don't push, open PRs, delete branches or flash hardware unless the person
  you're working with asked for it.
