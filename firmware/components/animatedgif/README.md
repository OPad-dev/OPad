# AnimatedGIF (vendored)

[AnimatedGIF](https://github.com/bitbank2/AnimatedGIF) by Larry Bank, BitBank
Software, Apache-2.0 (`LICENSE`): `AnimatedGIF.cpp`, `AnimatedGIF.h` and
`gif.inl` as they are in `src/` at commit
`bbe834c350adcaca2a5c0741b7b92622da8b7c34` (2026-11-30, 2.2.3 in its
`library.properties`), unchanged. The animation test build
(`main/diag/anim_test.c`, `CONFIG_OPAD_ANIM_TEST`) decodes GIFs with it; no
product build uses it.

Ours, next to it:

- `shim/gif_arduino.h`: `millis()` and `delay()`, which the library takes from
  the Arduino core, included ahead of its sources.
- `include/gif_player.h`, `gif_player.cpp`: a C interface for the firmware.

Not vendored: `s3_transparent.S`, its ESP32-S3 SIMD code, which upstream only
builds for Arduino boards.

Its turbo decoder is not exact at this commit: decoding the test GIF on a PC,
turbo left about ten wrong pixels a frame just right of each frame's
rectangle, where the standard decoder gave every frame of the GIF exactly.
