#!/usr/bin/env python3
"""Turn a GIF into an OPAN animation (firmware/components/opan/include/opan.h).

The GIF's palette and pixels are kept as they are: nothing is re-quantised.
Each frame stores the pixels whose colour on the panel differs from what the
screen shows. The panel is RGB565, so two palette colours that only differ in
the bits it drops are the same pixel there, and the result is still the GIF
exactly as the pad can show it. With --floor N a pixel is also left alone
while every colour channel is within N of the screen's (never drifting: the
difference is always taken against the screen, not against the frame before).

A stored pixel is written as how likely its colour is after the colour it
replaces (0: the likeliest), in a code that is short for small numbers; the
table of which colour that is goes in the file. That is what makes the file
smaller than the pixels it stores, with nothing lost.

    python3 gif2opan.py in.gif out.opan [--floor N] [--check]
"""
import argparse
import struct
import sys

import numpy as np
from PIL import Image

MAGIC = 0x4E41504F  # "OPAN"
VERSION = 2
HEADER = struct.Struct("<IHHHHHHIIBBB5s")
FRAME = struct.Struct("<IIHH")
assert HEADER.size == 32 and FRAME.size == 12
FRAME_RAW = 1  # the frame's data is the whole picture, a byte a pixel
MAX_K = 3
MAX_PIXELS = 1 << 20
# An unchanged stretch this short inside a run of changed pixels may be stored
# with them: main() tries each and keeps the smallest file
GAPS = (0, 1, 2)


def read_gif(path):
    """Composed frames as palette indices, the palette (n x 3), the delays (ms)."""
    data = open(path, "rb").read()
    if data[:6] not in (b"GIF87a", b"GIF89a"):
        sys.exit(f"{path}: not a GIF")
    w, h, flags = struct.unpack_from("<HHB", data, 6)
    if not flags & 0x80:
        sys.exit(f"{path}: no global palette")
    ncol = 1 << ((flags & 7) + 1)
    pal = np.frombuffer(data, np.uint8, ncol * 3, 13).reshape(ncol, 3)
    lut = {}
    for i in range(ncol - 1, -1, -1):  # the first of two equal colours wins
        lut[(int(pal[i, 0]) << 16) | (int(pal[i, 1]) << 8) | int(pal[i, 2])] = i
    keys = np.array(sorted(lut), dtype=np.int64)
    vals = np.array([lut[k] for k in sorted(lut)], dtype=np.uint8)
    im = Image.open(path)
    frames, delays = [], []
    for i in range(im.n_frames):
        im.seek(i)
        rgb = np.asarray(im.convert("RGB"), dtype=np.int64)
        key = (rgb[..., 0] << 16) | (rgb[..., 1] << 8) | rgb[..., 2]
        pos = np.minimum(np.searchsorted(keys, key), len(keys) - 1)
        if not np.array_equal(keys[pos], key):
            sys.exit(f"{path}: frame {i} has colours outside the global palette (a palette of its own?)")
        frames.append(vals[pos])
        delays.append(int(im.info.get("duration", 100)) or 100)
    return w, h, pal, frames, delays


def runs_of(mask, gap):
    """Where the runs of stored pixels start and end (pixel numbers, row by
    row): the runs of mask, joined across unchanged stretches of up to gap."""
    m = mask.reshape(-1)
    edges = np.flatnonzero(np.diff(np.concatenate(([0], m.view(np.int8), [0]))))
    starts, ends = edges[0::2], edges[1::2]
    if len(starts) > 1 and gap:
        apart = starts[1:] - ends[:-1] > gap
        starts = np.concatenate((starts[:1], starts[1:][apart]))
        ends = np.concatenate((ends[:-1][apart], ends[-1:]))
    return starts, ends


def code_bits(v, k):
    """How many bits the code of order k takes for each of v."""
    x = v.astype(np.int64) + (1 << k)
    return 2 * np.floor(np.log2(x)).astype(np.int64) + 1 - k


def pack(values, ks):
    """The bits of each value's code (order ks[i]), most significant first:
    the value plus 2^k in binary, after one zero for each of its bits past
    the first k + 1."""
    x = values.astype(np.int64) + (np.int64(1) << ks)
    length = np.floor(np.log2(x)).astype(np.int64) + 1
    total = 2 * length - 1 - ks
    start = np.concatenate(([0], np.cumsum(total)[:-1]))
    j = np.arange(int(total.sum())) - np.repeat(start, total)
    shift = np.repeat(total, total) - 1 - j
    bits = (np.repeat(x, total) >> np.minimum(shift, 62)) & 1
    bits[shift > 62] = 0
    return np.packbits(bits.astype(np.uint8)).tobytes()


class Clip:
    """The frames of a GIF as OPAN stores them, for one gap."""

    def __init__(self, w, h, pal, frames, floor, gap):
        self.w, self.h, self.n = w, h, w * h
        pal16 = pal.astype(np.int16)
        pal565 = ((pal16[:, 0] >> 3) << 11) | ((pal16[:, 1] >> 2) << 5) | (pal16[:, 2] >> 3)
        shown = frames[0].copy()
        self.screens = [shown]
        self.frames = []  # after the first: (starts, ends, the colour each stored pixel replaces, its colour)
        self.worst = 0
        for src in frames[1:]:
            if floor:
                mask = np.abs(pal16[src] - pal16[shown]).max(axis=2) > floor
            else:
                mask = pal565[src] != pal565[shown]
            starts, ends = runs_of(mask, gap)
            lengths = ends - starts
            # the pixel numbers of every stored pixel, in order
            at = np.repeat(starts - np.concatenate(([0], np.cumsum(lengths)[:-1])), lengths) + np.arange(int(lengths.sum()))
            old = shown.reshape(-1)[at]
            new = src.reshape(-1)[at]
            shown = shown.copy()
            shown.reshape(-1)[at] = new
            self.screens.append(shown)
            self.frames.append((starts, ends, old, new))
            self.worst = max(self.worst, int(np.abs(pal16[src] - pal16[shown]).max()))
        # how often each colour follows each colour: the likeliest first
        count = np.zeros((256, 256), dtype=np.int64)
        for _, _, old, new in self.frames:
            np.add.at(count, (old, new), 1)
        self.order = np.argsort(-count, axis=1, kind="stable").astype(np.uint8)
        self.rank = np.empty((256, 256), dtype=np.int64)
        np.put_along_axis(self.rank, self.order.astype(np.int64), np.arange(256)[None, :].repeat(256, 0), axis=1)
        # the symbols of each frame: skips, run lengths less one, ranks
        self.symbols = []
        for starts, ends, old, new in self.frames:
            skips = starts - np.concatenate(([0], ends[:-1]))
            tail = self.n - (int(ends[-1]) if len(ends) else 0)
            self.symbols.append((skips, ends - starts - 1, self.rank[old, new], tail))
        best = None
        # the order of each code: the three add up apart, so each is picked alone
        ks = []
        for which in range(3):
            def cost(k):
                total = 0
                for skips, runs, ranks, tail in self.symbols:
                    v = (ranks, np.concatenate((skips, [tail] if tail else [])), runs)[which]
                    total += int(code_bits(v, k).sum())
                return total
            ks.append(min(range(MAX_K + 1), key=cost))
        self.ks = tuple(ks)
        self.size = self.n + sum(self.frame_bytes(i, self.ks) for i in range(len(self.symbols)))

    def frame_bits(self, i, ks):
        skips, runs, ranks, tail = self.symbols[i]
        bits = int(code_bits(ranks, ks[0]).sum() + code_bits(skips, ks[1]).sum() + code_bits(runs, ks[2]).sum())
        if tail:
            bits += int(code_bits(np.array([tail]), ks[1])[0])
        return bits

    def frame_bytes(self, i, ks):
        return min((self.frame_bits(i, ks) + 7) // 8, self.n)

    def blobs(self):
        """Each frame's data and flags."""
        out = [(self.screens[0].tobytes(), FRAME_RAW)]
        rk, sk, uk = self.ks
        for i, (skips, runs, ranks, tail) in enumerate(self.symbols):
            if (self.frame_bits(i, self.ks) + 7) // 8 >= self.n:
                out.append((self.screens[i + 1].tobytes(), FRAME_RAW))
                continue
            lengths = runs + 1
            r = len(skips)
            count = 2 * r + len(ranks) + (1 if tail else 0)
            values = np.zeros(count, dtype=np.int64)
            ks = np.full(count, rk, dtype=np.int64)
            before = np.concatenate(([0], np.cumsum(lengths)[:-1])) + 2 * np.arange(r)  # symbols ahead of each run's skip
            values[before] = skips
            ks[before] = sk
            values[before + 1] = runs
            ks[before + 1] = uk
            pixel = np.repeat(2 * (np.arange(r) + 1), lengths) + np.arange(len(ranks))
            values[pixel] = ranks
            if tail:
                values[-1] = tail
                ks[-1] = sk
            out.append((pack(values, ks), 0))
        return out


def decode(data, flags, screen, order, ks):
    """What opan_decode does, for --check."""
    flat = screen.reshape(-1)
    if flags & FRAME_RAW:
        flat[:] = np.frombuffer(data, np.uint8)
        return
    bits = bin(int.from_bytes(data, "big") | 1 << (len(data) * 8))[3:]
    rk, sk, uk = ks
    pos = at = 0

    def read(k):
        nonlocal pos
        one = bits.index("1", pos)
        n = one - pos + 1 + k
        v = int(bits[one:one + n], 2) - (1 << k)
        pos = one + n
        return v

    rows = order.tolist()
    px = flat.tolist()
    while at < len(px):
        at += read(sk)
        if at >= len(px):
            break
        for _ in range(read(uk) + 1):
            px[at] = rows[px[at]][read(rk)]
            at += 1
    assert at == len(px) and pos <= len(bits)
    flat[:] = px


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("src")
    ap.add_argument("out")
    ap.add_argument("--floor", type=int, default=0,
                    help="leave a pixel alone while every colour channel is within this of the screen's "
                         "(default 0: every pixel the panel shows differently is stored)")
    ap.add_argument("--check", action="store_true", help="decode the result and compare it with the GIF")
    a = ap.parse_args()

    w, h, pal, frames, delays = read_gif(a.src)
    if w * h > MAX_PIXELS:
        sys.exit(f"{a.src}: {w}x{h} is more than OPAN holds ({MAX_PIXELS} pixels)")
    clip = min((Clip(w, h, pal, frames, a.floor, gap) for gap in GAPS), key=lambda c: c.size)
    blobs = clip.blobs()

    table = HEADER.size + len(pal) * 3 + 256 * 256
    offset = table + FRAME.size * len(frames)
    entries = bytearray()
    for (blob, flags), delay in zip(blobs, delays):
        entries += FRAME.pack(offset, len(blob), min(delay, 0xFFFF), flags)
        offset += len(blob)
    out = HEADER.pack(MAGIC, VERSION, HEADER.size, w, h, len(pal), FRAME.size, len(frames), offset, *clip.ks, b"\0" * 5)
    out += pal.tobytes() + clip.order.tobytes() + bytes(entries) + b"".join(b for b, _ in blobs)
    assert len(out) == offset
    open(a.out, "wb").write(out)

    if a.check:
        pal16 = pal.astype(np.int16)
        pal565 = ((pal16[:, 0] >> 3) << 11) | ((pal16[:, 1] >> 2) << 5) | (pal16[:, 2] >> 3)
        screen = np.zeros((h, w), dtype=np.uint8)
        for i, ((blob, flags), src) in enumerate(zip(blobs, frames)):
            decode(blob, flags, screen, clip.order, clip.ks)
            if a.floor:
                diff = int(np.abs(pal16[src] - pal16[screen]).max())
                if diff > a.floor:
                    sys.exit(f"frame {i}: a pixel is {diff} away from the GIF's, more than --floor")
            elif not np.array_equal(pal565[src], pal565[screen]):
                sys.exit(f"frame {i}: not the GIF's frame on the panel")
        print("  checked: every frame is the GIF's" + (f" within {a.floor}" if a.floor else " as the panel shows it, pixel for pixel"))

    sizes = [len(b) for b, _ in blobs]
    stored = [len(new) for _, _, _, new in clip.frames]
    print(f"{a.out}: {w}x{h}, {len(frames)} frames, {len(out) / 1024:.0f} KB "
          f"({sum(delays) / 1000:.1f} s, {len(frames) * 1000 / sum(delays):.1f} frames a second)")
    if stored:
        print(f"  pixels stored a frame after the first: avg {np.mean(stored) / (w * h) * 100:.0f}% of the picture, "
              f"most {max(stored) / (w * h) * 100:.0f}%; bytes: avg {np.mean(sizes[1:]) / 1024:.1f} KB, most {max(sizes[1:]) / 1024:.1f} KB; "
              f"{sum(stored) * 8 and (sum(sizes[1:]) * 8 / sum(stored)):.1f} bits a stored pixel")
    if a.floor:
        print(f"  the screen is never more than {clip.worst} away from the GIF (a colour channel, 0-255)")


if __name__ == "__main__":
    main()
