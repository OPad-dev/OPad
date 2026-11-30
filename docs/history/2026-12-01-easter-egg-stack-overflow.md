# The easter egg restarted the pad (2026-12-01)

A record of what was found, not current guidance: the code and `git log` win.

## What happened

During the Hall Effect tests of 2026-11-30/12-01 the owner's pad restarted by
itself about a second after a map ended (reset reason `PANIC`). The coredump
(below) points at the "67" easter egg, which a map ending on a PP ending in 67
plays; that map's PP was not recorded.

`opadctl freaky67` restarted the pad on the first try on each of these:

| Firmware | Restarted? |
|---|---|
| `feat/he-v3-hardening` at `503170d`, HE debug build | yes |
| `feat/he-v3-hardening` at `6194f7e`, product build | yes |
| `main` at `aaabc1a` (firmware 1.0.0-rc.3) | yes |
| The fix (`lv_tjpgd_deinit()` in `ui_init`), 12 times, then pop, drop and burst | no |

## Cause

Read from the coredump partition (0x420000, 64 KB) with the pad in the ROM
bootloader, and opened in gdb against an ELF built from the same commit:

- the panic was `A stack overflow in task` with a garbled name; the task
  missing from the dump's list was `taskLVGL` (7168 bytes of stack,
  `ESP_LVGL_PORT_INIT_CONFIG`);
- the interrupted code was `decoder_info` of LVGL's `lv_tjpgd.c`, called from
  `image_decoder_get_info`;
- that function keeps `uint8_t workb[4096]` on its stack, whatever the image
  is. It was entered with about 2.9 KB of the stack in use and took 4.3 KB more:
  some 130 bytes past the end, into the task's own control block, which sat
  right below its stack. The interrupt that arrived there saved its frame on top of
  the control block.

`CONFIG_LV_USE_TJPGD=y` came with the flash animation (`8353b32`,
2026-11-28) for TJpgDec itself. LVGL also registers it as an image decoder,
and the newest decoder is asked first about every image: so since then the
easter egg's GIF went through that 4 KB frame. Nothing else in the firmware
draws an LVGL image, which is why only the easter egg did it.

## The fix

`ui_init` removes LVGL's TJPGD image decoder right after LVGL starts
(`lv_tjpgd_deinit()`); `flash_anim.c` calls TJpgDec directly and does not use
it. Measured after the fix with `uxTaskGetStackHighWaterMark`: the LVGL task
never used 2508 of its 7168 bytes across 12 easter eggs and the three grade
animations.

## The asset demo hang

[2026-11-28-asset-demo-hang.md](2026-11-28-asset-demo-hang.md) left a hang
unexplained: an `lv_image` drawn again and again restarted the pad, while the
grade animations (no image) did not. That build had the same decoder
registered, so this is very likely the same overflow. It was not tried again:
the demo build no longer exists.
