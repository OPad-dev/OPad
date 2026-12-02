# Prototype hardware removed (2026-11-30)

The boards made before V3, and everything that read them, were deleted from
the tree on 2026-11-30 (owner's decision: none of them left the prototype
stage, and none will be made again); their cases followed on 2026-12-02.
This records what went and where it still is.

## Where it is

Everything listed here is in the git history. The last commit that has all of
it is **`aaabc1a`** (2026-11-29, `main`; app 1.0.0-rc.9, firmware 1.0.0-rc.3).

```
git show aaabc1a:hardware/pcb/V1/README.md        # read one file
git worktree add ../opad-prototypes aaabc1a       # get the whole tree back, beside the repo
```

## What was removed

| What | Where it was (at `aaabc1a`) |
|---|---|
| Controller carrier V1, MX input module V1, HE input module V1.0/V1.1 (two keys, 8-pin JST cable): KiCad projects, production files, generator and export scripts | `hardware/pcb/V1/` |
| HE input module V2 (three keys, ADS7038; designed, never built) | `hardware/pcb/V2/` |
| The board checker's intended netlists for those boards | `hardware/verify/golden/carrier_v1.toml`, `mx_v1.toml`, `he_v1_1.toml`, `he_v2.toml` |
| Firmware input path of the prototype Hall Effect module (sensors read by the ESP32's own ADC) and its trace capture | `firmware/main/input/he_frame.c`, the ADC1 half of `firmware/main/input/he_backend.c`, `firmware/tools/he_replay.c` |
| The Hall bench firmware and its host tools | `firmware/main/diag/hall_bench.c`, `firmware/sdkconfig.hallbench`, `scripts/hall_bench.py`, `scripts/he_trace.py` |
| The cases for those boards: V1 (hand-wired switches, 20.3° screen deck; did not fit the V1 PCBs) and V1.1 (carrier on sockets and a two-key module), with V1.1's fit check. Removed 2026-12-02 | `hardware/3d/custom_case/V1/`, `hardware/3d/custom_case/V1.1/` |
| Reading keys from the MX prototype module (ID 0.30 V), the board test's reversed-JST-cable probe and spare-line test, and the app's checks for them | `firmware/main/app_main.c`, `firmware/main/diag/board_test.c`, `desktop/crates/opad-model/src/board_test.rs` |

What the V3 tooling took from those folders now lives in
`hardware/pcb/V3/scripts/` (`boardgen.py`, `export_production.py`), and the
footprints and symbols it used to copy from them are kept in
`hardware/pcb/V3/lib/`.

## What a prototype module does now

Its ID divider reads below 1.35 V. The pad names it a prototype module, keeps
its keys off and says so on the screen (`firmware/main/input/module_id.h`,
`firmware/main/app_main.c`).

## Still in the tree

- The V3 and V4 cases, which were built on V1.1 and say "as V1.1" where
  they kept something of it.
- `docs/specs/` and older `docs/history/` files that describe the prototypes
  name paths that are gone; read them at `aaabc1a`.
