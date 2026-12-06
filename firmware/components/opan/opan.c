// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#include "opan.h"
#include <string.h>

bool opan_open(opan_t *a, const uint8_t *data, size_t size, bool big_endian)
{
    opan_header_t h;
    if (!a || !data || size < sizeof(h)) return false;
    memcpy(&h, data, sizeof(h));
    if (h.magic != OPAN_MAGIC || h.version != OPAN_VERSION || h.header_size < sizeof(opan_header_t) ||
        h.frame_size < sizeof(opan_frame_t) || h.file_size > size || h.width == 0 || h.height == 0 ||
        (uint32_t)h.width * h.height > OPAN_MAX_PIXELS || h.colours == 0 || h.colours > 256 ||
        h.frame_count == 0 || h.rank_k > OPAN_MAX_K || h.skip_k > OPAN_MAX_K || h.run_k > OPAN_MAX_K) {
        return false;
    }
    // This reader takes the entry size it knows; a longer one is a later version's
    if (h.frame_size != sizeof(opan_frame_t)) return false;
    uint64_t order = (uint64_t)h.header_size + (uint64_t)h.colours * 3;
    uint64_t table = order + 256 * 256;
    uint64_t first = table + (uint64_t)h.frame_count * sizeof(opan_frame_t);
    if (first > h.file_size) return false;

    memset(a, 0, sizeof(*a));
    a->data = data;
    a->order = data + order;
    a->frames = (const opan_frame_t *)(data + table);
    a->frame_count = h.frame_count;
    a->width = h.width;
    a->height = h.height;
    a->rank_k = h.rank_k;
    a->skip_k = h.skip_k;
    a->run_k = h.run_k;
    for (uint32_t i = 0; i < h.frame_count; i++) {
        opan_frame_t f;
        memcpy(&f, &a->frames[i], sizeof(f));
        if (f.offset < first || (uint64_t)f.offset + f.size > h.file_size) return false;
        if (f.flags & OPAN_FRAME_RAW) {
            if (f.size != (uint32_t)h.width * h.height) return false;
        } else if (i == 0) {
            return false;  // the first frame cannot build on another
        }
    }
    const uint8_t *pal = data + h.header_size;
    for (uint32_t i = 0; i < h.colours; i++) {
        uint16_t c = (uint16_t)(((pal[i * 3] & 0xF8) << 8) | ((pal[i * 3 + 1] & 0xFC) << 3) | (pal[i * 3 + 2] >> 3));
        a->palette[i] = big_endian ? (uint16_t)(c << 8 | c >> 8) : c;
    }
    return true;
}

// The frame's bits: `have` of them wait at the top of `window`. Past the end
// of the data it reads zeros, which no number is made of (take() fails).
typedef struct {
    const uint8_t *p, *end;
    uint32_t window;
    int have;
    int past;  // of them, zeros from past the end
} bits_t;

// At least 25 bits in the window
static void fill(bits_t *b)
{
    while (b->have <= 24) {
        if (b->p < b->end) {
            b->window |= (uint32_t)*b->p++ << (24 - b->have);
        } else {
            b->past += 8;
        }
        b->have += 8;
    }
}

// The longest run of zeros a number starts with: one of OPAN_MAX_PIXELS in
// order 0 has 20
#define MAX_ZEROS 20

// A number of order k, bit by bit; false when the bits are not one
static bool take(bits_t *b, unsigned k, uint32_t *v)
{
    fill(b);
    if (b->window >> (31 - MAX_ZEROS) == 0) return false;
    unsigned zeros = (unsigned)__builtin_clz(b->window);
    unsigned n = zeros + 1 + k;
    if (zeros + n > 25) {  // more than fill() promises: in two steps
        b->window <<= zeros;
        b->have -= (int)zeros;
        fill(b);
        zeros = 0;
    }
    *v = ((b->window << zeros) >> (32 - n)) - (1u << k);
    b->window <<= zeros + n;
    b->have -= (int)(zeros + n);
    return true;
}

// A number, through its table when it is short: nearly all are
#define NUMBER(b, table, k, v, on_bad)                                         \
    do {                                                                       \
        if ((b).have < 16) {                                                   \
            if ((b).end - (b).p >= 2) {                                        \
                (b).window |= ((uint32_t)(b).p[0] << 8 | (b).p[1]) << (16 - (b).have); \
                (b).p += 2;                                                    \
                (b).have += 16;                                                \
            } else {                                                           \
                fill(&(b));                                                    \
            }                                                                  \
        }                                                                      \
        uint32_t e_ = (table)[(b).window >> (32 - OPAN_PEEK)];                 \
        if (e_) {                                                              \
            (v) = e_ & 0xFFF;                                                  \
            (b).window <<= e_ >> 12;                                           \
            (b).have -= (int)(e_ >> 12);                                       \
        } else if (!take(&(b), (k), &(v))) {                                   \
            on_bad;                                                            \
        }                                                                      \
    } while (0)

void opan_prepare(const opan_t *a, opan_fast_t *fast, uint8_t *order_copy)
{
    const unsigned ks[3] = {a->rank_k, a->skip_k, a->run_k};
    for (int t = 0; t < 3; t++) {
        unsigned k = ks[t];
        for (uint32_t bits = 0; bits < 1u << OPAN_PEEK; bits++) {
            uint32_t top = bits << (32 - OPAN_PEEK);
            unsigned zeros = top ? (unsigned)__builtin_clz(top) : 32;
            unsigned n = zeros + 1 + k;
            fast->number[t][bits] =
                zeros + n > OPAN_PEEK ? 0 : (uint16_t)((zeros + n) << 12 | (((top << zeros) >> (32 - n)) - (1u << k)));
        }
    }
    for (int c = 0; c < 256; c++) memcpy(fast->near + c * OPAN_NEAR, a->order + c * 256, OPAN_NEAR);
    fast->order = a->order;
    if (order_copy) {
        memcpy(order_copy, a->order, OPAN_ORDER_SIZE);
        fast->order = order_copy;
    }
}

bool opan_decode(const opan_t *a, const opan_fast_t *fast, uint32_t i, uint8_t *canvas, uint16_t *first_row,
                 uint16_t *last_row)
{
    if (i >= a->frame_count) return false;
    opan_frame_t f;
    memcpy(&f, &a->frames[i], sizeof(f));
    const size_t total = (size_t)a->width * a->height;
    size_t at = 0, first = total, last = 0;  // pixels: the first and the last one written
    bool ok = true;
    if (f.flags & OPAN_FRAME_RAW) {
        memcpy(canvas, a->data + f.offset, total);  // opan_open checked its size
        first = 0;
        last = total - 1;
    } else {
        bits_t b = {.p = a->data + f.offset, .end = a->data + f.offset + f.size};
        const uint8_t *order = fast->order, *near = fast->near;
        const uint16_t *ranks = fast->number[0], *skips = fast->number[1], *runs = fast->number[2];
        const unsigned rank_k = a->rank_k, skip_k = a->skip_k, run_k = a->run_k;
        while (at < total) {
            uint32_t skip, run;
            NUMBER(b, skips, skip_k, skip, goto bad);
            if (skip > total - at) goto bad;
            at += skip;
            if (at == total) break;
            NUMBER(b, runs, run_k, run, goto bad);
            if (run >= total - at) goto bad;
            uint8_t *out = canvas + at, *stop = out + run + 1;
            if (at < first) first = at;
            at += run + 1;
            last = at - 1;
            do {
                uint32_t rank;
                NUMBER(b, ranks, rank_k, rank, goto bad);
                if (rank < OPAN_NEAR) {
                    *out = near[(size_t)*out * OPAN_NEAR + rank];
                } else if (rank < 256) {
                    *out = order[(size_t)*out << 8 | rank];
                } else {
                    goto bad;
                }
            } while (++out < stop);
        }
        // A number may have ended on the zeros from past the end
        if (b.have < b.past) ok = false;
        if (0) {
        bad:
            ok = false;
        }
    }
    if (first_row) *first_row = (uint16_t)(first / a->width);
    if (last_row) *last_row = first < total ? (uint16_t)(last / a->width) : 0;
    if (first_row && first == total) *first_row = 1;  // nothing written: first > last
    return ok;
}

void opan_colours(const opan_t *a, const uint8_t *canvas, uint16_t *out, size_t n)
{
    const uint16_t *pal = a->palette;
    for (size_t k = 0; k < n; k++) out[k] = pal[canvas[k]];
}
