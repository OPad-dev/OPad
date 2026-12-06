---
title: Firmware Input Subsystem
description: Implementation reference for the firmware input pipeline, eager mechanical debouncing, Key 3, Hall Effect V1/V3 sampling and Rapid Trigger, the calibration lock, module monitoring, and unified key event dispatch.
sidebar:
  order: 2
---

The input subsystem reads mechanical switches or Hall Effect sensors, decides presses (debounce or Rapid Trigger), counts them, and hands each change to the USB HID layer. Every task on this path runs on **core 0** at `configMAX_PRIORITIES - 1`, from IRAM ([overview](overview.md#the-keypress-path)). Source: [/firmware/main/input/](https://github.com/OPad-dev/OPad/tree/main/firmware/main/input).

> [!IMPORTANT]
> Anything changed under `firmware/main/input/` must say how it affects key latency and how that was checked ([/AGENTS.md](https://github.com/OPad-dev/OPad/blob/main/AGENTS.md) §1.1), and needs a run on a real pad ([Testing Checklist](../../testing-checklist.md) §1).

## Which Key Source Runs

`app_main` picks the key source once, at boot, from the module ID (`board_detect_module()` in [/firmware/boards/waveshare_esp32s3_touch_lcd_2/board.c](https://github.com/OPad-dev/OPad/blob/main/firmware/boards/waveshare_esp32s3_touch_lcd_2/board.c), thresholds in [/firmware/main/input/module_id.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/module_id.h)):

| Module (`board_module_type_t`) | ID voltage | Keys come from |
|---|---|---|
| `BOARD_MODULE_NONE` (hand-wired) | ~0 V | `keypad.c` on the configured pins (defaults GPIO14 / GPIO9) |
| `BOARD_MODULE_MX_V3` | ~2.24 V | `keypad.c` on GPIO10 / GPIO7, plus Key 3 on GPIO6 (`keypad_set_key3_gpio(BOARD_MX3_KEY3_GPIO)`); keys off on a turned-over cable |
| `BOARD_MODULE_PROTOTYPE` (a module from before V3) | below 1.35 V | nothing: keys off with an LCD notice (`keys_unsupported` in `app_main.c`). The prototype modules never left the bench and nothing reads them |
| `BOARD_MODULE_HE_V3` | ~1.65 V | `he_backend.c` (always built in); the key pins are the module's SPI lines |

For HE and unsupported modules the keypad is disabled before its ISR is armed (`keypad_set_input_enabled(false)`) and the pins parked analog or detached, so analog sensor outputs can never type.

## Mechanical Keypad (`keypad.c`, `debounce.c`)

[/firmware/main/input/keypad.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/keypad.c), [/firmware/main/input/debounce.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/debounce.c):

- **ISR (`gpio_isr_handler`, `IRAM_ATTR`)**: on any edge of a key pin, takes `esp_timer_get_time()`, reads the pin and calls `debounce_step(..., DEBOUNCE_SOURCE_EDGE, s_config.debounce_us)` under `s_keypad_spinlock`. An accepted press calls `key_event_press_accepted()` right there; any accepted change wakes `keypad_task` with `vTaskNotifyGiveFromISR`. The ISR does not submit HID reports.
- **Eager debounce (`debounce_step`, pure C, host-tested)**:
  - `DEBOUNCE_SOURCE_EDGE`: a level different from `accepted_pressed` outside the lockout is accepted at once (`DEBOUNCE_ACTION_PRESS` / `DEBOUNCE_ACTION_RELEASE`) and starts a lockout of `lockout_us`; edges inside it are ignored. Range `DEBOUNCE_MIN_US = 500` to `DEBOUNCE_MAX_US = 20000`, default `DEBOUNCE_DEFAULT_US = 5000` ([/firmware/main/input/debounce.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/debounce.h)).
  - `DEBOUNCE_SOURCE_RESAMPLE`: once the lockout ends, `keypad_task` reads the pin once; if it settled opposite to `accepted_pressed`, that transition is applied (and counted, if a press) with a fresh lockout. It is timed from `first_suppressed_us`, the start of the latest run of suppressed edges that disagreed with `accepted_pressed`, when there was one.
- **`keypad_task` loop**: sleeps until notified or until the nearest lockout ends (`next_wait_ticks()`, over `key_engine_mx_lockout_remaining_us()`), then (1) resamples expired lockouts (`resample_expired_keys()`), (2) calls `key_event_report()` for every key whose state differs from what was reported (`report_key_changes()`), (3) applies a staged config (`apply_staged_changes()`), (4) steps pin detection (`detect_scan_step()`), (5) runs a requested line test (`line_test_step()`). The helpers are always inlined, so all of it runs from IRAM as part of `keypad_task`.
- **Staged config (`keypad_set_config`)**: keycode and pin changes wait until keys 1 and 2 are released, and key 3's usage and game keys until key 3 is, for every reader (switch, last report, `key_event`; `key_engine_staged_may_apply()` in [/firmware/main/input/key_engine.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/key_engine.h), host-tested), so a held key never changes keycode and only `keypad_task` touches key GPIOs. A failed pin move keeps the previous pins armed and records `DIAG_EVENT_CONFIG_REJECTED`.
- **Pin detection (`detect_scan_step`)**: pull-ups on every allowed free pin (`KEY_GPIO_ALLOWED` in [/firmware/main/config/config_validate.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/config/config_validate.c)); a pin held low for `DETECT_CONFIRM_US = 15000` µs wins. Polled every 10 ms between key events, so keys keep working. The protocol task refuses a request outside `IDLE` (`success = false`), and a map starting ends a running scan with no pin (`keypad_detect_pin_cancel()`, from `runtime_notify_gameplay`), so its pin setup never runs during play.
- **Line test (`keypad_line_test`)**: swaps each key pin's pull-up for a pull-down for `LINE_TEST_SETTLE_US = 300` µs to see an external pull-up or a short, then restarts debouncing from the pins. Used by the [board test](diag.md#carrier--input-module-pcb-self-test-board_testc).

## Hall Effect Input (`he_backend.c`)

[/firmware/main/input/he_backend.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_backend.c) feeds every frame through one step, `process_frame()`: each key's reading (mirrored for a reversed magnet, below), frame statistics, then the key engine (`key_engine_he_frame()` in [/firmware/main/input/key_engine.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/key_engine.c), pure C, host-tested by `test_key_engine`: health gate, `he_rt_step()` per key, logical state and edge time), then `key_event_press_accepted()` for each down event it returns. Design record: [/docs/specs/v2-hall-effect-decisions.md](../../specs/v2-hall-effect-decisions.md); concepts: [Hall Effect and Rapid Trigger](../../explanation/hall-effect.md).

| | The ADS7028 module (`he_spi_source.c`) |
|---|---|---|
| Sampling | GPTimer wakes `he_spi` every `HE_SPI_FRAME_US = 50` µs (20 kHz); ADS7028 auto-sequence over AIN5 / AIN4 / AIN3 = Keys 1 / 2 / 3 |
| Frame | 4 conversions read at 40 MHz on SPI3 (no DMA; after the first read, straight on the registers via `ads7028_read16_again`), the first dropped as stale; each CRC-checked (`ads7028.c`) and matched to its key by channel ID (`he_spi_frame.c`) |
| Who reports | The sampler task calls `publish()` itself (`on_spi_frame`), avoiding a hand-over to `he_task` that cost ~100 µs of tail |
| Keys | 3 (`HE_KEYS_MAX`) |

- **`publish()`** (IRAM, under `s_publish_mutex`) calls `key_event_report()` once per changed key, in order, from whichever task publishes.
- **Health (`he_health.c`, pure C)**: `he_task` checks every 2 ms (`HE_CHECK_TICKS`). A key with no valid reading for `HE_STALL_US = 5000` µs is released and ignored until `HE_CLEAR_FRAMES = 20` frames in a row carry a valid reading for it; no frames at all for that long releases every key and restarts the source with back-off from 10 ms to 1 s (`HE_RESTART_BACKOFF_MIN_US` / `_MAX_US`). The time a check comes later than its 2 ms (`HE_CHECK_US`) is taken out of every reading's age first: `he_task` did not run then, and after a flash write, which stops the whole chip for up to 65 ms, it may run before the sampler does (`he_health_check`). Every key absent for `HE_ABSENT_US = 100 ms` means the module was removed. These values are marked provisional (OPEN G) in the source.
- **Health counters (`he_backend_get_stats`)**: frames, late frames (gap over two frame periods), `long_gaps` (gap over `HE_STALL_US`), the longest gap, CRC and SPI errors from the sampler, foreign words, railed samples, key faults, stalls, restarts, and bitmasks of the keys faulted now and of the mirrored ones. `protocol.c` sends them in `DeviceStatus.he_calibration.health` (`HeHealth` in [/protocol/opad.proto](https://github.com/OPad-dev/OPad/blob/main/protocol/opad.proto)); `opadctl status` prints them as "HE Readings" and the app's Troubleshooting page shows a card. A flash write stops the sampler for its length, so `long_gaps` with no `stalls` is the healthy answer to one; [/scripts/he_stall_test.py](https://github.com/OPad-dev/OPad/blob/main/scripts/he_stall_test.py) forces writes and checks exactly that.
- **Magnet polarity (`he_params.h`)**: a key whose magnet faces the other way reads lower as it is pressed. Its calibration is stored as read (`full < rest`, `he_cal_falls()`); `build_params()` builds thresholds from the mirrored record (`he_cal_rising()`) and sets `s_mirror[k]`, and `process_frame()` mirrors that key's readings (`HE_RAW_MAX - raw`) before the engine, the debug log and the health checks. Calibration capture is fed the readings as the ADC gave them. A key whose direction changes with a new calibration is released first (`he_backend_reload_params`). The host always gets rising values (`DeviceStatus` reports `he_cal_rising()`).
- **Rapid Trigger engine (`he_rt.c`, pure C, host-tested)**: states `HE_RT_ARMED`, `HE_RT_PRESSED`, `HE_RT_RT_RELEASED`. Plain mode presses at `actuation` and releases at `release`; Rapid Trigger releases after `rt_release` counts up from the peak and re-presses after `rt_press` down from the trough while deeper than `release` (or `top_reset` in continuous mode). `need_release` makes a key held at boot, after a parameter change or after a fault (`he_rt_fault`) come up before it can press ([/firmware/main/input/he_rt.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_rt.h)).
- **Thresholds (`he_params.c`)**: settings are 0.1 % steps of the calibrated span (`HE_PCT_FULL = 1000`), turned into raw counts off the key path and floored at noise limits (`HE_NOISE_LIMITS` in `he_backend.c`: 12 counts of movement, 52 above rest; from every reading of one pad replayed through `he_rt.c` with [/scripts/he_trace.py](https://github.com/OPad-dev/OPad/blob/main/scripts/he_trace.py), where an untouched key's readings never reversed by more than 8 counts). A hard press moves the other keys' readings by more than the movement floor; that is reported (`HE_NEIGHBOUR_SHAKE`, 48 counts) for the app to warn about, not floored.

### Calibration and the lock (decision D7)

An uncalibrated HE pad is locked: `he_backend_reload_params()` gives every key `HE_PARAMS_NEVER` (thresholds that never press) while `he_cal_is_locked_decision()` ([/firmware/main/input/he_cal_policy.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_cal_policy.h), with the lock screen and start policy) is true or calibration runs, the screen shows the lock overlay ([UI](ui.md#hall-effect-calibration-overlay-he_cal_uic)), and touch only drives that screen's button ([touch](touch.md#calibration-gating)). No key is sent while locked.

| File | Role |
|---|---|
| [/firmware/main/input/he_cal.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_cal.c), [he_cal_record.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_cal_record.c) | A/B calibration records in NVS ([config and NVS](config-and-nvs.md#hall-effect-calibration-records)) |
| [/firmware/main/input/he_cal_runner.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_cal_runner.c) | Stages `REST`, `KEY1`, `KEY2`, `KEY3`, `SUCCESS` / `FAILED`; 5 full presses per key |
| [/firmware/main/input/he_cal_capture.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_cal_capture.c) | Rest window (spread ≤ 36, mean 1500..2500), the stroke's direction from the first excursion of `press_arm_span = 120` either way, median of 5 peaks, `rest_pressed_margin = 72`, `press_arm_samples = 8`, `max_missed_strokes = 10` |
| [/firmware/main/input/he_cal_button.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_cal_button.c) | On-screen button hit test: down and up inside, excursion < `GESTURE_SWIPE_PX` |
| [/firmware/main/input/he_cal_barrier.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_cal_barrier.h), [/firmware/main/usb/usb_report_barrier.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/usb/usb_report_barrier.c) | `he_backend_start_calibration()` suppresses the keys, waits (≤ 100 ms each) for the reporter to publish the releases and for TinyUSB callbacks to drain, and only then starts capture; a failure restores the old thresholds |
| [/firmware/main/input/he_cal_touch_guard.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_cal_touch_guard.h) | Refuses a start while a touch is still in flight ("Release the touchscreen first") |

Calibration samples arrive at 4 kHz: one frame in `HE_CAL_EVERY = 5` is passed on.

## Unified Key Events (`key_event.c`)

Every source converges on [/firmware/main/input/key_event.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/key_event.c):

- **`key_event_press_accepted()` (`IRAM_ATTR`)**: stores `s_last_press_us[k]` for every key (the counters' flash write waits for 30 s without a press on any of them, or 5 minutes at the most: `counters_checkpoint_due`, `runtime.c`). Only for a game key (`s_game_keys` mask, `game_keys_counted()` in [/firmware/main/input/game_keys.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/game_keys.h)) it then makes lock-free 32-bit atomic increments of `s_lifetime_presses[k]` (a 64-bit `count64_t`: readers fold the 32-bit count into the 64-bit total under `s_counts_lock`, which the ISR never takes) and `s_map_presses[k]` (32-bit, zeroed by the host per attempt) and pushes the timestamp to the press log. `s_last_press_us[k]` is a 64-bit `stamp64_t` seqlock: one writer, readers retry a torn read ([/firmware/main/input/key_counts.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/key_counts.h), host-tested by `test_key_counts`; a 64-bit atomic would take ESP-IDF's global atomic spinlock in the ISR). A key that is not a game key types its key and is not counted.
- **`key_event_report()` (`IRAM_ATTR`)**: calls `usb_hid_handle_key_event()` **first** ([USB](usb.md#split-endpoint-hid-submission-usb_hidc)); then `latency_stats_record()` on success or `latency_stats_record_deferred()` when the endpoint was busy (nothing when the host is absent), toggles the bench debug GPIO if enabled, and on a press calls `ui_notify_activity()` (one atomic store).
- **Press log ([/firmware/main/input/press_log.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/press_log.c))**: lock-free single-producer ring of `PRESS_LOG_CAPACITY = 128` key-downs with pad timestamps, drained by the protocol task for the host's tap rate; a full log drops the newest press and counts it.
- **Latency stats ([/firmware/main/input/latency_stats.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/latency_stats.c))**: lock-free edge-to-submit histogram (p50/p99/p99.9/max, deferred count), what `opadctl latency` shows.

## Module Monitor (`module_monitor.c`, `module_watch.c`)

A module swapped while powered must not let analog outputs type. On pads that are not MX, `module_mon` (core 1, `tskIDLE_PRIORITY + 1`) checks the ID line every 5 ms (`board_module_present_fast`) and turns the keys off after `MODULE_WATCH_FAST_READS = 3` disagreeing reads in a row; they come back only after `MODULE_WATCH_RESTORE_READS = 3` full readings of the boot module. A different module needs a restart. With HE input running, ADC1 belongs to the backend, so the ID is read only by pausing it (`he_backend_probe_module`) while both keys are absent ([/firmware/main/input/module_monitor.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/module_monitor.c), [/firmware/main/input/module_watch.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/module_watch.h)).

## Debug Firmware Hooks

`CONFIG_OPAD_HE_DEBUG` builds log every HE press with the readings before it (`he_debug.c`) or, on MX, every tap and every pin change the pad did not send (`mx_debug.c`). Each minute both write a header a reader without the pad needs: `he.hdr` (firmware version, module, reset reason, uptime), then per HE key `he.cal` (rest, full press, span, direction, calibrated or factory) and `he.cfg` (thresholds against rest), or on MX the key pins and debounce (`HE_DEBUG_HEADER_S`, `he_debug_header()`). Outside that build every hook is a no-op ([/firmware/main/input/he_debug.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_debug.h), [/firmware/main/input/mx_debug.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/mx_debug.h)).
