# JPEGDEC (vendored)

[JPEGDEC](https://github.com/bitbank2/JPEGDEC) 1.6.2 by Larry Bank, BitBank
Software, Apache-2.0 (`LICENSE`), as the component registry ships it
(`bitbank2/jpegdec`). The pad's animations (`main/ui/flash_anim.c`) decode
their MJPEG frames with it.

One change: upstream only turns on its ESP32-S3 SIMD code (`s3_simd_*.S`,
colour conversion) in Arduino builds, behind `ARDUINO_ARCH_ESP32` and
esp-dsp's `dsps_fft2r_platform.h`, and declares the assembly functions with
`extern "C"`, which a C build refuses. Here the three guards test
`ESP_PLATFORM` and `CONFIG_IDF_TARGET_ESP32S3` instead, and the `extern "C"`
is only used from C++. On the pad that took a 320x240 frame from 43 to 27 ms
(boot clip) and from 35 to 23 ms (updating clip).
