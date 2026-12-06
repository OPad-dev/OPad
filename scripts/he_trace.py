#!/usr/bin/env python3
"""Capture every reading of a Hall Effect pad and replay it through the engine.

Needs the HE trace firmware on the pad (CONFIG_OPAD_HE_TRACE,
firmware/main/input/he_trace.h) and opad-daemon running:

    cd firmware
    idf.py -B build-trace -D SDKCONFIG=build-trace/sdkconfig \\
      -D "SDKCONFIG_DEFAULTS=sdkconfig.defaults;sdkconfig.hedebug;sdkconfig.hetrace" build
    opadctl flash build-trace/opad-firmware.bin

    scripts/he_trace.py capture NAME [--out DIR] [--note TEXT]
        Arms a capture (`opadctl latency reset`), waits while the pad fills
        its buffer (about a minute and a half of every key's readings, 20 000
        a second, nothing sent meanwhile) and puts it back together from
        he-debug.log: DIR/NAME.hetrace (the readings, packed) and
        DIR/NAME.json (calibration, thresholds, what the pad logged meanwhile).

    scripts/he_trace.py session [--out DIR] [--only NAME]
        The captures the noise floors are decided from, one after the other:
        says what to do with the keys, waits for Enter, captures.

    scripts/he_trace.py show FILE.hetrace... [--dmax 48]
        Each key's noise, and how many presses and releases rapid trigger
        would send at a sensitivity of 1..dmax counts if the key were inside
        its region for the whole capture. Run by the pad's own engine
        (firmware/test/host/he_replay.c, built here with cc).

    scripts/he_trace.py reversals [--from MIN] [--to MIN]
        The same counts as the pad keeps them by itself, every minute, from
        the "he.zz" lines of its newest boot: the long untouched run.

    scripts/he_trace.py replay FILE.hetrace ARGS...
        he_replay itself (stats, still, engine, export) on a capture.

Linux. Plain Python 3, no deps; `show` and `replay` need a C compiler.
"""

import argparse
import base64
import json
import os
import re
import subprocess
import sys
import tempfile
import time
import zlib

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DEFAULT_LOG = os.path.expanduser("~/.local/share/opad/he-debug.log")
LINE = re.compile(r"^(\S+ \S+) \S+\s+(he\.\w+)\s+\[\s*(\d+) ms\] (.*)$")
# The sensitivities of the he.zz lines (HE_TRACE_ZZ_D in he_trace_core.h)
ZZ_D = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 18, 20, 22, 24, 28, 32, 40, 48]


class Follow:
    """Lines appended to the log from now on, across its 50 MB rotation."""

    def __init__(self, path):
        self.path = path
        self.fh = None
        self.buf = ""
        if os.path.exists(path):
            self.fh = open(path, "r", errors="replace")
            self.fh.seek(0, os.SEEK_END)

    def lines(self):
        if self.fh is None:
            if not os.path.exists(self.path):
                return []
            self.fh = open(self.path, "r", errors="replace")
        self.buf += self.fh.read()
        try:
            # Moved aside by the daemon: finish it, then follow the new one
            if os.stat(self.path).st_ino != os.fstat(self.fh.fileno()).st_ino:
                self.buf += self.fh.read()
                self.fh.close()
                self.fh = open(self.path, "r", errors="replace")
                self.buf += self.fh.read()
        except FileNotFoundError:
            pass
        *whole, self.buf = self.buf.split("\n")
        return whole


def capture(args):
    os.makedirs(args.out, exist_ok=True)
    base = os.path.join(args.out, args.name)
    if os.path.exists(base + ".hetrace") and not args.force:
        sys.exit(f"{base}.hetrace exists (--force to replace it)")
    follow = Follow(args.log)
    started = time.time()
    r = subprocess.run([args.opadctl, "latency", "reset"], capture_output=True, text=True)
    if r.returncode != 0:
        sys.exit(f"`{args.opadctl} latency reset` failed: {r.stderr.strip() or r.stdout.strip()}")

    armed = None
    head = {}
    keys = {}
    cfg = {}
    context = []
    chunks = {}
    expected = None
    done = False
    last_note = 0.0
    while not done:
        if time.time() - started > args.timeout:
            sys.exit(f"No capture after {args.timeout} s. Is the HE trace firmware on the pad "
                     f"and opad-daemon running? ({len(chunks)} lines received)")
        got = follow.lines()
        if not got:
            time.sleep(0.05)
        for line in got:
            m = LINE.match(line)
            if not m:
                continue
            wall, tag, ms, msg = m.groups()
            if tag == "he.trd":
                if armed is not None and head:
                    seq, b64 = msg.split(" ", 1)
                    chunks[int(seq, 16)] = base64.b64decode(b64)
                continue
            if tag != "he.trc":
                if armed is not None and not head:
                    context.append(f"{wall} {tag} [{ms} ms] {msg}")
                continue
            w = msg.split()
            if w[0] == "armed":
                armed = int(w[1])
                head, keys, cfg, chunks = {}, {}, {}, {}
                context = []
                print(f"Armed (capture {armed}): recording", flush=True)
            elif armed is None:
                continue
            elif w[0] == "begin" and int(w[1]) == armed:
                head = {"id": armed, "frames": int(w[2]), "bytes": int(w[3]), "crc32": w[4],
                        "t0_us": int(w[5]), "t1_us": int(w[6])}
                print(f"Recorded {head['frames']} frames in "
                      f"{(head['t1_us'] - head['t0_us']) / 1e6:.1f} s: receiving", flush=True)
            elif w[0] == "adc":
                head["late_frames"] = int(w[2])
                head["max_gap_us"] = int(w[4])
                head["frames_without_reading"] = [int(x) for x in w[6:9]]
            elif w[0] == "ctx":
                head["state_armed"] = w[2]
                head["state_sent"] = w[4]
            elif w[0] == "key":
                keys[int(w[1])] = {"rest": int(w[3]), "full": int(w[5]), "direction": w[6],
                                   "calibrated": w[7] == "calibrated"}
            elif w[0] == "cfg":
                cfg[int(w[1])] = {"actuation": int(w[3]), "release": int(w[5]), "top_reset": int(w[7]),
                                  "rt_press": int(w[9]), "rt_release": int(w[11]), "mode": w[12]}
            elif w[0] == "end" and head and int(w[1]) == armed:
                expected = int(w[2])
                done = True
        if head and time.time() - last_note > 5 and chunks:
            last_note = time.time()
            print(f"  {len(chunks)} lines", flush=True)

    missing = [i for i in range(expected) if i not in chunks]
    if missing:
        sys.exit(f"{len(missing)} of {expected} lines never arrived (first: {missing[0]}). Capture again.")
    data = b"".join(chunks[i] for i in range(expected))
    crc = f"{zlib.crc32(data) & 0xFFFFFFFF:08x}"
    if len(data) != head["bytes"] or crc != head["crc32"]:
        sys.exit(f"The capture arrived damaged ({len(data)} bytes, CRC {crc}; "
                 f"the pad sent {head['bytes']}, {head['crc32']}). Capture again.")
    with open(base + ".hetrace", "wb") as f:
        f.write(data)
    meta = dict(head, name=args.name, note=args.note, taken=time.strftime("%Y-%m-%d %H:%M:%S", time.localtime(started)),
                keys=keys, thresholds=cfg, logged_meanwhile=context)
    with open(base + ".json", "w") as f:
        json.dump(meta, f, indent=1)
    print(f"{base}.hetrace: {head['frames']} frames, {len(data)} bytes, "
          f"{head.get('late_frames', '?')} late frames, longest gap {head.get('max_gap_us', '?')} us")
    return 0


# The captures the floors are decided from (docs/specs/v2-hall-effect-decisions.md,
# "Reproducing the measurements"). Each lasts as long as the pad's buffer.
SESSION = [
    ("rest", "Hands off the pad. Do not touch it or the desk until it says it is receiving."),
    ("tap-k1", "Tap key 1 only, hard and fast, down to the bottom, the whole time. Never touch keys 2 and 3."),
    ("tap-k2", "Tap key 2 only, hard and fast, down to the bottom, the whole time. Never touch keys 1 and 3."),
    ("tap-k3", "Tap key 3 only, hard and fast, down to the bottom, the whole time. Never touch keys 1 and 2."),
    ("hold-mid", "One finger on each key. Hold all three about half way down, as still as you can, "
                 "the whole time. Get there before pressing Enter."),
    ("hold-bottom", "One finger on each key. Hold all three at the bottom with a normal, steady force, "
                    "the whole time. Get there before pressing Enter."),
    ("slow", "Press each key in turn as slowly as you can to the bottom, push hard there for a moment, "
             "and let it come back just as slowly. Keep going round the three keys."),
    ("play", "Start a map you play with keys 1 and 2 and play it as usual. Press Enter once the notes start "
             "(the pad must say it is playing)."),
]


def session(args):
    steps = [s for s in SESSION if args.only is None or s[0] in args.only]
    for i, (name, what) in enumerate(steps, start=1):
        print(f"\n[{i}/{len(steps)}] {name}\n  {what}")
        try:
            input("  Enter when ready (Ctrl-C to stop here)... ")
        except KeyboardInterrupt:
            print()
            return 1
        capture(argparse.Namespace(name=name, out=args.out, note=what, log=args.log, opadctl=args.opadctl,
                                   timeout=args.timeout, force=True))
        print("  You can let go.")
    print(f"\nDone: {len(steps)} captures in {args.out}")
    return 0


def build_replay():
    """he_replay, built into a temporary folder; returns its path."""
    out = os.path.join(tempfile.mkdtemp(prefix="he_replay."), "he_replay")
    fw = os.path.join(REPO, "firmware")
    subprocess.run(
        [os.environ.get("CC", "cc"), "-O2", "-Wall", "-Wextra", "-I", os.path.join(fw, "main"),
         os.path.join(fw, "main/input/he_rt.c"), os.path.join(fw, "main/input/he_params.c"),
         os.path.join(fw, "test/host/he_replay.c"), "-lm", "-o", out],
        check=True)
    return out


def show(args):
    tool = build_replay()
    for path in args.files:
        meta = {}
        if os.path.exists(path[:-len(".hetrace")] + ".json"):
            with open(path[:-len(".hetrace")] + ".json") as f:
                meta = json.load(f)
        print(f"== {path}" + (f": {meta['note']}" if meta.get("note") else ""))
        if meta:
            print(f"   {meta['frames']} frames in {(meta['t1_us'] - meta['t0_us']) / 1e6:.1f} s, pad {meta.get('state_armed')}, "
                  f"{meta.get('late_frames')} late, longest gap {meta.get('max_gap_us')} us")
        stats = subprocess.run([tool, "stats", path], capture_output=True, text=True, check=True).stdout.splitlines()
        still = subprocess.run([tool, "still", path, str(args.dmax)], capture_output=True, text=True,
                               check=True).stdout.splitlines()
        for k, (s, st) in enumerate(zip(stats, still), start=1):
            f = dict(zip(s.split()[1::2], s.split()[2::2]))
            rest = meta.get("keys", {}).get(str(k), {}).get("rest")
            where = f", mean {float(f['mean']) - rest:+.1f} from its calibrated rest" if rest is not None else ""
            print(f"K{k}: sd {f['sd']}, peak to peak {f['p2p']} ({f['min']}..{f['max']}), "
                  f"largest step {f['step']}{where}")
            counts = [int(x) for x in st.split()[1:1 + args.dmax]]
            clean = int(st.split()[-1])
            shown = " ".join(f"{d}:{c}" for d, c in enumerate(counts, start=1) if c)
            print(f"    events by sensitivity (counts:events): {shown or 'none'}")
            print(f"    no event from {clean} counts up" if clean else
                  f"    events at every sensitivity up to {args.dmax} counts")
    return 0


def reversals(args):
    with open(args.log, "r", errors="replace") as f:
        lines = f.read().splitlines()
    starts = [i for i, l in enumerate(lines) if "debug log started" in l]
    if starts:
        lines = lines[starts[-1]:]
    reports = []  # (ms, frames, {key: [events]})
    cur = None
    for line in lines:
        m = LINE.match(line)
        if not m or m.group(2) != "he.zz":
            continue
        ms, w = int(m.group(3)), m.group(4).split()
        if w[0] == "fr":
            cur = (ms, int(w[1]), {})
            reports.append(cur)
        elif cur is not None:
            key, at = int(w[0][1:]), int(w[1][1:])
            ev = cur[2].setdefault(key, [0] * len(ZZ_D))
            for i, x in enumerate(w[2:]):
                ev[at + i] = int(x, 16)
    reports = [r for r in reports if len(r[2]) == 3]
    if args.start is not None:
        reports = [r for r in reports if r[0] >= args.start * 60000]
    if args.end is not None:
        reports = [r for r in reports if r[0] <= args.end * 60000]
    if len(reports) < 2:
        sys.exit("Fewer than two he.zz reports in that stretch (one is logged a minute).")
    first, last = reports[0], reports[-1]
    frames = last[1] - first[1]
    print(f"{args.log}: newest boot, minute {first[0] / 60000:.1f} to {last[0] / 60000:.1f}, {frames} frames "
          f"({frames / 20000 / 60:.1f} min of readings)")
    print("Presses and releases the readings alone would make, by rapid trigger sensitivity in counts:")
    print("counts " + " ".join(f"{d:>7}" for d in ZZ_D))
    for key in (1, 2, 3):
        diff = [b - a for a, b in zip(first[2][key], last[2][key])]
        print(f"K{key}     " + " ".join(f"{c:>7}" for c in diff))
        clean = next((ZZ_D[i] for i in range(len(ZZ_D)) if not any(diff[i:])), None)
        print(f"       no event from {clean} counts up" if clean else "       events at every sensitivity counted")
    return 0


def replay(args):
    return subprocess.run([build_replay()] + args.args[:1] + [args.file] + args.args[1:]).returncode


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("capture")
    c.add_argument("name")
    c.add_argument("--out", default=".")
    c.add_argument("--note", default="")
    c.add_argument("--log", default=DEFAULT_LOG)
    c.add_argument("--opadctl", default="opadctl")
    c.add_argument("--timeout", type=int, default=600)
    c.add_argument("--force", action="store_true")
    c.set_defaults(fn=capture)
    e = sub.add_parser("session")
    e.add_argument("--out", default=".")
    e.add_argument("--only", action="append", help="only this capture (rest, tap-k1, ...); may be repeated")
    e.add_argument("--log", default=DEFAULT_LOG)
    e.add_argument("--opadctl", default="opadctl")
    e.add_argument("--timeout", type=int, default=600)
    e.set_defaults(fn=session)
    s = sub.add_parser("show")
    s.add_argument("files", nargs="+")
    s.add_argument("--dmax", type=int, default=48)
    s.set_defaults(fn=show)
    z = sub.add_parser("reversals")
    z.add_argument("--log", default=DEFAULT_LOG)
    z.add_argument("--from", dest="start", type=float, default=None, help="from this minute of the pad's uptime")
    z.add_argument("--to", dest="end", type=float, default=None, help="up to this minute of the pad's uptime")
    z.set_defaults(fn=reversals)
    p = sub.add_parser("replay")
    p.add_argument("file")
    p.add_argument("args", nargs=argparse.REMAINDER)
    p.set_defaults(fn=replay)
    args = ap.parse_args()
    return args.fn(args)


if __name__ == "__main__":
    sys.exit(main())
