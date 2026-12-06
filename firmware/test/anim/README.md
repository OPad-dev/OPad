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
for each frame, only the pixels that differ from the frame before, as they
are. Decoding is one table lookup per stored pixel. The file is larger than
the GIF when most of the picture changes from frame to frame.

`gif2opan.py` keeps the GIF's own palette and pixels. By default it stores
every pixel whose colour on the panel (RGB565) changed, which gives the GIF
exactly as the pad can show it. `--floor N` also leaves a pixel alone while
each colour channel is within N (of 255) of what the screen shows, measured
against the screen, so the difference never builds up; that is what makes a
picture with noise or soft gradients small enough. `--check` decodes the
result and compares it with the GIF.

## Measured (2026-12-05, HE V3 pad)

Two GIFs of the owner's, both 320x240 with one global palette:

- **boot**: 90 frames at 30 a second, 1.16 MB; frames after the first stored
  as the rectangle that changed (about 190x178 pixels).
- **updating**: 156 frames at 30 a second, 7.19 MB (more than the 6.8 MB user
  partition holds); every frame the whole screen, 44 % of the pixels changing
  from one frame to the next on average, 70 % at most.

| | boot, GIF | boot, OPAN | updating, OPAN `--floor 4` |
|---|---|---|---|
| Size | 1164 KB | 1268 KB | 5347 KB |
| Frames a second | 29.4 | 29.4 | 29.4 |
| Decoding a frame, average | 15.8 ms | 2.3 ms | 6.7 ms |
| Decoding a frame that is not the first, longest | 20.3 ms | 3.3 ms | 8.3 ms |
| Decoding the first frame (the whole picture) | 39 ms | 11 ms | 11.5 ms |
| Copying a frame to the image player's buffer | 5.3 ms | 5.6 ms | 7.2 ms |
| Frames more than 40 ms after the one before | 3 in 9 s | 0 in 11 s | 0 in 11 s |
| Longest time between two frames | 44 ms | 34.5 ms | 34.8 ms |
| PSRAM the player takes | 248 KB | 150 KB | 150 KB |
| Internal RAM free while it plays | 111.9 KB | 111.9 KB | 111.9 KB |

The test never sends two frames less than 30 ms apart, which puts one on
every second refresh of the panel: that is what 29.4 a second is, the test's
own pace. The GIF's first frame takes
longer than that to decode, so each time it starts over one frame stays up
about a refresh longer; no OPAN frame does.

The updating GIF was not played as a GIF on the pad: it does not fit the
partition, and on a PC AnimatedGIF takes 2.8 times as long for one of its
frames as for one of the boot GIF's, which on the pad would be about 45 ms,
some 20 frames a second.

Without `--floor` the updating animation is 7263 KB, which does not fit
either; with `--floor 4` it stores 35 % of the picture a frame (34 KB, 49 KB
at most). Its speed is not what asked for the floor: a frame takes about
14 ms to decode and copy and has 28 ms.

On a PC the OPAN decoder gave every frame of both GIFs exactly (boot and the
updating one without `--floor`, compared with Pillow's as RGB565), and
refused 60 corrupted files of 60 under ASan and UBSan. AnimatedGIF's standard
decoder gave the boot GIF exactly too; its turbo decoder was 10 % faster on
the pad and not exact (see `components/animatedgif/README.md`), so the test
does not use it.
