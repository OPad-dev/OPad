# Animation test

The animation test build (`CONFIG_OPAD_ANIM_TEST`, `main/diag/anim_test.c`)
loops 320x240 animations straight to the panel and reports their frame rate.
It plays two kinds: a GIF as it is, decoded with AnimatedGIF
(`components/animatedgif`), and an OPAN animation (`components/opan`), which
`scripts/gif2opan.py` makes from a GIF. The animations are not in the
repository: they are read from the "user" asset pack, which only a full flash
writes.

```sh
cd firmware
idf.py -B build-anim -D SDKCONFIG=build-anim/sdkconfig \
    -D "SDKCONFIG_DEFAULTS=sdkconfig.defaults;sdkconfig.anim" build
python3 ../scripts/gif2opan.py path/to/the.gif the.opan --check
python3 ../scripts/build_asset_pack.py --partition user \
    -o build-anim/opad-user.bin --label animtest \
    --opan "the animation" the.opan --gif "the gif" path/to/the.gif
opadctl flash --full build-anim       # the first time: writes the pack too
opadctl flash build-anim/opad-firmware.bin  # afterwards: the pack stays
opadctl logs -f                       # the events anim_test.c describes
```

Up to four animations of the pack play, each for two turns of 11 s; they have
to be 320x240.

## OPAN

A GIF packs its pixels with LZW, and unpacking that is what takes the time on
the pad: about as long for a pixel that did not change as for one that did.
OPAN (`components/opan/include/opan.h`) keeps the GIF's palette and stores,
for each frame, only the pixels that differ from the frame before. Each of
those is written as how likely its colour is after the colour it replaces
(0: the likeliest; the file carries that order for every colour, 64 KB), in
a code that is short for small numbers, and so are the lengths of the
stretches that stay and of those that change. Decoding a pixel is a few
shifts and two table lookups; a pixel that stays costs nothing.

`gif2opan.py` keeps the GIF's own palette and pixels. By default it stores
every pixel whose colour on the panel (RGB565) changed, which gives the GIF
exactly as the pad can show it. `--floor N` also leaves a pixel alone while
each colour channel is within N (of 255) of what the screen shows, measured
against the screen, so the difference never builds up. `--check` decodes the
result and compares it with the GIF.

## Measured (2026-12-06, HE V3 pad)

Two GIFs of the owner's, both 320x240 with one global palette:

- **boot**: 90 frames at 30 a second, 1.16 MB; frames after the first stored
  as the rectangle that changed (about 190x178 pixels).
- **updating**: 156 frames at 30 a second, 7.19 MB (more than the 6.8 MB user
  partition holds); every frame the whole screen, 44 % of the pixels changing
  from one frame to the next on average, 70 % at most.

| | boot, GIF | boot | updating `--floor 8` | updating `--floor 4` | updating |
|---|---|---|---|---|---|
| Size | 1164 KB | 736 KB | 2452 KB | 3246 KB | 4048 KB |
| Size with a byte for each stored pixel (the format before) | | 1268 KB | 3783 KB | 5347 KB | 7263 KB |
| Frames a second | 29.4 | 29.5 | 29.5 | 29.5 | 29.5 |
| Decoding a frame, average | 15.8 ms | 3.9 ms | 8.1 ms | 11.1 ms | 14.3 ms |
| Decoding a frame that is not the first, longest | 20.3 ms | 6.1 ms | 19.4 ms | 21.4 ms | 23.6 ms |
| Copying a frame to the image player's buffer | 5.3 ms | 4.8–6.3 ms | 6.4 ms | 5.7 ms | 4.9 ms |
| Frames more than 40 ms after the one before | 3 in 9 s | 0 in 11 s | 0 in 11 s | 0 in 11 s | 0 in 11 s |
| Longest time between two frames | 44 ms | 34.8 ms | 35.0 ms | 35.2 ms | 35.2 ms |
| PSRAM the player takes | 248 KB | 139 KB | 139 KB | 139 KB | 139 KB |
| Internal RAM the player takes | | 22 KB | 22 KB | 22 KB | 22 KB |

The GIF column is from 2026-12-05. The test never sends two frames less than
30 ms apart, which puts one on every second refresh of the panel: that is
what 29.5 a second is, the test's own pace. The GIF's first frame takes
longer than that to decode, so each time it starts over one frame stays up
about a refresh longer; no OPAN frame does.

The updating GIF was not played as a GIF on the pad: it does not fit the
partition, and on a PC AnimatedGIF takes 2.8 times as long for one of its
frames as for one of the boot GIF's, which on the pad would be about 45 ms,
some 20 frames a second.

The player's memory is the canvas (75 KB, a byte a pixel), a copy of the
file's colour order (64 KB) and, in internal RAM, the tables decoding reads
for nearly every pixel (`opan_fast_t`, 22 KB). The clip is in flash, where a
read that misses the cache takes microseconds: with numbers decoded bit by
bit and the order read from the file, the `--floor 8` animation took 19.9 ms
a frame and the one without `--floor` 27.7 ms, which is too long (19 frames
late in 11 s); with the tables in internal RAM, 9.2 and 15.2 ms; with the
copy of the order in PSRAM as well, the 8.1 and 14.3 ms above. With the
format before (a byte for each stored pixel, no tables) the `--floor 4`
animation took 6.7 ms a frame and 7.2 ms to copy.

`--floor` no longer decides whether the updating animation fits: without it
the file is 4048 KB. It decides how much the pad has to decode, and the size.

On a PC the decoder gave every frame of both GIFs as the converter made it
(boot, and the updating one without `--floor`, with 4 and with 8), under
ASan and UBSan too, and the host test (`test/host/test_opan.c`) decodes 400
random frames as written and 8400 damaged ones without leaving the picture.
AnimatedGIF's standard decoder gave the boot GIF exactly too; its turbo
decoder was 10 % faster on the pad and not exact (see
`components/animatedgif/README.md`), so the test does not use it.
