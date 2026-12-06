---
title: "Hall Effect Firmware: Decision Record"
description: "Normative decision record for Hall Effect rapid trigger firmware implementation and calibration."
---

**Started:** 2026-10-19. Supersedes the conflicting parts of
`docs/specs/v2-rapid-trigger.md` (written before the board existed) and the
"Decided so far" table of `docs/specs/v2-hall-effect-design.md`; see
[Superseded](#superseded) for which.

Statuses: **Confirmed** (owner decision, change only on new evidence),
**Provisional** (in use for testing, not a product default), **Open** (needs
measurement or an owner decision).

Bench numbers below are from `docs/specs/v2-hall-effect-design.md` §10b
(V1.1 board, Gateron Jade Silent, in the case): rest 2084 / 2088 counts,
normal full press +447 / +508 counts, 1 ms-average rest sd 2.8 / 2.6,
single-conversion rest sd 5.9 / 5.3, about 0.875 mV per count at 12 dB.

**2026-11-30:** this record was started for the first Hall Effect module
(V1.1: two sensors read by the ESP32's own ADC). That module and its
successor never left the prototype stage and their firmware path has been
removed. The Hall Effect module is the third design: three sensors and a TI
ADS7028 ADC on the module, read over SPI. D2, D3, D4, D6 and D7 apply to it
as written; D1 and D5 are replaced below. The bench numbers are the
prototype's and stay for the record.

## Implementation status

The last two columns were filled in for the prototype module. What has been
run on a pad with the current module is in
`docs/history/2026-11-20-v3-modules-handoff.md` and `docs/testing-checklist.md` §15.

| Part | Implemented | Host-tested | Hardware-tested | Performance-validated |
|---|---|---|---|---|
| Decision engine (`firmware/main/input/he_rt.c`) | yes | yes (`firmware/test/host/test_he_rt.c`) | no | no |
| Settings → thresholds (`firmware/main/input/he_params.c`) | yes | yes (`firmware/test/host/test_he_rt.c`) | no | no |
| Shared key-event path (`firmware/main/input/key_event.c`): counters, press log, HID report, latency stats for both backends | yes, MX moved onto it | no (needs ESP-IDF) | no: MX needs a recheck on the pad | no: MX latency to remeasure |
| ADS7028 driver and frame decode (`firmware/main/input/ads7028.c`, `he_spi_frame.c`) | yes | yes (`firmware/test/host/test_ads7028.c`, `test_he_spi_frame.c`) | see below | see below |
| Frame source, backend and HID integration (`firmware/main/input/he_spi_source.c`, `he_backend.c`; always built) | yes, loads calibration from NVS | no (needs ESP-IDF) | see below | see below |
| Magnet polarity (`he_params.h`, `he_cal_capture.c`, `he_backend.c`) | yes | yes (`test_he_cal_capture.c`, `test_he_cal.c`, `test_he_rt.c`) | no | no |
| Health counters to the host (`he_backend_get_stats`, `HeHealth` in `protocol/opad.proto`, `opadctl status`) | yes | desktop model test only | no | no |
| Health and back-off state machine (`firmware/main/input/he_health.c`) | yes | yes (`firmware/test/host/test_he_health.c`) | no | no |
| Calibration record & A/B NVS storage (`firmware/main/input/he_cal_record.c`, `firmware/main/input/he_cal.c`) | yes | yes (`firmware/test/host/test_he_cal.c`) | no | no |
| Calibration capture algorithm (`firmware/main/input/he_cal_capture.c`) | yes | yes (`firmware/test/host/test_he_cal_capture.c`) | no | no |
| Keypad keycode staging (`firmware/main/input/keypad.c`) | yes | yes (`firmware/test/host/test_key_engine.c`) | no | no |
| Per-key HE settings in dedicated NVS record (`firmware/main/config/he_config_record.c`, `device_config.c`) | yes, blob v7 retained + 'he_cfg' key | yes (`firmware/test/host/test_config.c`) | no | no |
| Protocol & host integration (`protocol/opad.proto`, `firmware/main/protocol/protocol.c`, `desktop/`) | yes (HelloAck capabilities, ConfigPayload HE settings, DeviceStatus calibration status) | yes (Rust workspace tests + host test_config) | no | no |
| Noise and stall measurements (`CONFIG_OPAD_HE_DEBUG`, `scripts/he_noise.py`, `scripts/he_stall_test.py`) | yes | noise script checked on a synthetic log only | no | no |
| Every reading for replay (`CONFIG_OPAD_HE_TRACE`, `firmware/main/input/he_trace.c`, `scripts/he_trace.py`, `firmware/test/host/he_replay.c`) | yes | packing and counters (`firmware/test/host/test_he_trace.c`); the replay tool on a made-up capture and on a pad's recorded hard press (`firmware/test/host/fixtures/he_v3_hard_press.hetrace`, `run_tests.sh`) | captures taken and checked against the pad's CRC, 2026-12-06 | not a product build |
| Calibration wizard UI on pad / app (`firmware/main/ui/he_cal_ui.c`, `desktop/gui/src/pages.rs`) | implemented; review limitations in `docs/history/2026-10-21-he-calibration-report.md` | runner/button/sampling/storage and desktop state tests; not the physical screen/touch flow | no | no |

The sampler task calls the engine (`on_spi_frame`) and the backend builds thresholds at start
and reload (`firmware/main/input/he_backend.c`). The key-event move keeps every MX key-path function in IRAM
(`gpio_isr_handler`, `keypad_task`, `key_event_press_accepted`,
`key_event_report`, `usb_hid_handle_key_event`, checked with `nm` on
`build/opad-firmware.elf`); static DIRAM use is 90.4 % (32 KB left, `idf.py size`, 2026-10-21), which
limits what the HE backend can add to internal RAM.

## Decisions

### D1 — ADC sampling — Replaced by the module's ADC (2026-11)

- **Decision:** the ADS7028 on the module converts keys 1, 2 and 3 (AIN5,
  AIN4, AIN3, auto-sequence), read over SPI3 at 40 MHz with a CRC on every
  word. One frame every 50 µs (20 kHz, `HE_SPI_FRAME_US`): four reads, the
  first stale, then one per key, each matched to its key by the channel ID
  in the word (`firmware/main/input/he_spi_source.c`, `he_spi_frame.c`).
  The decision uses that one reading per key. The ID line is not sampled
  during play.
- **Rationale:** converting next to the sensors keeps the analog signal off
  the module cable; 50 µs frames keep the wait for a sample far under the
  1 ms USB poll. Measurements: `docs/hardware/components/ads7028.md`.
- **Earlier decision:** ADC1 continuous (DMA) on the ESP32, two keys, 64 000
  conversions/s in 250 µs frames. Its firmware path was removed with the
  prototype modules; commit `aaabc1a` has it
  (`docs/history/2026-11-30-prototype-hardware-removed.md`).
- **Backend as built (`he_backend.c`):** a GPTimer wakes the sampler task
  (`he_spi`, core 0, `configMAX_PRIORITIES - 1`, IRAM) every frame; it steps
  the engine and reports a key change itself (`on_spi_frame`, `publish`).
  `he_task` (same core and priority) only watches health and makes the
  releases that faults, pauses and calibration need. The sampler is a task,
  not an interrupt: a flash write stops it for the length of the write
  (OPEN G).
- **Health (OPEN G has what was checked):** checked every 2 ms by `he_task`. A key
  with no valid reading for 5 ms is released and ignored until readings
  return; no frames for 5 ms releases every key and restarts the ADC with a
  10 ms → 1 s back-off (`firmware/main/input/he_health.c`). The pad counts
  all of it (late frames, pauses over 5 ms, CRC and SPI errors, key faults,
  stalls, restarts) and reports it in `DeviceStatus.he_calibration.health`
  (`he_backend_get_stats`, `protocol/opad.proto`).
- **Module swaps while powered:** with the module unplugged every key loses
  its readings and faults. After 100 ms of that, the module monitor asks
  `he_task` to pause the source for one module-ID reading
  (`he_backend_probe_module`): nothing → the LCD says so; MX → a red notice
  asks for a restart (the app's Restart, or a replug), since the key input
  is only chosen at boot (`firmware/main/input/module_monitor.c`). Only
  `he_task` ever stops and starts the source.
- **Factory thresholds:** the settings' factory defaults (D4); floors 12
  counts of movement and 52 above rest (`HE_NOISE_LIMITS`; A under Open has
  the measurement).

### D2 — Filtering — Confirmed

- **Decision:** no moving average, no time-based debounce, no ID-line
  correction on the key path. Noise is resisted by hysteresis (plain mode) and
  rapid-trigger sensitivity, each held above a raw-count noise floor (OPEN A).
  The floor is the sensor's noise only. A hard press shakes the pad by more
  than that, and no floor is set against it: the app warns, and the bottom
  dead zone takes the pressed key's own bounce (D4, "Two floors").
- **Evidence:** the ID-line ratio made noise worse, subtraction helped only a
  little (owner bench, 2026-10-19).

### D3 — Travel representation — Confirmed

- **Decision:** settings are in 0.1 % steps of the per-key calibrated span
  (`HE_PCT_FULL` = 1000 in `he_params.h`), a share of the magnetic signal, never
  shown as millimetres. Thresholds are converted to raw counts off the key
  path; the key path is integer compare and subtract only (`he_rt_step`).
- **The reading is never clamped** to the calibrated full press. A bottom dead
  zone, when set, only stops the *peak* from following (`peak_cap`); with the
  default of 0 nothing is capped.

### D4 — Rapid trigger state machine — Confirmed semantics, thresholds Open

Implemented in `he_rt.c`, per key:

| State | Logically | Leaves on |
|---|---|---|
| ARMED | up | reading ≥ `actuation` → DOWN (only after the key has read ≤ `release` once since boot, a fault or a threshold change) |
| PRESSED | down | reading ≤ region exit → UP, ARMED; rapid trigger: reading ≤ peak − `rt_release` → UP, RT_RELEASED |
| RT_RELEASED | up | reading ≤ region exit → ARMED (no event); reading ≥ trough + `rt_press` → DOWN |

- Region exit is `release` (actuation minus hysteresis) for plain mode and
  normal rapid trigger, `top_reset` for continuous rapid trigger.
- Defaults (owner, 2026-11-30): rapid trigger **off**, continuous **off** even
  with rapid trigger on, and every distance at the middle of its slider in
  the app, for the user to move: actuation 50 %, release hysteresis, top
  reset and both sensitivities 25 %, bottom dead zone 15 %
  (`firmware/main/config/he_config_record.h`).
- **The actuation point wins** (owner, 2026-12-02): it is used as set down
  to the noise (rest floor + movement floor above rest). A hysteresis that
  does not fit between it and the rest floor is shortened, and in continuous
  rapid trigger the top reset is lowered to a movement floor under it
  (`he_params_build`); the app's slider goes down to that point, turns
  yellow below where the distance fits and says where the key releases.
  Before, the press point was moved deeper to fit them, so with the 25 %
  defaults the slider stopped at 25 % plus the noise floor. The pad says it
  keeps the press point in `HeCalibrationStatus.actuation_kept`; the app
  shows older firmware its old rule (`HeRules` in `opad-model`).
- Threshold changes never press a key: they apply while the key is up, or at
  its next release if held, and then the key must read ≤ `release` before it
  can press (`he_rt_set_params`).
- An ADC fault releases a held key and the key must read ≤ `release` before it
  can press again (`he_rt_fault`).
- **Confirmed (owner, 2026-10-20):** a key held while the pad boots is not
  reported until it has been released once, calibrated or not. At boot a held
  key and a stale calibration (switch swapped, reading drifted) give the same
  reading; reporting it would let a stale calibration bring a key up stuck
  down with nobody pressing it. MX does report a held key at boot
  (`restart_debounce_from_pins` in `keypad.c`): a contact has no stored
  reading to go stale.
- Rapid trigger is refused without a valid calibration
  (`HE_PARAMS_RT_NEEDS_CALIBRATION`); a setting that maps below the noise
  floor is raised to it and reported, never applied silently.
- **Release floor (owner, 2026-10-21):** in plain mode and normal rapid
  trigger the release point (actuation minus hysteresis) only has to clear
  the noise floor above rest (`min_top_reset`); the top reset setting
  bounds it only in continuous rapid trigger, where it is the exit. Before,
  top reset floored it in every mode, so a 1 % actuation silently pressed
  at ~20 % (`firmware/main/input/he_params.c`). The app shows the real press
  point (`he_effective` in `desktop/crates/opad-model`), from the floors the
  pad reports in `HeCalibrationStatus`.
- **Allow below the noise floor (owner, 2026-10-21):** per key, off by
  default, in the app's Advanced settings. It drops both floors to 1 count so
  every setting is used as is, down to a true 1 %; the sensor's noise can then
  press the key by itself. Stored in the `he_cfg` record's flags.
- **Two floors, and a warning instead of a third (2026-12-06; the owner
  asked for the lowest sensitivity the measurements allow and left the
  choice open):** the movement floor is the sensor's own noise, 12 counts
  (about 1.7 % of a key's span), and the rest floor is how far above its
  calibrated rest an unpressed key reads, 52 counts. Their sum, the lowest
  press point, is the 64 counts it was with 32 and 32, so an app that only
  knows the two floors still shows what the pad does. What a hard press does
  to the pad is larger than the sensor's noise, and is not floored:
  - it moves the other keys' readings by up to 39 counts for about 4 ms. The
    pad reports 48 (`HeCalibrationStatus.neighbour_shake`,
    `HE_NEIGHBOUR_SHAKE`), and the app turns a rapid trigger sensitivity
    below it yellow and says that a hard press on the key beside it can
    press or release the key (`sensitivity_alert` in
    `desktop/gui/src/keys.rs`). The setting is used as set;
  - the pressed key itself bounces where it lands, by up to a tenth of its
    span, and rapid trigger at a low sensitivity takes that for the key
    coming up and going down again: two or three presses for one. The bottom
    dead zone is the setting for it, and it has to reach down to where the
    key lands, which is short of the calibrated full on a fast press (A
    under Open). The app says so on that slider and in the same warning.

  A floor at 48 or higher would have hidden the first and not the second,
  and taken away the settings between 1.7 % and 7 % from the players who
  want them.

### D5 — Hardware — Replaced (2026-11)

Three DRV5055A3 sensors and a TI ADS7028 ADC on the module, read over SPI3
(`firmware/main/input/ads7028.c`, `docs/hardware/components/ads7028.md`).
The earlier text, "DRV5055A3, ADC1, V1.1 HE board, no external ADC unless a
measured limit requires it", met that limit: the analog lines picked up
noise on the module cable (`hardware/pcb/V2/README.md` at commit `aaabc1a`). A sensor's magnet
may face either way (D7).

### D6 — USB delivery — Confirmed

Latest state only, no transition FIFO, no minimum press length. The existing
HID layer already works this way (`firmware/main/usb/usb_hid.c`): per-report
`change_seq`/`sent_seq`, a submit carries the current key state, and a change
that finds the endpoint busy is resent by `tud_hid_report_complete_cb` with
whatever the state is then. Key 1 + touch and key 2 are on separate endpoints,
so neither waits on the other. The HE backend calls the same
`usb_hid_handle_key_event`.

### D7 — Calibration — Confirmed policy; flow implemented, hardware verification pending

Explicit, per key, rest then 5 normal presses (median peak), reachable from
the pad itself. Required before rapid trigger. Never invalidated automatically
by unusual readings; sensor health is separate and never erases calibration.
No blind rest capture at boot.

**First use and entry point (owner, 2026-10-20):** HE pads ship uncalibrated
and every pad calibrates on first use. Calibration belongs in the app; the pad
does it itself only when no app is there.

- **Locked until calibrated.** An HE pad without a valid calibration sends no
  key at all (Z/X off, touch is never Quick Retry), swipes are off, and it
  never switches to the playing screen. MX pads are unaffected. Basic typing
  still needs no software (AGENTS.md §1.2): the pad calibrates itself.
- **App connected:** the pad shows "Calibrate in the OPad app" with no
  Calibrate button, and the daemon opens the GUI's calibration page directly.
  Calibration then happens only in the app. An app too old to calibrate
  counts as no app.
- **No daemon ~5 s after boot:** a red screen recommends installing the app
  first and shows the download URL as text (`https://opad.dev/download`; the
  path is not final, so keep it in one place). A Calibrate button starts the on-pad flow. There is no "Later": the
  screen stays until calibration succeeds. No QR code (the PC can't scan it),
  and the pad never opens a browser: typing the URL would be scripted input
  (§1.6), and WebUSB landing pages or a USB drive would add USB interfaces to
  the keyboard path for a Chrome-only or click-to-open result.
- **The button** is a rectangle on the touch coordinates: a finger that lands
  in it and lifts without moving is a press; anything that moves is ignored.
- **During calibration** nothing reaches the PC. Keys come back once it is
  saved (or after a failed attempt, which returns to the lock screen).
- **Recalibration, rapid trigger and every HE setting are app only.** The pad
  has no HE settings of its own.
- **No cancel on the pad and no timeout (owner, 2026-10-21).** A step waits
  for its presses however long it takes; only the app can cancel a run it
  started.
- **A key held during rest is caught (owner, 2026-10-21).** If a key comes
  back up more than `rest_pressed_margin` (72 counts, provisional) past the
  measured rest, on the side away from its presses, rest was taken with it
  held and the attempt
  fails at that reading (`HE_CAL_ERR_REST_PRESSED`,
  `firmware/main/input/he_cal_capture.c`).
- **A magnet may face either way (owner, 2026-11-30).** A reversed magnet
  makes the reading fall as the key goes down. Capture takes the direction
  from the first excursion of `press_arm_span` (120 counts) either side of
  rest, and the record stores the key as read: `full` below `rest` for a
  reversed magnet. The backend mirrors that key's readings (`HE_RAW_MAX -
  raw`, `he_params.h`) before the engine, so D3 and D4 are unchanged and the
  host always gets a rising key. Firmware older than this rejects such a
  record and asks for a calibration, which it then cannot finish for that
  key, as before.
- **A step that cannot finish fails instead of waiting (review F3-03).** It
  counts movement, not time, so the no-timeout rule above still holds: 10
  movements that never reach the press point fail with
  `HE_CAL_ERR_SPAN_TOO_SMALL`, and 10 re-presses without the key coming back
  up fail with `HE_CAL_ERR_TOO_FEW_PEAKS`. A press counts only after 8
  samples (2 ms) past the press point, so a blip of a frame is not a press
  (`firmware/main/input/he_cal_capture.c`).

- **Record & NVS storage (`firmware/main/input/he_cal_record.c`, `firmware/main/input/he_cal.c`):**
  Pure-C record `he_cal_record_t` with schema versioning (`HE_CAL_VERSION = 1`),
  per-key `rest`, `full`, `valid` flags, and a 32-bit CRC (`he_config_crc32`, shared with the HE settings records).
  Stored in NVS namespace `"opad_cal3"` (`osupad_cal3` on firmware up to 1.0.0-rc, copied over at boot by `config/nvs_ns.c`; `cal_a` / `cal_b` hold keys 1–2, `cal3_a` / `cal3_b` key 3) using an A/B slot ping-pong scheme with
  32-bit monotonic sequence numbers. An interrupted write leaves the other slot intact.
  Corrupt or missing records fall back to uncalibrated factory defaults (`valid = false`)
  without erasing NVS. On V3, key 3 has its own A/B pair (`cal3_a`/`cal3_b`) written
  after keys 1–2; both records of one save carry the same non-zero pairing number in
  `reserved`, and key 3 loads only when it matches (0 in both, from older firmware,
  also matches), so a cut between the two writes leaves key 3 uncalibrated instead of
  mixing two calibrations (review F3-04). A finished run is saved whatever the runtime
  state, since its keys stay suppressed until the save returns (review F3-05).
  Tested in `firmware/test/host/test_he_cal.c` and `test_he_cal_storage.c`.
- **Capture algorithm (`firmware/main/input/he_cal_capture.c`):**
  Pure C state machine (`he_cal_capture_t`). Captures rest over a still window
  (default 64 frame samples / 16 ms at 4 kHz in the UI flow, noise spread ≤ 36 counts, rejected if reading is out
  of physical rest bounds 1500..2500 or moving). Detects 5 stroke peaks on the sample stream; selects
  the **median** peak (ignoring extreme bottom-out / overtravel presses). Validates that
  the travel span, in whichever direction the key moved, exceeds `min_span` (≥ 250 counts),
  and every peak's absolute deviation from the median is within `max_peak_diff`
  (≤ 120 counts). Tested in
  `firmware/test/host/test_he_cal_capture.c` with synthetic bench noise.
- **Boot and runtime integration:**
  Loaded at boot in `he_backend_start()` and fed into `he_params_build()`, replacing
  provisional factory thresholds when valid. Rapid trigger remains disabled
  (`HE_PARAMS_RT_NEEDS_CALIBRATION`) until valid calibration is saved.
- **Wizard UI & Entry Point:**
  Implemented in `firmware/main/ui/he_cal_engine.c` (the flow, a core-1 task that runs with or without a screen), `firmware/main/ui/he_cal_ui.c` (its screens) and `desktop/gui/src/pages.rs`.
  `firmware/main/protocol/protocol.c` sets `HelloAck.he_calibration` from
  `he_backend_running()` and reports calibration in `DeviceStatus` only for
  that backend. This is implemented behavior, not hardware sign-off; see
  `docs/history/2026-10-21-he-calibration-report.md` for remaining decisions
  and the manual test rows in `docs/testing-checklist.md`.

## Open

| ID | Question | Evidence so far | Needed |
|---|---|---|---|
| A | Minimum rapid-trigger movement (noise floor) | Closed for the one pad there is (2026-12-06): every reading of the three keys, 20 000 a second, in 12 captures of 100 s, replayed through `he_rt.c` on the host ("What the readings said" below). Movement floor 12 counts, rest floor 52, and 48 reported as what another key's press moves (`HE_NOISE_LIMITS`, `HE_NEIGHBOUR_SHAKE`; D4, "Two floors"). D2 needs no spike filter: the largest change between two readings of an untouched key was 6 counts, half the floor | more pads; the untouched hours of the launch checklist (the pad counts them by itself, `he.zz`); how far a rest moves over weeks |
| B | 64 vs 80 kS/s | Closed: it was about the ESP32's own ADC. The module's ADC is read at 20 kHz frames (D1) | – |
| C | Default actuation point | Closed (owner, 2026-11-30): every default sits at the middle of its slider, actuation at 50 % (D4) | – |
| D | Top reset region | Closed with A: the rest floor is 52 counts, the rest's own drift (up to 19) plus what a neighbour's hard press adds (up to 32) | as A |
| E | Host-visible latency, missed sub-poll taps | MX ~70 µs edge → submit | USB capture on the host |
| F | USB-only recovery details | A/B OTA with rollback until USB configures (`app_main.c`), 16 MB flash with ~11.9 MiB past the last partition (`partitions.csv`) | separate proposal before any partition change |
| G | ADC stall watchdog timeout | 5 ms in use (`HE_STALL_US`). A flash write stops the sampler and `he_task` for up to 65 ms. The two have the same priority on the same core, so either may run first afterwards; when `he_task` did, it declared a stall and released the keys: 0 of 40 pauses on 2026-11-30, 2 of 40 on 2026-12-02 (`scripts/he_stall_test.py`, HE-CAL-15). Since then a late check counts one check period of silence (`he_health_check`): 0 of 120. Keys are not read during the pause; writes happen only in IDLE | stress with display and USB |

| H | Where a fast press lands | The calibrated full comes from a slow, hard push. Fast hard presses do not land on it: their deepest readings were 105 %, 93 % and 89 % of the calibrated span on keys 1, 2 and 3 of one pad, and slow hard pushes reached 81–96 % (2026-12-06). The bottom dead zone is measured from the calibrated full, so its 15 % default covers key 1's landing and not key 3's: at a 2 % rapid trigger sensitivity, 495 hard taps of key 3 gave 315 presses too many with the default, 1 with 25 %, none with 30 % | a calibration step that records where taps land, or a dead zone measured from the deepest reading seen; more pads and switches first |
| I | Travel in millimetres | The owner asked for settings in millimetres on 2026-12-06 and then parked it the same day; D3 stands. It would need the reading-to-travel curve of this switch, magnet and sensor measured against a real distance, and an answer to H first: the calibrated full is not a fixed depth | a travel jig or a dial indicator; nothing until the owner asks again |

### What the readings said (A, D; one pad, 2026-12-06)

Hall Effect V3, calibrated spans 667, 723 and 706 counts. Captures with the
trace firmware (`scripts/he_trace.py`), each 100 s of every reading, replayed
through the engine. "Quiet from N" is the lowest rapid trigger sensitivity,
in counts, at which a key inside its region sent nothing for the whole
capture.

| What was done | Result |
|---|---|
| Pad untouched (2 captures) | noise 0.8 counts rms, 7–8 peak to peak, largest change between two readings 5 (6 in the minutes the debug log covers); quiet from 9 on keys 1 and 2, from 8 on key 3 |
| A map played normally, key 3 never touched (5 captures) | key 3 quiet from 18–20 |
| One key pressed hard and fast, ~500 times, the others untouched | the middle key reads up to 32 above and 8 below its rest for about 4 ms when either side key lands: quiet from 35–40. A side key when the other side key lands: up to 14 above, quiet from 16–23. The side keys when the middle key lands: 7 above |
| A key held at the bottom by a finger, nothing else pressed | readings reverse by 14–24 counts within 2 s: the finger |
| A key held deep while the other is played | lifted by 1–10 counts at a typical landing, 7–15 at one in ten, 19–30 at the hardest |
| A finger holding a key at mid travel | moves 20–50 counts within 2 s: it is not a still key, and decides no floor |
| Rest against the calibration | +3, −7 and −16 counts, moving less than 5 within the session (2026-11-30: 19 higher after a key was held at the bottom); a finger resting on a key reads up to 35 above |
| The key pressed hard, with rapid trigger | it bounces where it lands. Extra presses on ~500 hard taps of keys 1 / 2 / 3, with the bottom dead zone at its 15 % default: none / 70 / 315 at a 2 % sensitivity, none / 9 / 51 at 5 %, none / none / 1 at 10 %; none on any key at any sensitivity with a 30 % dead zone. With the floor at the 32 counts it was, and the same default: none / 18 / 69 |

So 12 counts for the movement floor is the untouched pad's 8 with half as
much again, and nothing lower was quiet on every key. A floor cannot answer
the last row or the third: both are the pad moving, and the settings for them
are the sensitivity and the bottom dead zone, which the app now names. The
static pull of a neighbour's magnet is 1.4 counts and plays no part.

On the pad itself (2026-12-07, the release build with these floors): the
three keys at 1 % of every setting with continuous rapid trigger, untouched
for 15 minutes, 18 million readings, pressed nothing
(`docs/testing-checklist.md`, HE-CAL-18).

Not measured: a second pad, other switches, temperature, hours untouched
(the two untouched captures are 100 s each, the run above 15 minutes, the
2026-11-30 run 290 s), a key held at the bottom while its neighbour is hit
hard on purpose, and the played part of HE-CAL-18.

## HE debug firmware (owner, 2026-10-22)

A permanent debug build for chasing wrong presses on HE pads, kept after
any fix (`CONFIG_OPAD_HE_DEBUG`, `firmware/main/input/he_debug.c`). It
logs every press and release the engine makes with the 12 frames (0.6 ms) of
readings before it, per-second reading ranges and largest step per key, ADC health (late
frames, longest gap, stray and railed readings, key faults, stalls,
interrupt time), the pad's state, whether a screen animation runs, and the
chip temperature. Lines are LogEvents tagged `he.*`, sent in every state, so
it works during maps with opad-daemon and tosu running; the daemon writes
them to `he-debug.log` in OPad's data folder (`desktop/daemon/src/he_debug_log.rs`,
rotated at 50 MB). It adds latency on purpose and is never a release build;
its version reports a `+hedebug` suffix.

```sh
cd firmware
idf.py -B build-hed -D SDKCONFIG=build-hed/sdkconfig \
  -D SDKCONFIG_DEFAULTS="sdkconfig.defaults;sdkconfig.hedebug" build
opadctl flash build-hed/opad-firmware.bin
tail -f ~/.local/share/opad/he-debug.log
```

Line formats, readings relative to the calibrated rest in raw counts:
`he.edge` `K2 DOWN A>P raw+154 act+104 rel+52 top+52 pk+154` (states:
A armed, P pressed, R rapid-trigger released); `he.pre` the 12 readings
before it, oldest first (`x` = no reading in that frame); `he.sec`
one line per key, `K3 min..max avg step` (step: the largest change between
two consecutive readings); `he.adc` per-second deltas; `he.cfg` thresholds
whenever they are rebuilt; `he.touch` finger down/up and the touch
controller's mode; `he.ctx` state, animation, touch time and touch-controller
reads that second, temperature, and edges/lines lost. Presses carry their own
frame time (the `[ms]` field). Analyse presses with `scripts/he_debug_log.py`
and noise with `scripts/he_noise.py`.

## Reproducing the measurements

### Noise and the rapid-trigger floor (OPEN A, D)

Flash the HE debug firmware (above), leave the pad untouched for at least
five minutes with opad-daemon running, then:

```sh
scripts/he_noise.py --last 300        # the newest boot in ~/.local/share/opad/he-debug.log
```

It reads the per-key `he.sec` lines and gives, per pad state (idle, playing),
the worst peak-to-peak reading within a second and the largest change
between two consecutive readings (50 µs apart), against the firmware's
movement floor (`--floor`, 12) and calibration's rest limits
(`he_cal_capture.c`). Rapid trigger
measures from the extreme a key reached, so the floor has to clear the whole
peak-to-peak, with a margin. A single-reading step near the floor is what a
spike filter would be for (D2 has none). Repeat with osu! playing a map on
autoplay, pad untouched: the screen and USB are busier then. The debug build
adds latency, so its latency figures do not count.

### Every reading, replayed through the engine (OPEN A, D)

The debug firmware's `he.sec` lines give a range per second. To see what the
engine would do with a setting, it needs every reading: the HE trace firmware
(`CONFIG_OPAD_HE_TRACE`, `firmware/main/input/he_trace.h`), the debug
firmware plus a capture buffer in PSRAM. It is a measurement build and is
never published.

```sh
cd firmware
idf.py -B build-trace -D SDKCONFIG=build-trace/sdkconfig \
  -D "SDKCONFIG_DEFAULTS=sdkconfig.defaults;sdkconfig.hedebug;sdkconfig.hetrace" build
opadctl flash build-trace/opad-firmware.bin
scripts/he_trace.py session --out ~/he-traces    # says what to do with the keys for each capture
scripts/he_trace.py show ~/he-traces/*.hetrace
scripts/he_trace.py reversals                    # the long untouched run, from he.zz
```

A capture is every reading of the three keys as the engine sees them, 20 000
a second, for as long as the buffer lasts (about 100 s in 6 MB; a quiet key
takes a byte a reading, `he_trace_core.h`). `opadctl latency reset` arms it,
so the protocol has no message for it; nothing is sent while it records, and
the bytes then reach the host as `he.trc`/`he.trd` LogEvents in
`he-debug.log`, checked against the pad's CRC. `show` runs the capture
through the pad's own engine on the host
(`firmware/test/host/he_replay.c`, built from `he_rt.c` and `he_params.c`):
per key, the presses and releases rapid trigger would send at a sensitivity
of 1, 2, 3... counts if the key were inside its region the whole time. On a
key nobody moved, each of those is a false one, and the lowest sensitivity
with none is what the movement floor has to clear. `replay ... engine` runs
a key with given settings and floors and lists its presses.

Between captures the pad keeps the same counts by itself for 24
sensitivities from 1 to 48 counts and logs the totals every minute
(`he.zz`): hours of an untouched pad need no buffer. Each capture adds about
17 MB to `he-debug.log`, which the daemon rotates at 50 MB keeping one older
file: copy the logs first if they matter.

### The stall watchdog under flash writes (OPEN G)

The sampler is a task: a flash write stops it for the length of the write.
With the release firmware, the pad idle and opad-daemon running:

```sh
scripts/he_stall_test.py
```

It forces settings writes and compares the pad's HE health counters before
and after. Pauses over `HE_STALL_US` with no stall, key fault or ADC restart
counted is a pass; a stall means a key held during a write would be let go.

## Superseded

| Earlier text | Now |
|---|---|
| v2-rapid-trigger §3.1: position in 0.01 mm, clamped to `[0, travel]` | D3: magnetic share, unclamped |
| v2-rapid-trigger §3.2: `continuous_rt` default on, bottom dead zone 0.20 mm | D4: off, 0 |
| v2-rapid-trigger §3.4 / §4: filtering, per-model curve, auto rest tracking | D2, D3; no automatic tracking |
| v2-hall-effect-design decision 9: adaptive ID-line correction | D1/D2: no ID line during play |
| v2-hall-effect-design "Switch swap": a different key-up reading at boot drops to defaults | D7: never invalidated automatically. A calibrated key resting more than 108 counts (3 × the capture's rest spread) from its calibrated rest at boot shows "Keys read differently: recalibrate in the OPad app" for 10 s outside maps (`he_cal_rest_drift`, `firmware/main/ui/he_cal_engine.c`; review F3-I3) |
| v2-hall-effect-design §4: rest averaged at every boot | D7: no blind rest capture at boot |
| v2-hall-effect-design decision 8: module checked while idle | boot only, as today (`board_detect_module` in `app_main.c`) |
