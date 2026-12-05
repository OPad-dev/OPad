# LottieForge keeps only the sampled frames' own durations, so a GIF sampled to
# N frames plays N/90 of its length. Spread the frame layers over the source's
# real length instead: usage retime.py in.json out.json total_frames
import json, sys
src, dst, total = sys.argv[1], sys.argv[2], int(sys.argv[3])
a = json.load(open(src))
frames = sorted((l for l in a["layers"] if l["op"] < a["op"] or l["ip"] > 0), key=lambda l: l["ip"])
static = [l for l in a["layers"] if l not in frames]
n = len(frames)
for i, l in enumerate(frames):
    l["ip"] = round(i * total / n)
    l["op"] = round((i + 1) * total / n)
for l in static:
    l["ip"], l["op"] = 0, total
a["op"] = total
json.dump(a, open(dst, "w"), separators=(",", ":"))
print(f"{n} frame layers, {len(static)} static, {total} frames at {a['fr']} fps")
