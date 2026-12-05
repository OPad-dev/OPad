# Lottie test animations

What the Lottie test build plays (`CONFIG_OPAD_LOTTIE_TEST`,
`main/diag/lottie_test.c`), each in LottieMCU's LMC1 format
(`components/lottiemcu`). The build embeds `spinner.lmc` and `result.lmc`,
and plays each four times: with 4 and 2 anti-aliasing samples, and with
LottieMCU's tables in PSRAM and in internal RAM.

| File | What it is | How it was made |
|---|---|---|
| `spinner.lmc` | LottieMCU's own demo, 806 bytes | The bytes of upstream's `examples/Benchmark/demo_spinner.h` |
| `result.lmc` | An animation written as code: a star, rings, arcs, particles and a gradient, 2.3 KB | `make_result.py` writes the Lottie JSON, `lottie2mcu.py` converts it |
| `boot_gif.lmc` | The boot GIF (anime artwork, 320x240, 90 frames) traced into vector shapes, 849 KB for 10 of its frames | Lottie Forge traces it, `retime.py` restores its length, `lottie2mcu.py` converts it. No longer embedded: it drew at 3.7 frames per second |

## Making them again

```sh
conv=../../components/lottiemcu/tools/lottie2mcu.py

python3 make_result.py result.json
python3 $conv result.json --bin result.lmc --size 320x240

# Lottie Forge (github.com/jobitjoseph/LottieForge, index.html at 93618ad) is a
# page for a browser; forge.mjs drives it in headless Chromium (needs node and
# chromium, and the network for the libraries the page loads)
node forge.mjs path/to/LottieForge/index.html boot.gif boot_gif.raw.json \
    colors=24 tol=0.5 omit=4 blur=0 frames=10 seq=smart
python3 retime.py boot_gif.raw.json boot_gif.json 90
python3 $conv boot_gif.json --bin boot_gif.lmc --size 320x240
```

`lottie2mcu.py` prints the largest path of an animation, and LottieMCU's
stats the points, polygons and shapes of each frame; `lottie_test.c` sizes
LottieMCU's tables for them (22 KB for the spinner and 31 KB for the result,
against 57 KB with its defaults). `boot_gif` needs them above the defaults:
12000 points, 800 polygons, 500 shapes, paths of 1024 vertices.

Lottie Forge's own `.lmc` export is not used: at that commit it writes a
header and raw path points, not the LMC1 records LottieMCU reads.
