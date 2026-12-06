---
title: Hall Effect and Rapid Trigger
description: How OPad reads Hall Effect switches through the ADC on its module, how the three-state Rapid Trigger engine decides presses, why settings are in percent of a calibrated span with noise floors, and how a fault can never hold a key down.
sidebar:
  order: 7
---

A Hall Effect (HE) switch has no contacts. A magnet in the stem moves over a linear Hall sensor, so the firmware reads *how far* the key is down, continuously, instead of *whether* a contact closed. That makes two things possible: an actuation point the user chooses, and **Rapid Trigger**, which releases a key as soon as it starts moving up and presses it again as soon as it moves down, wherever in the travel that happens.

It also moves the hard problems into firmware: reading an analog signal fast enough, telling movement from noise, and making sure a bad reading can never hold a key down.

## Reading the sensors

The Hall Effect module carries three sensors and its own ADC, and [he_backend.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_backend.c) reads it like this:

| | Hall Effect module (3 keys) |
|---|---|
| Source | TI ADS7028 12-bit ADC on the module, over SPI3 ([he_spi_source.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_spi_source.c)) |
| Channels | Key 1 `AIN5`, Key 2 `AIN4`, Key 3 `AIN3`, auto-sequenced |
| Rate | A `gptimer` alarm every `HE_SPI_FRAME_US = 50` µs: **20 kHz** |
| Per frame | 4 reads at 40 MHz (one stale from the last frame, then one per key), each with its CRC; a word with a bad CRC is dropped, and that key simply has no reading in that frame |
| Who decides | The Core 0 `he_spi` task decodes the frame, runs the engine and reports a change itself (`publish()`), without a hand-off to `he_task` |
| Calibration sees | One frame in five (`HE_CAL_EVERY = 5`): 4 kHz |
| Calibration store | NVS namespace `opad_cal3`: `cal_a` / `cal_b` for keys 1–2, `cal3_a` / `cal3_b` for key 3 |

The module converts next to the sensors and sends only digital SPI, with a CRC on every word. Two earlier prototype modules sent analog voltages through the module cable to the ESP32's own ADC, which picked up noise on the way ([hardware/pcb/V2/README.md at `aaabc1a`](https://github.com/OPad-dev/OPad/blob/aaabc1a/hardware/pcb/V2/README.md) records the noise that drove the change); the firmware no longer reads them.

Two details keep the path fast enough for 20 kHz. `he_spi_source.c` sets SPI3 up once through the ESP-IDF driver and then starts each transfer directly on the `GPSPI3` registers (`ads7028_read16_again`), saving the driver's ~10 µs per word; the measurements are in [the ADS7028 notes](../hardware/components/ads7028.md). And a module cable plugged in upside down is detected at boot (`board_boot_cable_reversed()`), and `ads7028_carrier_pins()` swaps the SPI pins to match.

The sampler is a task, so it stops for as long as the pad writes its flash (a few hundred microseconds for most writes, tens of milliseconds when a page is erased). That is why the pad writes nothing during a map (only in `IDLE`), and why the counters also wait for 30 s without a press on any key, or 5 minutes at the most ([runtime.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/runtime/runtime.c)).

### Magnets either way round

A sensor reads higher or lower as its key goes down depending on which pole of the magnet faces it. Calibration takes the direction from the first stroke and stores the key as it was read: a key with a reversed magnet has `full` below `rest` (`he_cal_falls()` in [he_params.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_params.h)). `he_backend.c` then mirrors that key's readings (`HE_RAW_MAX - raw`) before anything else sees them, so the engine below, the thresholds and the host all work with a reading that grows as the key goes down.

## The Rapid Trigger engine

Each key is a small state machine in [he_rt.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_rt.c) (`he_rt_step`), fed one reading per frame. `raw` grows as the key goes down. `extreme` is the deepest point reached while pressed, or the shallowest point reached while rapid-trigger-released.

```mermaid
stateDiagram-v2
    [*] --> ARMED
    ARMED --> PRESSED: raw >= actuation (DOWN)
    PRESSED --> ARMED: raw <= region_exit (UP)
    PRESSED --> RT_RELEASED: RT on and raw <= extreme - rt_release (UP)
    RT_RELEASED --> PRESSED: raw >= extreme + rt_press (DOWN)
    RT_RELEASED --> ARMED: raw <= region_exit (no event, already up)
```

- **`HE_RT_ARMED`**: released, waiting for a first press at the actuation point. After boot, a settings change or a fault (`need_release`), the key must first be seen back above the release threshold before it may press at all.
- **`HE_RT_PRESSED`**: held. Without Rapid Trigger it is released at the fixed release threshold, below actuation, which gives hysteresis. With Rapid Trigger, `extreme` follows the key down and the key is released as soon as it rises `rt_release` above that point.
- **`HE_RT_RT_RELEASED`**: released mid-stroke. `extreme` now follows the key *up*, and as soon as it goes down `rt_press` again, it is pressed, without returning to the actuation point.

`region_exit()` is where Rapid Trigger's region ends. In **Normal** mode it is the release threshold: come up past it and the next press needs a full crossing of actuation again. In **Continuous** mode it is `top_reset`, near the top of travel, so Rapid Trigger stays active almost all the way to rest.

`extreme` is capped at `peak_cap` (`cap_peak()`), the optional **bottom dead zone**: pressing harder into the switch's bottom damper does not move the point the key has to come back up from.

New thresholds never change a key mid-press. `he_rt_set_params()` keeps them pending until the key is up.

## Percent of a calibrated span, with noise floors

Magnet strength and sensor response vary from switch to switch and are not linear in travel, so a setting in millimetres would mean something different on every key. Settings are instead stored in 0.1 % of each key's calibrated magnetic span, `full - rest` (`HE_PCT_FULL = 1000` in [he_params.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_params.h)); [v2-hall-effect-decisions.md](../specs/v2-hall-effect-decisions.md) D3 records the decision.

A percentage can ask for less movement than the sensor's noise. `he_params_build()` therefore raises movement thresholds (`rt_press`, `rt_release`, the release hysteresis) and the top-reset clearance to noise floors, and **says so**: each raised value sets a `HE_PARAMS_*_RAISED` flag the app shows, never a silent change. The actuation point is the one setting kept as set: it only moves when it sits inside the noise (both floors above rest). A release hysteresis that does not fit between it and the rest floor is shortened (`HE_PARAMS_RELEASE_SHORTENED`), and so is continuous Rapid Trigger's top reset (`HE_PARAMS_TOP_RESET_LOWERED`); the app turns the slider yellow and says where the key really releases. **Allow below the noise floor** (`no_floor`) lowers the floors to 1 count for users who want to accept the risk of phantom presses. The floors are the same for every key (`HE_NOISE_LIMITS` in [he_backend.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_backend.c)): 12 counts for movement, about 1.7 % of a key's span, and 52 counts above rest for the release, so the lowest press point is 64 counts above rest. They come from every reading of one pad replayed through the engine ([v2-hall-effect-decisions.md](../specs/v2-hall-effect-decisions.md), "What the readings said"): an untouched key's readings never reversed by more than 8 counts, and a key nobody presses reads up to 19 counts above its calibrated rest, plus up to 32 for a few milliseconds when the key beside it is pressed hard.

The movement floor is the sensor's noise and nothing else. A hard press moves the whole pad, which is more than that, and two things follow at low Rapid Trigger sensitivities. The press shakes the other keys' readings by up to 39 counts: the pad reports 48 (`neighbour_shake`), and the app turns a sensitivity below it yellow and says that a hard press on the key beside it can press or release the key. And the pressed key bounces where it lands, by up to a tenth of its span, which Rapid Trigger takes for the key coming up and going down again; the bottom dead zone is what absorbs it, once it reaches down to where the key lands. Neither is floored: the settings are used as set.

## Calibration

The guided calibration ([he_cal_capture.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_cal_capture.h), [he_cal_runner.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_cal_runner.c)) measures the two ends of the span:

- **Rest**: after 64 frames to settle, the average of 64 frames (16 ms at 4 kHz), checked for spread and absolute bounds.
- **Full press**: five full strokes per key, in whichever direction the reading moves; the **median** peak is used, so one unusually hard bottom-out does not stretch the span. A key that released past its measured rest on the other side fails (`HE_CAL_ERR_REST_PRESSED`): it was held down while rest was measured.

[he_cal.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_cal.c) keeps two copies (A/B) with sequence numbers and a CRC-32, writing the older one, so a write cut short by unplugging leaves the other intact. Like every NVS write, saving waits for `IDLE`. The user procedure is [Calibrating Hall Effect](../guides/calibrate-hall-effect.md).

## A fault can never hold a key down

- **Uncalibrated lockout (D7).** Until every active key has a valid calibration (`he_cal_is_locked_decision` in `he_cal_policy.h`), `he_backend_input_suppressed` suppresses all key output, the screen is locked to the calibration screen, touch only operates its button and swipes are off ([he_cal_ui.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/ui/he_cal_ui.c)).
- **Stalls.** `he_task` checks health regularly ([he_health.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_health.c)): a key with no valid reading for `HE_STALL_US` (5 ms) is released and ignored until readings return, which takes `HE_CLEAR_FRAMES` (20) frames in a row that each carry a valid reading, so a stray word that passes the CRC on a loose cable cannot bring it back; no frames at all for that long releases every key and restarts the source, with a growing back-off. Only silence `he_task` was awake for counts: a flash write stops `he_task` and the sampler together, and when `he_task` was the first to run again it used to take its own absence for a dead ADC and let go of a held key (2 of 40 pauses on a pad). A check that comes late now counts one check period, so the pause is forgiven and a dead ADC is still found three checks later.
- **Recovery never presses.** A key released this way goes through `he_rt_fault()`, which sets `need_release`: when readings come back, the key must be seen up before it can press again.
- **Pausing the source.** Work that needs SPI3 or the ADC to itself goes through `he_backend_run_paused()`, which releases the keys first and resumes the stream afterwards: `he_backend_probe_module` reading the module ID once every key reads absent, and the board test's ADC checks (`he_adc_test_run`).
- **It is counted.** The pad counts late readings, pauses over the stall time, CRC and SPI errors, key faults, stalls and restarts (`he_backend_get_stats`) and reports them with its status; `opadctl status` shows them as "HE Readings" and the app in Troubleshooting.

How these pieces fit into the firmware is in [Input (firmware)](../develop/firmware/input.md).
