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
        h.colours == 0 || h.colours > 256 || h.frame_count == 0) {
        return false;
    }
    // This reader takes the entry size it knows; a longer one is a later version's
    if (h.frame_size != sizeof(opan_frame_t)) return false;
    uint64_t table = (uint64_t)h.header_size + (uint64_t)h.colours * 3;
    uint64_t first = table + (uint64_t)h.frame_count * sizeof(opan_frame_t);
    if (first > h.file_size) return false;

    memset(a, 0, sizeof(*a));
    a->data = data;
    a->frames = (const opan_frame_t *)(data + table);
    a->frame_count = h.frame_count;
    a->width = h.width;
    a->height = h.height;
    for (uint32_t i = 0; i < h.frame_count; i++) {
        opan_frame_t f;
        memcpy(&f, &a->frames[i], sizeof(f));
        if (f.offset < first || (uint64_t)f.offset + f.size > h.file_size) return false;
    }
    const uint8_t *pal = data + h.header_size;
    for (uint32_t i = 0; i < h.colours; i++) {
        uint16_t c = (uint16_t)(((pal[i * 3] & 0xF8) << 8) | ((pal[i * 3 + 1] & 0xFC) << 3) | (pal[i * 3 + 2] >> 3));
        a->palette[i] = big_endian ? (uint16_t)(c << 8 | c >> 8) : c;
    }
    return true;
}

bool opan_decode(const opan_t *a, uint32_t i, uint16_t *canvas, uint16_t *first_row, uint16_t *last_row)
{
    if (i >= a->frame_count) return false;
    opan_frame_t f;
    memcpy(&f, &a->frames[i], sizeof(f));
    const uint8_t *p = a->data + f.offset, *end = p + f.size;
    const uint16_t *pal = a->palette;
    const size_t total = (size_t)a->width * a->height;
    size_t at = 0, first = total, last = 0;  // pixels: the first and the last one written
    bool ok = true;
    while (p < end) {
        uint8_t c = *p++;
        if (c & 0x80) {
            size_t n = (size_t)(c & 0x7F) + 1;
            if (n > (size_t)(end - p) || n > total - at) {
                ok = false;
                break;
            }
            uint16_t *out = canvas + at;
            for (size_t k = 0; k < n; k++) out[k] = pal[p[k]];
            if (at < first) first = at;
            p += n;
            at += n;
            last = at - 1;
        } else {
            size_t n = c;
            if (!c) {
                if (end - p < 2) {
                    ok = false;
                    break;
                }
                n = (size_t)p[0] | (size_t)p[1] << 8;
                p += 2;
            }
            if (n > total - at) {
                ok = false;
                break;
            }
            at += n;
        }
    }
    if (first_row) *first_row = (uint16_t)(first / a->width);
    if (last_row) *last_row = first < total ? (uint16_t)(last / a->width) : 0;
    if (first_row && first == total) *first_row = 1;  // nothing written: first > last
    return ok;
}
