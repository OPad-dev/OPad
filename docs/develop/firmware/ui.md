---
title: Firmware UI Subsystem
description: Implementation reference for the ST7789 SPI2 display driver, LVGL 9.5 integration on core 1, memory placement, the 20 ms pad timer, the portable ui/core layout engine, deferred layout storage, and the Hall Effect calibration overlay.
sidebar:
  order: 5
---

The UI draws the customizable 320×240 Idle and Playing layouts, result animations, swipe feedback and the Hall Effect calibration overlay on the Waveshare 2.0" ST7789 IPS LCD. It runs entirely on **core 1** under LVGL **9.5.0** with `esp_lvgl_port` **2.9.0** ([/firmware/dependencies.lock](https://github.com/OPad-dev/OPad/blob/main/firmware/dependencies.lock)). The keypad path only ever touches it through `ui_notify_activity()`, one atomic timestamp store ([/firmware/main/ui/ui.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/ui/ui.h)).

The screen is optional: if `ui_init()` fails the pad logs `DIAG_EVENT_LCD_INIT_FAILED` and keeps working as a headless keyboard (`CONFIG_OPAD_TEST_FAIL_LCD` proves it).

## Files

| File | Role |
|---|---|
| [/firmware/main/ui/ui_port.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/ui/ui_port.c) | `ui_init()`, LVGL port setup, screen switching, `pad_timer_cb`, display sleep, the public `ui_*` API used by the protocol task |
| [/firmware/main/ui/ui_store.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/ui/ui_store.c) | Layout persistence in NVS, deferred outside `IDLE` |
| [/firmware/main/ui/he_cal_ui.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/ui/he_cal_ui.c) | HE lock screen and calibration flow overlay |
| [/firmware/main/ui/easter_egg.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/ui/easter_egg.c) | The "67" GIF (`FREAKY67`, or a map ending on a PP ending in 67) |
| [/firmware/main/ui/flash_anim.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/ui/flash_anim.c) | The `updating` animation before the restart into the ROM bootloader |
| [/firmware/main/assets/asset_pack.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/assets/asset_pack.c) | Reads the asset packs in the `assets` and `user` partitions |
| [/firmware/main/ui/core/](https://github.com/OPad-dev/OPad/tree/main/firmware/main/ui/core) | Portable engine: layout model (`ui_core.h`), the LVGL-free source table and layout validation (`ui_model.c`), data subjects (`ui_data.c`), screen builder (`ui_screen.c`), result animations (`ui_anim.c`), default layouts and palette (`ui_defaults.c`), wire IDs (`ui_ids.h`). Depends only on LVGL, so `opad-ui-preview` compiles the same code for the desktop Screen Designer ([crates](../desktop/crates.md#7-opad-ui-preview)) |
| [/firmware/boards/waveshare_esp32s3_touch_lcd_2/board_display.c](https://github.com/OPad-dev/OPad/blob/main/firmware/boards/waveshare_esp32s3_touch_lcd_2/board_display.c) | ST7789 panel bring-up, sleep/wake, brightness |

`ui_ids.h` values are wire format shared with `protocol/opad.proto` and the desktop: append only, never renumber. The data sources a layout can bind are listed in [Customizing the Screen Layout](../../guides/customize-screen-layout.md).

## Display Hardware (`board_display.c`)

- **Panel**: ST7789, 320×240 RGB565, `LCD_RGB_ENDIAN_RGB`, colour inversion on; landscape via `swap_xy` and `mirror_x` on the panel, mirrored by `.rotation` in the LVGL display config. `.swap_bytes = true` gives the big-endian RGB565 the panel wants.
- **Bus**: `SPI2_HOST`, DMA (`buff_dma`), `BOARD_LCD_PIXEL_CLOCK_HZ = 80 MHz`: a full frame in ~15 ms instead of ~31 ms. That is above the ST7789's rated 62.5 MHz write clock; it was checked on a pad with no artifacts ([/firmware/boards/waveshare_esp32s3_touch_lcd_2/board_pins.h](https://github.com/OPad-dev/OPad/blob/main/firmware/boards/waveshare_esp32s3_touch_lcd_2/board_pins.h)).
- **Interrupt affinity**: the panel IO's SPI interrupt is allocated on core 1 (`isr_cpu_id = ESP_INTR_CPU_AFFINITY_1`), so LCD transfers never interrupt core 0.
- **Pins**: SCLK GPIO39, MOSI GPIO38, DC GPIO42, CS GPIO45, no reset line, backlight GPIO1 on LEDC PWM (`board_backlight_init`, `board_backlight_set`).

## LVGL Port and Render Loop (`ui_port.c`)

- **Port task**: `lvgl_port_init()` with `task_affinity = 1`, `task_priority = 2`, `task_max_sleep_ms = 500`. `esp_lvgl_port`'s tick timer lives on core 0, so `ui_init()` stops it (`lvgl_port_stop()`) and sets `lv_tick_set_cb(ui_tick_ms)`: LVGL reads `esp_timer` directly.
- **Draw buffers**: two (`double_buffer`) of `UI_SCREEN_W × UI_DRAW_BUF_LINES` = 320×40 pixels, 25.6 KB each, in internal DMA RAM. 20 lines saved 25.6 KB but drew the result animation a third slower.
- **Refresh**: `CONFIG_LV_DEF_REFR_PERIOD = 33` caps redraws at 30 fps; values change at most 10 times a second and 60 fps looked no different ([/firmware/sdkconfig.defaults](https://github.com/OPad-dev/OPad/blob/main/firmware/sdkconfig.defaults)).
- **`pad_timer_cb`** (`PAD_TIMER_PERIOD_MS = 20`, in the LVGL task):
  - loads `UI_SCREEN_PLAYING` while `runtime_get_state() == OPAD_STATE_PLAYING`, otherwise `UI_SCREEN_IDLE`; forces Idle while the HE pad is locked or calibrating; stops a result animation and the easter egg when a map starts;
  - triggers the easter egg when a map ends with PP ending in 67. One thing plays on top at a time: the egg replaces a result animation, and none starts while it plays;
  - `update_sleep()`: after `sleep_s` without activity (default 600 s) disables invalidation and sleeps the panel; activity wakes it and restores brightness;
  - while awake, `update_pad_sources()`: lifetime and per-map counts of the two game-key cards (`game_keys_slots`), an 80 ms key-flash hold so a tap is visible, totals, 1 s rolling KPS, PC/tosu status (clears daemon-sourced values when the port closes), uptime, and clock/date once a minute after the host has set the time.
- **Protocol-side API**: `ui_set_layout()`, `ui_play_animation()` (ignored during a map), `ui_trigger_easter_egg()` (`FREAKY67`, `PlayAnimation` id 127; only in Idle) take the LVGL lock from the protocol task; `ui_lock()` / `ui_unlock()` batch several updates and return false when headless.

## Memory Placement

- **LVGL pool**: `CONFIG_LV_MEM_SIZE_KILOBYTES = 160`, allocated from PSRAM at boot when `CONFIG_OPAD_LVGL_PSRAM = y` (default) through `LV_MEM_POOL_ALLOC` ([/firmware/main/ui/lvgl_psram_pool.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/ui/lvgl_psram_pool.h)). With the pool in internal RAM an HE V3 pad had too little DMA RAM left for the draw buffers and booted blank. `easter_egg_init()` adds a further 512 KB PSRAM pool for the GIF.
- **Static buffers in PSRAM** (`EXT_RAM_BSS_ATTR`, `CONFIG_SPIRAM_ALLOW_BSS_SEG_EXTERNAL_MEMORY`): `s_layouts` (`ui_port.c`), `s_pending_layouts` (`ui_store.c`), `s_subjects` / `s_str_buf` / `s_str_prev` (`ui_data.c`, behind `#ifdef ESP_PLATFORM` so the desktop preview builds without `esp_attr.h`).
- **Caches**: 32 KB instruction and 64 KB / 64 B-line data cache halve frame time for flash-resident code and fonts and the PSRAM pool (gameplay screen 29 → 14.5 ms per frame, per the comment in `sdkconfig.defaults`).

## Layouts and Deferred Persistence (`ui_store.c`)

- Two screens, `UI_SCREEN_IDLE` and `UI_SCREEN_PLAYING`, each up to `UI_MAX_WIDGETS = 32` widgets ([/firmware/main/ui/core/ui_core.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/ui/core/ui_core.h)). At boot `ui_store_load()` reads each, falling back to `ui_default_layout()`.
- Stored in `NVS_NS_UI` (`opad_ui`) under `layout0` / `layout1`, wrapped in `layout_blob_t` (`LAYOUT_BLOB_VERSION = 1`, size-checked against `ui_layout_t`).
- **No flash writes outside `IDLE`**: `ui_store_save()` and `ui_store_erase()` only set `s_pending_layouts`, `s_dirty_save_mask` and `s_dirty_erase_mask` while `runtime_get_state() != OPAD_STATE_IDLE`; `ui_store_flush_dirty()` (called by the runtime task) commits them in `IDLE` and retries a failed write after `FLUSH_RETRY_US = 10 s`.

## Hall Effect Calibration Overlay (`he_cal_ui.c`)

Built on `lv_layer_top()` with its own 20 ms LVGL timer, and only when `he_backend_running()` (MX pads have no calibration timer). The timer only draws a snapshot of the flow in `he_cal_engine.c`: a core-1 task (priority above LVGL) that `app_main` starts on every HE pad, screen or not, and that drains the frame samples every 20 ms, runs the capture, saves a finished run and reports progress to the app. So a pad whose display or LVGL failed at boot still calibrates from the app, and no NVS write or start barrier runs under the LVGL lock. <!-- src: /firmware/main/ui/he_cal_engine.c, /firmware/main/ui/he_cal_ui.c#he_cal_ui_timer_cb --> It implements decision D7 of [/docs/specs/v2-hall-effect-decisions.md](../../specs/v2-hall-effect-decisions.md); the user flow is in [Calibrating Hall Effect](../../guides/calibrate-hall-effect.md).

| Screen | Shown when | Text |
|---|---|---|
| `HE_LOCK_SCREEN_WAIT_FOR_APP` | Locked, first 5 s after boot (`BOOT_APP_WAIT_US`) | **Keys not calibrated** / "Looking for the OPad app..." |
| `HE_LOCK_SCREEN_USE_APP` | Locked, an app that can calibrate is connected | "Calibrate in the OPad app" / "on your PC"; no button |
| `HE_LOCK_SCREEN_NO_APP_BUTTON` | Locked, no capable app | "For the best setup, get the app:" `https://opad.dev/download` (`OPAD_DOWNLOAD_URL`) and a **Calibrate here** button |
| Rest | Calibration started | **Calibrating** / "Take your fingers off both keys" (all keys on V3) |
| Key *n* | Each key in turn | **Key *n*** / "Press key *n* all the way, 5 times", five progress boxes |
| Success | All keys captured and saved | **Done!** / "Your keys are ready", green, 1 s |
| Failure | Capture error, save error, or the app disconnected | **Calibration failed** with the reason, red, 2 s; a **Try again** button only on a locked pad with no app |

The button uses `he_cal_button.c` (down and up inside it, excursion under 30 px), so a swipe across it does nothing. The lock lifts as soon as the new calibration is saved; no reboot.

## Asset Packs and the Flash Animation (`asset_pack.c`, `flash_anim.c`)

The `assets` (OPad's, 5 MB) and `user` (the owner's, 6.8 MB) partitions each hold one asset pack: a 64-byte header with a CRC32 of the rest (for the tools: the pad checks only the header, table and entry bounds, so a torn pack can show broken frames but is never read outside its partition), a table of 64-byte entries (name, GIF or MJPEG, size, frame count, time per frame) and their data. `scripts/build_asset_pack.py` writes a pack and checks each asset on the PC first: an MJPEG must be baseline JPEG (SOF0), which JPEGDEC decodes (4:2:0 or 4:4:4). `opadctl flash --full` writes `opad-assets.bin` and `opad-user.bin` when they are next to the app image. <!-- src: /firmware/main/assets/asset_pack.h, /scripts/build_asset_pack.py, /desktop/cli/src/flash.rs#resolve_flash_set -->

`asset_pack_open()` maps a pack with `esp_partition_mmap()` and reads it through the flash cache, never with `esp_flash_read()`, which turns the cache off on both cores and would stall the keys. A missing, erased or unreadable pack is reported as absent, and everything that uses one carries on without it. <!-- src: /firmware/main/assets/asset_pack.c -->

The MJPEGs named `updating` and `boot` are drawn straight to the panel, without LVGL (`flash_anim.c`). OPad's own are stills: one baseline JPEG each, 4:4:4 at quality 100, dithered to RGB565 before encoding (`firmware/assets/`, built into the pack by `firmware/CMakeLists.txt`); a clip of several frames still plays. JPEGDEC (`firmware/components/jpegdec`, vendored so its ESP32-S3 SIMD code is on: 23–27 ms a frame on the pad, against 54–59 ms with TJpgDec before) decodes a whole frame into a 150 KB buffer in PSRAM, which then goes out in 20-column strips through two DMA buffers in internal RAM, ~19 ms a frame. Those two and the decoder's state (~19 KB) are taken by a clip's first frame and freed when it ends, and each frame is decoded and handed over under one lock (`s_decoder`), so two players never share the decoder mid-frame. The panel's TE pin is not wired, yet frames do not tear: the panel refreshes its 320 columns left to right, ~16.3 ms a refresh, and `board_display_read_scanline()` reads the line it is at (ST7789 `RDSCANL`, answered on the data line, GPIO38, while the SPI pins are driven by hand for ~160 µs; each read answers with the line of the read before it, so it reads twice). A frame starts when the refresh is 60–130 lines in: ahead of the strips and faster, so one refresh shows the old frame whole and the next the new one whole. A slow-motion video of the panel showed no tear this way, and tears with strips sent right to left or with rows. Where the line cannot be read, frames go out at once and may tear. It is drawn in three places: <!-- src: /firmware/main/ui/flash_anim.c, /firmware/boards/waveshare_esp32s3_touch_lcd_2/board_display.c#board_display_read_scanline, /firmware/components/jpegdec/README.md -->

- **Update over USB** (`OtaBegin`, `ota/ota_usb.c`): its first frame goes up at once and LVGL's invalidation is switched off; a still stays up as it is, a clip loops from a task of its own while the image is written, two rounds (`LOOP_ROUNDS`), then its last frame stays up. When the image is verified the backlight is latched on (`board_backlight_hold_on()`: GPIO1's hold survives `esp_restart()`), a flag in RTC memory says so, and the runtime task saves the pad's state and restarts. A transfer that fails gives the screen back to LVGL instead. <!-- src: /firmware/main/ota/ota_usb.c, /firmware/main/runtime/runtime.c#runtime_request_restart_then -->
- **Every boot** (`flash_anim_boot()`, from `ui_init()`): the `boot` image (or clip) is shown from a task on core 1 while the UI is built behind it, LVGL's invalidation off meanwhile. It stays up for its time per frame (2 s for OPad's, `FPS` 0.5 in the pack), then fades into the screen LVGL has built over 0.5 s (`FADE_US`, eased in and out): `lv_snapshot` draws the active screen, and the top layer over it when that has children, into PSRAM, and each frame of the fade is blended from the two (5-bit alpha on packed RGB565) and goes out as a clip's frames do, without tearing. Then LVGL draws again, the same picture. Without the memory or the snapshot there is no fade, and LVGL draws at once. The keys and USB are up before it starts. A panel just reset is painted black first. After an update over USB (`flash_anim_resuming()`), `board_display_init()` skips the panel's software reset, so the panel, whose reset pin is not wired, keeps the update's last frame until the boot image goes up; it still sets FRCTRL2 back to ~60 Hz, as a test build that left it at ~119 Hz turned the panel grey with lines. Without a `boot` entry LVGL draws at once. <!-- src: /firmware/main/ui/flash_anim.c#flash_anim_boot, /firmware/main/ui/ui_port.c#ui_init, /firmware/boards/waveshare_esp32s3_touch_lcd_2/board_display.c -->
- **ROM bootloader flash** (`reboot_to_rom_download()`, hosts without the update over USB): a still goes up and the ROM starts at once; a clip plays for up to 1.2 s (`FLASH_ANIM_MS`). Either way the last frame stays up with the backlight latched while the ROM writes; the host waits 3 s for the bootloader before its next trigger. The RTC reset at the end of that flash clears the latch, so nothing carries on. <!-- src: /firmware/main/usb/usb_cdc.c#reboot_to_rom_download, /desktop/crates/opad-device/src/flash.rs#enter_bootloader -->

An `lv_image` redrawn from a decoded frame at 12 fps hung the pad within 4–30 s in a test build (interrupt watchdog, no coredump), while the grade animations redrawn as often for 90 s did not, which is why the flash animation bypasses LVGL. <!-- src: docs/history/2026-11-28-asset-demo-hang.md -->

`CONFIG_LV_USE_TJPGD` is off: as an image decoder LVGL asks it first about every image it draws, and its info callback keeps a 4 KB work buffer on the stack, more than the LVGL task (7168 bytes) has left while drawing. With it on, the easter egg's GIF restarted the pad (firmware 1.0.0-rc.3), and the hang above is very likely the same overflow. <!-- src: /firmware/sdkconfig.defaults, docs/history/2026-12-01-easter-egg-stack-overflow.md -->
