// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#include "gif_player.h"
#include <new>
#include "AnimatedGIF.h"
#include "esp_heap_caps.h"

struct gif_player {
    AnimatedGIF gif;   // its state, 24 KB
    uint8_t *canvas;   // w x h 8-bit pixels, then w x h RGB565: AnimatedGIF's "cooked" frame buffer
    uint8_t *turbo;
    uint16_t w, h;
    uint32_t internal_used, psram_used;
};

gif_player_t *gif_open(const uint8_t *data, size_t size, bool turbo, bool internal_state)
{
    const uint32_t psram = MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT;
    void *mem = heap_caps_malloc(sizeof(gif_player), internal_state ? MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT : psram);
    if (!mem) return nullptr;
    gif_player *p = new (mem) gif_player();
    (internal_state ? p->internal_used : p->psram_used) += sizeof(gif_player);

    p->gif.begin(GIF_PALETTE_RGB565_BE);
    // AnimatedGIF only reads the data, through memcpy
    if (!p->gif.open(const_cast<uint8_t *>(data), (int)size, nullptr)) {
        gif_close(p);
        return nullptr;
    }
    p->w = (uint16_t)p->gif.getCanvasWidth();
    p->h = (uint16_t)p->gif.getCanvasHeight();
    const size_t px = (size_t)p->w * p->h;
    p->canvas = static_cast<uint8_t *>(heap_caps_calloc(1, px * 3, psram));
    if (turbo) p->turbo = static_cast<uint8_t *>(heap_caps_malloc(TURBO_BUFFER_SIZE + px, psram));
    if (!px || !p->canvas || (turbo && !p->turbo)) {
        gif_close(p);
        return nullptr;
    }
    p->psram_used += px * 3 + (turbo ? TURBO_BUFFER_SIZE + px : 0);
    p->gif.setFrameBuf(p->canvas);
    p->gif.setDrawType(GIF_DRAW_COOKED);
    if (turbo) p->gif.setTurboBuf(p->turbo);
    return p;
}

void gif_close(gif_player_t *p)
{
    if (!p) return;
    p->gif.close();
    heap_caps_free(p->canvas);
    heap_caps_free(p->turbo);
    p->~gif_player();
    heap_caps_free(p);
}

uint16_t gif_width(const gif_player_t *p) { return p->w; }
uint16_t gif_height(const gif_player_t *p) { return p->h; }

int gif_next(gif_player_t *p, int *delay_ms)
{
    int rc = p->gif.playFrame(false, delay_ms, nullptr);
    if (rc == 0 && p->gif.getLastError() == GIF_EMPTY_FRAME) {
        // Only data that is not a frame was left: this call is the first frame again
        p->gif.reset();
        rc = p->gif.playFrame(false, delay_ms, nullptr);
        if (rc == 0 && p->gif.getLastError() != GIF_SUCCESS) return -1;
    }
    if (rc < 0) return -1;
    if (rc == 0) p->gif.reset();
    return rc;
}

const uint16_t *gif_frame(const gif_player_t *p)
{
    return reinterpret_cast<const uint16_t *>(p->canvas + (size_t)p->w * p->h);
}

uint32_t gif_internal_used(const gif_player_t *p) { return p->internal_used; }
uint32_t gif_psram_used(const gif_player_t *p) { return p->psram_used; }
