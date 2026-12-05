# LottieMCU (vendored)

[LottieMCU](https://github.com/jobitjoseph/LottieMCU) 1.1.0 by Jobit Joseph,
MIT (`LICENSE`): `LottieMCU.cpp` and `LottieMCU.h` as upstream ships them at
commit `044ad10` (2026-10-27), unchanged. It plays Lottie animations that its
`tools/lottie2mcu.py` converted to the LMC1 binary format, rendering a strip
of lines at a time.

OPad's own files beside it:

- `shim/Arduino.h`: the two things the library takes from the Arduino core,
  so it builds under ESP-IDF. The build defines `ARDUINO_ARCH_ESP32` for this
  component only, which is what turns on the library's PSRAM allocation.
- `lottie_player.cpp`, `include/lottie_player.h`: a C interface that renders
  a frame into a caller's frame buffer.

Only test builds use it so far (`CONFIG_OPAD_LOTTIE_TEST`,
`main/diag/lottie_test.c`).
