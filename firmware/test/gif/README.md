# GIF test

The GIF test build (`CONFIG_OPAD_GIF_TEST`, `main/diag/gif_test.c`) loops a
320x240 GIF straight to the panel with AnimatedGIF
(`components/animatedgif`) and reports its frame rate. The GIF is not in the
repository: it is read from the "user" asset pack, which only a full flash
writes.

```sh
cd firmware
idf.py -B build-gif -D SDKCONFIG=build-gif/sdkconfig \
    -D "SDKCONFIG_DEFAULTS=sdkconfig.defaults;sdkconfig.gif" build
python3 ../scripts/build_asset_pack.py --partition user \
    -o build-gif/opad-user.bin --label giftest --gif "boot gif" path/to/the.gif
opadctl flash --full build-gif        # the first time: writes the pack too
opadctl flash build-gif/opad-firmware.bin   # afterwards: the pack stays
opadctl logs -f                       # the events gif_test.c describes
```

The first GIF of the pack is the one played; it has to be 320x240.

## Measured (2026-12-05, HE V3 pad)

The owner's boot GIF: 320x240, 90 frames at 30 a second, 1.16 MB, one global
palette, frames after the first stored as the rectangle that changed (about
190x178 pixels).

| | State in internal RAM | State in PSRAM |
|---|---|---|
| Frames a second, over 9 s | 29.4 | 29.4 |
| Decoding a frame, average | 14.8 ms | 15.8 ms |
| Decoding a frame that is not the first, longest | 19.5 ms | 20.3 ms |
| Decoding the first frame (the whole picture) | 39 ms | 39 ms |
| Copying a frame to the image player's buffer | 5.3 ms | 5.3 ms |
| Internal RAM the player takes | 24 KB | 0 |
| PSRAM the player takes | 225 KB | 248 KB |
| Internal RAM free while it plays | 87.9 KB | 111.9 KB |

A frame goes out every second refresh of the panel, which is what 29.4 a
second is. The first frame takes longer than that to decode, so each time the
GIF starts over one frame stays up about a refresh longer (three frames in
9 s came more than 40 ms after the one before, the longest 44 ms).

On a PC every one of the 90 frames AnimatedGIF's standard decoder gave was
the GIF's, pixel for pixel (compared with Pillow's, as RGB565). Its turbo
decoder was 10 % faster on the pad and not exact (see
`components/animatedgif/README.md`), so the test does not use it.
