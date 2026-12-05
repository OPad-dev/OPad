// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#include "lottie_player.h"
#include <new>
#include <string.h>
#include "LottieMCU.h"

struct lottie_player {
    LottieMCU mcu;
    uint16_t w, h;
    uint16_t *frame;
};

// LottieMCU hands over a strip of finished lines, always the full width
static void copy_strip(int16_t x, int16_t y, uint16_t w, uint16_t h, const uint16_t *px, void *user)
{
    lottie_player *p = static_cast<lottie_player *>(user);
    if (!p->frame || x != 0 || w != p->w || y < 0 || y + h > p->h) return;
    memcpy(p->frame + (size_t)y * p->w, px, (size_t)w * h * 2);
}

lottie_player_t *lottie_open(const uint8_t *data, uint16_t w, uint16_t h, const lottie_limits_t *limits)
{
    lottie_player *p = new (std::nothrow) lottie_player();
    if (!p) return nullptr;
    LottieMCU::Config cfg;
    if (limits) {
        if (limits->max_points) cfg.maxPoints = limits->max_points;
        if (limits->max_contours) cfg.maxContours = limits->max_contours;
        if (limits->max_items) cfg.maxItems = limits->max_items;
        if (limits->max_curve_points) cfg.maxCurvePoints = limits->max_curve_points;
        if (limits->max_path_verts) cfg.maxPathVerts = limits->max_path_verts;
        if (limits->max_crossings) cfg.maxCrossings = limits->max_crossings;
        if (limits->sub_samples) cfg.subSamples = limits->sub_samples;
        if (limits->internal_ram) cfg.usePSRAM = false;
    }
    p->w = w;
    p->h = h;
    if (!p->mcu.begin(data, w, h, cfg)) {
        delete p;
        return nullptr;
    }
    p->mcu.setFlush(copy_strip, p);
    return p;
}

void lottie_close(lottie_player_t *p)
{
    delete p;
}

bool lottie_render(lottie_player_t *p, float frame_no, uint16_t *frame, bool big_endian)
{
    p->frame = frame;
    p->mcu.setSwapBytes(big_endian);
    bool ok = p->mcu.renderFrame(frame_no);
    p->frame = nullptr;
    return ok;
}

float lottie_frame_rate(const lottie_player_t *p) { return p->mcu.frameRate(); }
float lottie_first_frame(const lottie_player_t *p) { return p->mcu.firstFrame(); }
float lottie_last_frame(const lottie_player_t *p) { return p->mcu.lastFrame(); }
uint32_t lottie_ram_used(const lottie_player_t *p) { return p->mcu.ramUsed(); }
uint32_t lottie_psram_used(const lottie_player_t *p) { return p->mcu.psramUsed(); }

void lottie_get_stats(const lottie_player_t *p, lottie_stats_t *out)
{
    const LottieMCU::Stats &s = p->mcu.stats();
    out->points = s.points;
    out->contours = s.contours;
    out->items = s.items;
    out->overflow = s.overflowPoints || s.overflowCurve || s.overflowVerts || s.overflowCross ||
                    s.overflowItems || s.overflowGradients || s.overflowImages;
}
