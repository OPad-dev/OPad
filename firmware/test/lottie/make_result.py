#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
# SPDX-License-Identifier: GPL-3.0-or-later
"""Writes result.json: a Lottie animation written as code, the kind LottieMCU
is made for (shapes, strokes, a gradient, trim paths, eased keyframes). It is
the Lottie test's reference next to the traced GIF: 320x240, 3 s at 30 fps.

    python3 make_result.py result.json
"""
import json
import math
import sys

W, H, FPS, OP = 320, 240, 30, 90
CX, CY = W / 2, H / 2

EASE_OUT = ({"x": [0.16], "y": [1.0]}, {"x": [0.3], "y": [0.0]})    # (in, out): fast start, soft landing
EASE_IN_OUT = ({"x": [0.58], "y": [1.0]}, {"x": [0.42], "y": [0.0]})
LINEAR = ({"x": [1.0], "y": [1.0]}, {"x": [0.0], "y": [0.0]})


def rgb(hex_):
    return [int(hex_[i:i + 2], 16) / 255 for i in (0, 2, 4)]


def fixed(v):
    return {"a": 0, "k": v}


def keys(points, ease=EASE_OUT):
    """points: [(frame, value)], value a list. The last key only holds its value."""
    out = []
    for i, (t, v) in enumerate(points):
        k = {"t": t, "s": list(v)}
        if i + 1 < len(points):
            k["i"], k["o"] = ease
        out.append(k)
    return {"a": 1, "k": out}


def transform(p=(0, 0), s=fixed([100, 100]), r=fixed(0), o=fixed(100)):
    return {"ty": "tr", "p": p if isinstance(p, dict) else fixed(list(p)), "a": fixed([0, 0]),
            "s": s, "r": r, "o": o, "sk": fixed(0), "sa": fixed(0)}


def group(items, **tr):
    return {"ty": "gr", "it": items + [transform(**tr)]}


def fill(hex_, opacity=100):
    return {"ty": "fl", "c": fixed(rgb(hex_) + [1]), "o": fixed(opacity), "r": 1}


def stroke(hex_, width, opacity=fixed(100)):
    return {"ty": "st", "c": fixed(rgb(hex_) + [1]), "o": opacity, "w": fixed(width), "lc": 2, "lj": 2}


def ellipse(d):
    return {"ty": "el", "d": 1, "p": fixed([0, 0]), "s": fixed([d, d])}


def layer(ind, shapes):
    return {"ddd": 0, "ind": ind, "ty": 4, "sr": 1, "ao": 0, "ip": 0, "op": OP, "st": 0, "bm": 0,
            "ks": {"o": fixed(100), "r": fixed(0), "p": fixed([CX, CY, 0]), "a": fixed([0, 0, 0]),
                   "s": fixed([100, 100, 100])},
            "shapes": shapes}


def background():
    rect = {"ty": "rc", "d": 1, "p": fixed([0, 0]), "s": fixed([W, H]), "r": fixed(0)}
    return group([rect, fill("14141E")])


def glow():
    """A radial gradient disc that breathes."""
    inner, outer = rgb("8B5CF6"), rgb("14141E")
    grad = {"ty": "gf", "o": fixed(100), "r": 1, "t": 2, "s": fixed([0, 0]), "e": fixed([110, 0]),
            "g": {"p": 3, "k": fixed([0, *inner, 0.55, *rgb("3B2A6B"), 1, *outer])}}
    scale = keys([(0, [80, 80]), (45, [108, 108]), (OP, [80, 80])], EASE_IN_OUT)
    return group([ellipse(220), grad], s=scale)


def ring(start, hex_):
    """Expands and fades, starting at frame start and again every OP frames."""
    scale = keys([(start, [20, 20]), (start + 40, [165, 165])])
    # invisible before its start and after its 40 frames
    opacity = keys([(0, [0]), (start - 1, [0]), (start, [100]), (start + 40, [0])], EASE_IN_OUT)
    return group([ellipse(120), stroke(hex_, 5, opacity)], s=scale)


def arc(d, width, hex_, turns, offset):
    """A third of a circle that keeps going round: trim paths with a moving offset."""
    trim = {"ty": "tm", "s": fixed(0), "e": fixed(33), "o": keys([(0, [offset]), (OP, [offset + 360 * turns])], LINEAR),
            "m": 1}
    return group([ellipse(d), trim, stroke(hex_, width)])


def star():
    """Pops in with an overshoot, then turns slowly."""
    shape = {"ty": "sr", "sy": 1, "d": 1, "pt": fixed(5), "p": fixed([0, 0]), "r": fixed(0),
             "ir": fixed(17), "is": fixed(0), "or": fixed(40), "os": fixed(0)}
    scale = keys([(0, [0, 0]), (14, [128, 128]), (22, [94, 94]), (30, [100, 100]), (80, [100, 100]), (OP, [0, 0])],
                 EASE_IN_OUT)
    turn = keys([(0, [-30]), (OP, [42])], LINEAR)
    return group([shape, fill("F5F3FF"), stroke("C4B5FD", 3)], s=scale, r=turn)


def particles(n=10):
    out = []
    for i in range(n):
        a = 2 * math.pi * i / n + 0.3
        far = 105 + 18 * (i % 3)
        start = 6 + (i * 5) % 14
        pos = keys([(start, [0, 0]), (start + 38, [far * math.cos(a), far * math.sin(a)])])
        opacity = keys([(start, [0]), (start + 6, [100]), (start + 38, [0])], EASE_IN_OUT)
        out.append(group([ellipse(7 + 2 * (i % 3)), fill("F0ABFC" if i % 2 else "A78BFA")], p=pos, o=opacity))
    return out


def main(path):
    # Within a layer the first shape is on top
    shapes = [star(), *particles(), arc(150, 6, "C084FC", 1, 0), arc(176, 3, "7C3AED", -1, 120),
              ring(8, "E9D5FF"), ring(24, "A78BFA"), glow(), background()]
    anim = {"v": "5.7.4", "fr": FPS, "ip": 0, "op": OP, "w": W, "h": H, "ddd": 0, "assets": [],
            "layers": [layer(1, shapes)]}
    with open(path, "w") as f:
        json.dump(anim, f, separators=(",", ":"))


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "result.json")
