---
title: opadctl CLI Tool Architecture
description: Implementation reference for the opadctl command-line utility, clap parsing, IPC client dispatch, and standalone serial flashing/recovery.
sidebar:
  order: 4
---

`opadctl` ([/desktop/cli/src/main.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/cli/src/main.rs)) is OPad's Clap-based CLI for status queries, counter sync/reset, JSON backups, log monitoring, latency/tap-rate inspection, board tests, environment setup, and hands-free USB flashing/recovery.

`main.rs` connects (`connect`) and hands each command to its module (`run`). The commands live beside it, one module per group: `args.rs` (the clap types and `Action`), `output.rs` (exit codes, `--json`, `say!`), `status.rs`, `counters.rs`, `backup.rs`, `stats.rs` (`stats` and `latency`), `logs.rs`, `update.rs`, `pad.rs` (`pad restart`, `test`, `animation`), `flash.rs` (`flash`, `recover`, `pad bootloader`) and `doctor.rs`. <!-- src: /desktop/cli/src/main.rs#run -->

## Execution Modes

```mermaid
flowchart TD
    A["opadctl COMMAND"] --> B{command}
    B -->|"status, sync, reset, export, import, monitor,<br/>firmware-update, update, latency, stats,<br/>board-test, animation, restart"| IPC["IPC client:<br/>connect_and_handshake, IpcRequest / IpcResponse"]
    IPC --> D["opad-daemon"]
    B -->|"flash, recover, bootloader"| P{"daemon running?"}
    P -->|yes| PF["PrepareFlash: daemon releases the CDC port"]
    P -->|no| HW
    PF --> HW["opad_device::flash<br/>(espflash 4.6.0)"]
    HW -->|"flash / recover done"| FF["FinishFlash: daemon reconnects and verifies"]
    HW -->|"bootloader, or a failure"| RD["ResumeDevice: port handed back, no verification"]
    B -->|setup| L["Local checks only, no daemon"]
```

1. **IPC client**: `opad_ipc::connect_and_handshake()`, typed `IpcRequest` frames, formatted `IpcResponse` output ([IPC Reference](../../reference/ipc.md)).
2. **Direct hardware (`flash`, `recover`, `bootloader`)**: with the daemon running, `PrepareFlash` makes it release the serial port; then the `opad_device::flash` routines talk to the pad and its ROM bootloader (`303a:1001`) ([crates](crates.md#5-opad-device)). Afterwards `FinishFlash` resumes the daemon and verifies the new firmware, or `ResumeDevice` hands the port back without waiting for the app (after `bootloader`, or when the flash failed). Without a daemon these commands work standalone.
3. **Local setup (`setup`)**: checks the Linux udev rule (`/etc/udev/rules.d/70-opad.rules` or `/usr/lib/udev/rules.d/70-opad.rules`) and Yama `ptrace_scope` / `cap_sys_ptrace` with no daemon, or reports the inbox drivers on Windows.

## Subcommands

The public commands in [/desktop/cli/src/args.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/cli/src/args.rs) (`Cmd` and its groups), as `opadctl --help` lists them. Every command takes `--json`.
- `status`: daemon mode, pad info, running OTA slot, input module and HE calibration, counters, ownership, tosu state, latency (`p50`/`p99.9`/`max`) and config.
- `doctor`: checks this computer's setup (the Linux udev rule and Yama `ptrace_scope` / `cap_sys_ptrace`, or the inbox drivers on Windows) with no daemon, and changes nothing.
- `counters sync` / `counters reset [--yes]`: a sync now (`IpcRequest::ForceSync`), or the generation-bumping reset to zero.
- `backup export <FILE>` / `backup import [--yes] <FILE>`: `JsonBackup` files; import previews first.
- `stats [--period <DAYS>]`: attempt and history tap rates in KPM; `--period` sets the history period (`0` = all time).
- `latency` / `latency reset`: device-measured keypress-to-HID latency (`p50`, `p99`, `p99.9`, `max`, deferred count), or clearing it.
- `logs [-l <LIMIT>] [-f] [--level <LEVEL>] [--source <SOURCE>]`: the last `LIMIT` (default 50) daemon, pad, program and tosu log entries; `-f` follows them.
- `update` (`status`, `check`, `install`, `channel`, `auto`): app, tosu and firmware updates. `check` waits for a check finished after it asked.
- `pad restart`, `pad test`, `pad animation <NAME> [GRADE]`: restart once idle, the carrier and module board test, a result animation preview.
- `pad flash [--port <PORT>] [--full] <FIRMWARE>` (also `flash`): inactive-slot OTA update, or `--full` recovery flash. Without a daemon it asks the pad for its running slot.
- `pad recover [--timeout <SECONDS>] <FIRMWARE>` (also `recover`): waits for the ROM bootloader after a replug and writes the full image set; no BOOT or RESET button ([Recovery](../../recovery.md) §7.6–7.7).
- `pad bootloader [--port <PORT>]`: reboots the pad into ROM download mode (`303a:1001`) and leaves it there.

The old flat names (`sync`, `reset`, `export`, `import`, `monitor`, `firmware-update`, `restart`, `board-test`, `animation`, `bootloader`) still work and are hidden from the help. `freaky67` (alias `easter-egg`) sends `IpcRequest::TriggerEasterEgg`. User-facing usage and examples: [opadctl Reference](../../reference/opadctl.md).
