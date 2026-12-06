#!/usr/bin/env python3
"""Measure a Hall Effect pad's noise from the HE debug firmware's log.

The firmware keeps every movement threshold at or above a noise floor in raw
counts (HE_NOISE_LIMITS in he_backend.c), and calibration tells a
resting key from a held one by a margin (rest_pressed_margin in
he_cal_capture.c). This reads how much an untouched key's reading really
moves, so those numbers come from a measurement.

The HE debug firmware logs one line per key every second:

    he.sec [ 381000 ms] K3 -2..+3 avg+0 step4

lowest..highest reading of that second against the key's rest, their mean,
and the largest change between two consecutive readings (50 us apart). The
daemon writes them to ~/.local/share/opad/he-debug.log.

    scripts/he_noise.py [LOG] [--last S | --from S --to S] [--key N] [--state NAME] [--floor 12] [--rest-floor 52]

Only seconds in which the key made no press or release, nor the second
before, are counted: leave the pad untouched while it records. Results come
per pad state (idle, playing, ...), since the screen and USB traffic differ,
and apart for a key held down (its mean sits away from rest): that row also
carries the finger's own movement, so only the keys at rest decide the
verdicts.

The log cannot tell an untouched key from one a finger rests on or presses
part of the way: that moves the reading without a press. So judge only what
was really left alone: a stretch of time (--from/--to, seconds since the pad
started), or during a map the key nobody plays (--state playing --key 3).
LOG may be a .gz. Plain Python 3, no deps.
"""

import argparse
import collections
import gzip
import os
import re
import sys

SEC = re.compile(r"he\.sec\s+\[\s*(\d+) ms\] K(\d) ([+-]\d+)\.\.([+-]\d+) avg([+-]\d+) step(\d+)")
EDGE = re.compile(r"he\.edge\s+\[\s*(\d+) ms\] K(\d) (DOWN|UP)")
CTX = re.compile(r"he\.ctx\s+\[\s*(\d+) ms\] state (\w+)")
ADC = re.compile(r"he\.adc\s+\[\s*(\d+) ms\] fr(\d+) late(\d+) gap(\d+) forg(\d+) rail(\d+) flt(\d+) stl(\d+) crc(\d+)")
# Calibration's own limits (he_cal_capture.c), to compare against
REST_MAX_SPREAD = 36
REST_PRESSED_MARGIN = 72


def read(path):
    opener = gzip.open if path.endswith(".gz") else open
    with opener(path, "rt", errors="replace") as fh:
        return fh.read().splitlines()


def last_boot(lines):
    starts = [i for i, l in enumerate(lines) if "debug log started" in l]
    return lines[starts[-1]:] if starts else lines


def pct(sorted_vals, p):
    return sorted_vals[min(len(sorted_vals) - 1, int(len(sorted_vals) * p))]


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("log", nargs="?", default=os.path.expanduser("~/.local/share/opad/he-debug.log"))
    ap.add_argument("--last", type=int, default=0, help="only the last SECONDS of the pad's newest boot")
    ap.add_argument("--from", dest="start", type=float, default=None, help="only from this second of the pad's uptime")
    ap.add_argument("--to", dest="end", type=float, default=None, help="only up to this second of the pad's uptime")
    ap.add_argument("--key", type=int, action="append", help="only this key (1-3); may be repeated")
    ap.add_argument("--state", action="append", help="only this pad state (idle, playing, ...); may be repeated")
    ap.add_argument("--floor", type=int, default=12, help="the firmware's movement floor, in counts")
    ap.add_argument("--rest-floor", type=int, default=52,
                    help="the firmware's floor above rest, in counts")
    args = ap.parse_args()

    lines = last_boot(read(args.log))
    secs = []  # (ms, key, lo, hi, avg, step, state)
    edges = collections.defaultdict(list)  # key -> [ms]
    adc = collections.Counter()
    state = "?"
    for l in lines:
        m = CTX.search(l)
        if m:
            state = m.group(2)
            continue
        m = SEC.search(l)
        if m:
            ms, key, lo, hi, avg, step = (int(g) for g in m.groups())
            secs.append((ms, key, lo, hi, avg, step, state))
            continue
        m = EDGE.search(l)
        if m:
            edges[int(m.group(2))].append(int(m.group(1)))
            continue
        m = ADC.search(l)
        if m:
            _, fr, late, gap, forg, rail, flt, stl, crc = (int(g) for g in m.groups())
            adc.update(frames=fr, late=late, foreign=forg, railed=rail, faults=flt, stalls=stl, crc=crc)
            adc["max_gap"] = max(adc["max_gap"], gap)
    if not secs:
        print(f"No he.sec lines for single keys in {args.log}.")
        print("They need the HE debug firmware (+hedebug) from this version on, and the daemon running.")
        return 2
    if args.last:
        newest = max(s[0] for s in secs)
        secs = [s for s in secs if s[0] > newest - args.last * 1000]
    if args.start is not None:
        secs = [s for s in secs if s[0] >= args.start * 1000]
    if args.end is not None:
        secs = [s for s in secs if s[0] <= args.end * 1000]
    if args.key:
        secs = [s for s in secs if s[1] in args.key]
    if args.state:
        secs = [s for s in secs if s[6] in args.state]
    if not secs:
        print("Nothing left in that selection.")
        return 2

    # A second counts when its key made no edge in it or in the one before
    def touched(ms, key):
        return any(ms - 2000 < e <= ms for e in edges.get(key, ()))

    groups = collections.defaultdict(list)
    skipped = collections.Counter()
    for ms, key, lo, hi, avg, step, st in secs:
        if touched(ms, key):
            skipped[key] += 1
        else:
            # Away from rest by more than noise could take it: a held key
            pos = "held" if abs(avg) > args.rest_floor else "rest"
            groups[(st, pos, key)].append((lo, hi, avg, step))

    print(f"{args.log}: newest boot, {len(secs)} key-seconds"
          + (f", last {args.last} s" if args.last else ""))
    print(f"ADC: {adc['frames']} readings, {adc['late']} late, longest gap {adc['max_gap']} us, "
          f"{adc['crc']} CRC errors, {adc['foreign']} foreign words, {adc['railed']} at a rail, "
          f"{adc['faults']} key faults, {adc['stalls']} stalls")
    print()
    print("Counts against rest. p2p: highest minus lowest reading within one second.")
    print("step: largest change between two readings 50 us apart.")
    print()
    print(f"{'state':<9}{'key':<4}{'at':<6}{'secs':>6}{'lowest':>8}{'highest':>8}{'p2p med':>9}{'p2p 99%':>9}"
          f"{'p2p max':>9}{'step 99%':>10}{'step max':>10}{'mean':>12}")
    worst_p2p = 0
    worst_step = 0
    worst_side = 0
    held_p2p = 0
    for (st, pos, key), rows in sorted(groups.items()):
        lo = min(r[0] for r in rows)
        hi = max(r[1] for r in rows)
        p2p = sorted(r[1] - r[0] for r in rows)
        step = sorted(r[3] for r in rows)
        avgs = [r[2] for r in rows]
        print(f"{st:<9}K{key:<3}{pos:<6}{len(rows):>6}{lo:>+8}{hi:>+8}{pct(p2p, 0.5):>9}{pct(p2p, 0.99):>9}"
              f"{p2p[-1]:>9}{pct(step, 0.99):>10}{step[-1]:>10}{min(avgs):>+7}..{max(avgs):<+4}")
        # A single reading's jump is electrical wherever the key sits
        worst_step = max(worst_step, step[-1])
        if pos == "held":
            held_p2p = max(held_p2p, p2p[-1])
            continue
        worst_p2p = max(worst_p2p, p2p[-1])
        worst_side = max(worst_side, -lo, hi)
    for key, n in sorted(skipped.items()):
        print(f"K{key}: {n} s left out (the key was pressed or released)")
    total = sum(len(r) for (_, pos, _), r in groups.items() if pos == "rest")
    print()
    if total < 3 * 60:
        print(f"Only {total} key-seconds at rest: record at least 5 minutes untouched before trusting this.")
    f = args.floor
    print(f"At rest: worst peak-to-peak {worst_p2p}, furthest from rest {worst_side}. "
          f"Worst single step {worst_step}. Movement floor {f}, floor above rest {args.rest_floor}.")
    if held_p2p:
        print(f"Held down: worst peak-to-peak {held_p2p} (the finger's movement included). Rapid trigger "
              f"sensitivities below that would release a key held this still.")
    # Rapid trigger measures from the extreme a key reached, so the noise's
    # whole peak-to-peak, not half of it, has to stay under the floor
    if worst_p2p * 3 <= f * 2:
        print(f"  Noise floor: OK, the floor is {f / max(worst_p2p, 1):.1f}x the worst peak-to-peak.")
    elif worst_p2p < f:
        print(f"  Noise floor: TIGHT, the worst peak-to-peak is {100 * worst_p2p // f} % of it. "
              f"Suggested: {-(-worst_p2p * 3 // 2)}.")
    else:
        print(f"  Noise floor: TOO LOW, noise alone crosses it. Suggested: {-(-worst_p2p * 3 // 2)}.")
    if worst_step * 2 <= f:
        print("  Spike filter: not needed, no single reading jumped half the floor.")
    elif worst_step < f:
        print("  Spike filter: borderline, a single reading jumped more than half the floor.")
    else:
        print("  Spike filter: NEEDED, one reading alone jumped past the floor (a phantom press).")
    # The lowest release point is the rest floor above the calibrated rest
    if worst_side * 3 <= args.rest_floor * 2:
        print(f"  Rest floor: OK, the furthest reading from rest is {worst_side} of {args.rest_floor}.")
    else:
        print(f"  Rest floor: TIGHT, a key at rest read {worst_side} from its calibrated rest, "
              f"of {args.rest_floor}.")
    if worst_p2p <= REST_MAX_SPREAD and worst_side * 2 <= REST_PRESSED_MARGIN:
        print(f"  Calibration: OK, rest noise fits its limits (spread {REST_MAX_SPREAD}, "
              f"held-key margin {REST_PRESSED_MARGIN}).")
    else:
        print(f"  Calibration: its rest limits (spread {REST_MAX_SPREAD}, held-key margin "
              f"{REST_PRESSED_MARGIN}) are too close to this noise.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
