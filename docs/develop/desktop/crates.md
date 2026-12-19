---
title: Shared Crates Reference
description: Responsibilities, key types and constants of the nine library crates in desktop/crates/.
sidebar:
  order: 5
---

The desktop workspace ([/desktop/Cargo.toml](https://github.com/OPad-dev/OPad/blob/main/desktop/Cargo.toml)) splits shared logic into nine library crates under `desktop/crates/`. How they fit together: [Desktop Suite Overview](overview.md).

## 1. `opad-model`

[/desktop/crates/opad-model/src/lib.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-model/src/lib.rs). Domain types shared by every binary, with no dependency on the other crates:

- Core structs, re-exported from the crate root so callers name them `opad_model::X`: `DeviceInfo`, `CounterState`, `Key3Counters`, `LatencyStats` (`device.rs`); `DeviceConfig`, its validation, `KEY_PINS` and `SwipeAction` (`config.rs`); `HeKeyConfig`, `he_effective`, `HeCalibrationStatus`, `HeLiveSample` (`he.rs`); `hid_usage_to_char`/`char_to_hid_usage` (`hid.rs`); `JsonBackup` (`backup.rs`); `DEFAULT_KEY3_HID_USAGE = 0x06`.
- `pad_contract` ([/desktop/crates/opad-model/src/pad_contract.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-model/src/pad_contract.rs)): every value the pad also defines (config defaults and ranges, `HID_USAGE_RANGE`, Hall Effect defaults and `HE_PCT_FULL`, USB IDs, partition offsets, `BOARD_PROFILE`), the `from_wire`/`to_wire` functions of the model's enums and Hall Effect key settings (`HeWireFields`), and the defaults a value missing from older firmware reads as. It takes plain integers, so the model has no prost dependency. [/desktop/crates/opad-model/tests/firmware_contract.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-model/tests/firmware_contract.rs) pins these values, the diagnostic event ids, the carrier pins and the result animation ids against the firmware sources, so a firmware change that moves one fails `cargo test`; opad-device's tests pin the enums against `opad.proto`.
- Submodules: `paths` (per-OS data, config and socket paths, [/desktop/crates/opad-model/src/paths.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-model/src/paths.rs)), `board_test` (the pad's raw PCB measurements in `board_test/report.rs`, and the checks that grade them, one function per step, in `board_test/checks.rs`), `diag` (names and formats the firmware's diagnostic events), `log`, `result_anim`, `swipe` (swipe actions and `OSU_SHORTCUTS`, cross-checked against the firmware's `SWIPE_LABELS`), `tap_rate`, `ui_source`.

## 2. `opad-protocol`

[/desktop/crates/opad-protocol/src/lib.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-protocol/src/lib.rs). The serial codec:

- `build.rs` compiles [/protocol/opad.proto](https://github.com/OPad-dev/OPad/blob/main/protocol/opad.proto) with `protox` + `prost`; no external `protoc`.
- Legacy, marked (`0xAA 0x55`) and checked (`0xAA 0x5A` + CRC-16/CCITT-FALSE, `crc16`) framing. Format: [Serial Wire Protocol](../../reference/serial-protocol.md).

## 3. `opad-ipc`

[/desktop/crates/opad-ipc/src/lib.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-ipc/src/lib.rs). Local IPC between the daemon, the GUI and `opadctl`:

- Unix stream socket (directory `0700`, socket `0600`) in [/desktop/crates/opad-ipc/src/transport/unix.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-ipc/src/transport/unix.rs); Windows named pipe `\\.\pipe\opad-ipc-<SID>` with the protected DACL `D:P(A;;GA;;;SY)(A;;GA;;;<SID>)` in [/desktop/crates/opad-ipc/src/transport/windows.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-ipc/src/transport/windows.rs).
- `u32` little-endian length prefix + UTF-8 JSON (`MAX_REQUEST_FRAME_SIZE = 1 MiB`, `MAX_RESPONSE_FRAME_SIZE = 8 MiB`, `IPC_PROTOCOL_VERSION = 1`). Message catalogue: [IPC Reference](../../reference/ipc.md).

## 4. `opad-storage`

[/desktop/crates/opad-storage/src/lib.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-storage/src/lib.rs). SQLite persistence in `opad.db`:

- WAL mode and foreign keys on open; embedded migrations up to schema v19 (`schema_migrations`, `device_state`, `config`, `layouts`, `app_state`, `tap_attempts` and the other tap-stat tables in [/desktop/crates/opad-storage/src/tap_stats.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-storage/src/tap_stats.rs)).
- `list_device_states` / `load_latest_device_state` return each stored pad as a `StoredDevice` (`device_id`, `board_profile`, `firmware_version`, `last_seen_at`) with its counters: only what is stored, so nothing the pad reports on connect (key count, protocol, module) is made up for a pad that is not connected. The daemon starts with no `device_info` and the last pad's counters.
- The gameplay write guard: while the daemon has writes disallowed (`PLAYING`, `COOLDOWN`), every write returns `StorageError::WritesBlocked`. Also `reconcile_counters`.

## 5. `opad-device`

[/desktop/crates/opad-device/src/lib.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-device/src/lib.rs). The serial device manager:

- **Discovery**: a port is a pad when its VID is Espressif (`ESPRESSIF_VID = 0x303A`, the only one OPad firmware has used) **and** its product string contains "OPad" or its serial starts with `OPAD-` (or `OSUPAD-` on old firmware). It does **not** match on the PID, so `303a:8415` and the release candidates' `303a:4001` both connect. A port with no strings gets a Hello probe. The ROM bootloader (`ESP_ROM_BOOTLOADER_PID = 0x1001`) and system serial ports are skipped. Ports are rescanned every 400 ms (`PORT_SCAN_INTERVAL`).
- **Handshake**: Hellos alternate marked and legacy framing every 400 ms (`HELLO_RETRY`) until the pad answers; a `HelloAck` with `frame_crc` switches commands to checked frames ([App and Pad Versions](../../explanation/app-and-pad-versions.md)).
- **Capabilities and wire mapping**: what the connected pad can do is one `Capabilities` value built from its `HelloAck` ([/desktop/crates/opad-device/src/capabilities.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-device/src/capabilities.rs)), replaced whole on every `HelloAck` and read through `DeviceManager::capabilities()`, which gives the default (nothing supported) while no pad is connected. The pad's messages become model types, and the model's become messages, in [/desktop/crates/opad-device/src/convert.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-device/src/convert.rs) (`device_config_from`, `config_payload`, `handle_device_message`), on top of `opad_model::pad_contract`.
- **Events**: `DeviceEvent` on a broadcast channel (`EVENT_BUFFER = 256`): `Connected`, `Ownership { owner_id }`, `Disconnected`, `Counters`, `StatusUpdate` and others. The daemon decides what ownership means.
- **Flashing** ([/desktop/crates/opad-device/src/flash.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-device/src/flash.rs)), wrapping pinned `espflash` **4.6.0**:
  - `enter_bootloader` tries `BOOT_TRIGGERS` (the `BOOTLOADER` command, then the 1200-baud touch) and waits for `303a:1001`;
  - `plan_app_update` + `otadata_image` write the new image to the slot not running (`APP_PARTITION_OFFSET = 0x20000` or `OTA_1_OFFSET = 0x220000`) and point `otadata` (`OTADATA_OFFSET = 0xf000`) at it as a new image, so the bootloader rolls back if it never confirms;
  - `write_images`, `flash`, `recover` (full image set to a pad that does not enumerate as OPad, [Recovery](../../recovery.md)), `wait_for_port`, `wait_until_openable`. `write_images` asks the espflash it found for its version and warns, without stopping, when it is not `ESPFLASH_VERSION` (a test keeps that constant equal to the Makefile's); only a source build without the bundled copy finds another;
  - `app_flash` ([/desktop/crates/opad-device/src/app_flash.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-device/src/app_flash.rs)) is an app update in one place: `install_app` plans the slot not running, takes the port through a `PortLease`, always gives it back, and judges the pad's return through a `PadWatcher` within `ROLLBACK_WINDOW = 45 s` (`Updated`, `RolledBack`, `NotBack`). The daemon (its device loop, for its own updates), `opadctl flash` through the daemon, and `opadctl flash` with no daemon (`LocalPad`) are its three callers;
  - `reset_to_app` leaves download mode with an RTC watchdog reset through its own `WRITE_REG` (espflash's `--after watchdog-reset` is a no-op on the S3);
  - `check_esp32s3_image` / `check_esp32s3_image_file` reject an image for another chip.

## 6. `opad-layout`

[/desktop/crates/opad-layout/src/lib.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-layout/src/lib.rs). Layout schema, validation (`SCREEN_W` × `SCREEN_H` = 320×240, `MAX_WIDGETS = 32`) and wire / NVS packing that matches the firmware's `ui_layout_t` ([firmware UI](../firmware/ui.md#layouts-and-deferred-persistence-ui_storec)).

## 7. `opad-ui-preview`

[/desktop/crates/opad-ui-preview/src/lib.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-ui-preview/src/lib.rs). Compiles the firmware's `ui/core` and LVGL for the host (`csrc/preview.c`) and renders RGBA buffers, so the GUI's Screen Designer shows what the pad will draw. When LVGL or the firmware's `sdkconfig` is missing, `build.rs` warns and builds `csrc/preview_stub.c` instead: a mock renderer around the firmware's own `ui_model.c` and `ui_defaults.c` (with a one-line `lvgl.h` from `csrc/stub`), so the stub's structs, sources, validation and default layouts are the firmware's.

## 8. `opad-tosu`

[/desktop/crates/opad-tosu/src/lib.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-tosu/src/lib.rs). `tosu` integration (pinned **v4.26.2**):

- `TosuManager`: WebSocket client for the v2 and precise sockets (`parse_tosu_v2_json`, `parse_precise_keys`), publishing telemetry, key counts and a connected flag.
- `spawn_tosu_supervisor` / `TosuSupervisor`: runs `tosu` as a child process, found by `find_tosu()` (the tosu picked in Settings, which the daemon keeps in `<data dir>/tosu_path` and hands over with `set_custom`; `$OPAD_TOSU_PATH`, `~/.local/opt/tosu/tosu`, `tosu` on `$PATH`, then the bundled copy last, so a user-installed tosu always wins), with forced `tosu.env` settings.
- `ptrace_access()` / `yama_ptrace_scope()`: explains on Linux when Yama blocks `tosu` from reading osu!'s memory.
- `offsets` ([offsets.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-tosu/src/offsets.rs)): reads from tosu's output that it has no offsets for the running osu!lazer (`news`), names where to download them (`sources`), checks a file is that version's (`check`) and where tosu caches it (`cache_dir`). No IO: the daemon's `tosu_offsets` does the rest. `TosuSupervisor::restart` restarts the supervised tosu.

## 9. `opad-update`

[/desktop/crates/opad-update/src/lib.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-update/src/lib.rs). Signed updates for the app, `tosu` and firmware ([Updates and Automatic Rollback](../../explanation/updates-and-rollback.md)):

| Module | Role |
|---|---|
| `verify` | minisign Ed25519 signatures (`RELEASE_KEY`; `TEST_KEY` only with `OPAD_TRUST_TEST_KEY=1` or `/etc/opad/trust-test-key`) and SHA-256 hashes |
| `manifest`, `client`, `http` | Feed parsing and fetching; `client` honours `OPAD_MANIFEST_URL` |
| `origin` | `InstallOrigin` (`Windows`, `Deb`, `Rpm`, `Aur`, `AppImage`, `User`, `Source`, `Unknown`) decides how an app update is applied |
| `gate`, `schedule`, `rollout` | `may_update_now` (never during gameplay), the user's schedule, staged rollout |
| `download`, `app`, `tosu`, `firmware`, `helper`, `version` | `write_atomic` downloads, per-component apply, the privileged helper protocol, version comparison |

Binaries: `opad-feed` ([/desktop/crates/opad-update/src/bin/opad-feed.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-update/src/bin/opad-feed.rs): builds, signs and verifies feeds) and `opad-update-helper` (run as root through `pkexec` on Linux; checks a `.deb` / `.rpm` / Arch package against the signed feed and installs it, [/desktop/crates/opad-update/src/helper.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-update/src/helper.rs)).
