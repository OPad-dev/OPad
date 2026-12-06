#!/usr/bin/env python3
"""Turn a GIF into an OPAN animation (firmware/components/opan/include/opan.h).

The GIF's palette and pixels are kept as they are: nothing is re-quantised.
Each frame stores the pixels whose colour on the panel differs from what the
screen shows. The panel is RGB565, so two palette colours that only differ in
the bits it drops are the same pixel there, and the result is still the GIF
exactly as the pad can show it. With --floor N a pixel is also left alone
while every colour channel is within N of the screen's (never drifting: the
difference is always taken against the screen, not against the frame before).

    python3 gif2opan.py in.gif out.opan [--floor N] [--check]
"""
import argparse
import struct
import sys

import numpy as np
from PIL import Image

MAGIC = 0x4E41504F  # "OPAN"
VERSION = 1
HEADER = struct.Struct("<IHHHHHHII8s")
FRAME = struct.Struct("<IIHH")
assert HEADER.size == 32 and FRAME.size == 12
# An unchanged stretch this short inside a run of changed pixels is stored
# with them: a "leave" and a new "pixels" command would take as many bytes
GAP = 2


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


def commands(src, mask):
    """The frame's commands, and the pixels they store: those of src where
    mask, and the short stretches between them."""
    flat = src.reshape(-1)
    m = mask.reshape(-1)
    # where the runs of changed pixels start and end
    edges = np.flatnonzero(np.diff(np.concatenate(([0], m.view(np.int8), [0]))))
    starts, ends = edges[0::2].tolist(), edges[1::2].tolist()
    stored = np.zeros(len(flat), dtype=bool)
    out = bytearray()
    at = 0
    k = 0
    while k < len(starts):
        s, e = starts[k], ends[k]
        while k + 1 < len(starts) and starts[k + 1] - e <= GAP:
            k += 1
            e = ends[k]
        k += 1
        stored[s:e] = True
        skip = s - at
        while skip > 0:
            if skip <= 127:
                out.append(skip)
                skip = 0
            else:
                step = min(skip, 0xFFFF)
                out += b"\x00" + struct.pack("<H", step)
                skip -= step
        run = flat[s:e].tobytes()
        for o in range(0, len(run), 128):
            chunk = run[o:o + 128]
            out.append(0x80 | (len(chunk) - 1))
            out += chunk
        at = e
    return bytes(out), stored.reshape(src.shape)


def decode(data, shown):
    """What opan_decode does, for --check."""
    flat = shown.reshape(-1)
    p = at = 0
    while p < len(data):
        c = data[p]
        p += 1
        if c & 0x80:
            n = (c & 0x7F) + 1
            flat[at:at + n] = np.frombuffer(data, np.uint8, n, p)
            p += n
            at += n
        elif c:
            at += c
        else:
            at += data[p] | data[p + 1] << 8
            p += 2
    assert at <= len(flat)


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
    pal16 = pal.astype(np.int16)
    # the colour the panel shows: 5 bits of red, 6 of green, 5 of blue
    pal565 = ((pal16[:, 0] >> 3) << 11) | ((pal16[:, 1] >> 2) << 5) | (pal16[:, 2] >> 3)
    shown = frames[0].copy()
    blobs = [commands(frames[0], np.ones((h, w), dtype=bool))[0]]
    stored = [w * h]
    worst = 0
    for src in frames[1:]:
        if a.floor:
            mask = np.abs(pal16[src] - pal16[shown]).max(axis=2) > a.floor
        else:
            mask = pal565[src] != pal565[shown]
        blob, kept = commands(src, mask)
        blobs.append(blob)
        stored.append(int(kept.sum()))
        shown = np.where(kept, src, shown)
        worst = max(worst, int(np.abs(pal16[src] - pal16[shown]).max()))

    table = HEADER.size + len(pal) * 3
    offset = table + FRAME.size * len(frames)
    entries = bytearray()
    for blob, delay in zip(blobs, delays):
        entries += FRAME.pack(offset, len(blob), delay, 0)
        offset += len(blob)
    out = HEADER.pack(MAGIC, VERSION, HEADER.size, w, h, len(pal), FRAME.size, len(frames), offset, b"\0" * 8)
    out += pal.tobytes() + bytes(entries) + b"".join(blobs)
    assert len(out) == offset
    open(a.out, "wb").write(out)

    if a.check:
        screen = np.zeros((h, w), dtype=np.uint8)
        for i, (blob, src) in enumerate(zip(blobs, frames)):
            decode(blob, screen)
            if a.floor:
                diff = int(np.abs(pal16[src] - pal16[screen]).max())
                if diff > a.floor:
                    sys.exit(f"frame {i}: a pixel is {diff} away from the GIF's, more than --floor")
            elif not np.array_equal(pal565[src], pal565[screen]):
                sys.exit(f"frame {i}: not the GIF's frame on the panel")
        print("  checked: every frame is the GIF's" + (f" within {a.floor}" if a.floor else " as the panel shows it, pixel for pixel"))

    sizes = [len(b) for b in blobs]
    print(f"{a.out}: {w}x{h}, {len(frames)} frames, {len(out) / 1024:.0f} KB "
          f"({sum(delays) / 1000:.1f} s, {len(frames) * 1000 / sum(delays):.1f} frames a second)")
    print(f"  pixels stored a frame after the first: avg {np.mean(stored[1:]) / (w * h) * 100:.0f}% of the picture, "
          f"most {max(stored[1:]) / (w * h) * 100:.0f}%; bytes: avg {np.mean(sizes[1:]) / 1024:.1f} KB, most {max(sizes[1:]) / 1024:.1f} KB")
    if a.floor:
        print(f"  the screen is never more than {worst} away from the GIF (a colour channel, 0-255)")


if __name__ == "__main__":
    main()
