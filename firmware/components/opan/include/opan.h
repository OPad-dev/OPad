// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
// OPAN, an animation the pad can decode in a few milliseconds a frame: a
// palette of up to 256 colours, and for each frame only the pixels that
// change, stored as they are. There is no entropy coding: decoding a frame is
// a table lookup for every pixel it stores and nothing for the others, so the
// worst frame (the whole picture) costs the same whatever it shows.
// test/anim/gif2opan.py writes it from a GIF; this file and that script
// change together.
//
// Layout, little-endian:
//   opan_header_t                 at 0
//   uint8_t palette[colours][3]   red, green, blue
//   opan_frame_t                  frame_count of them
//   frame data                    each at its frame's offset (from the start)
// A frame's data is a run of commands that walk the picture row by row from
// its top left pixel:
//   0x01-0x7F        leave that many pixels as they are
//   0x00 lo hi       leave lo | hi << 8 pixels as they are
//   0x80-0xFF n...   the next (command & 0x7F) + 1 bytes are that many pixels,
//                    each an index into the palette
// The pixels after the last command stay as they are. The first frame stores
// every pixel, so playing it again after the last one starts the loop.
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define OPAN_MAGIC 0x4E41504Fu  // "OPAN"
#define OPAN_VERSION 1

typedef struct __attribute__((packed)) {
    uint32_t magic;
    uint16_t version;
    uint16_t header_size;  // sizeof(opan_header_t) when written
    uint16_t width;
    uint16_t height;
    uint16_t colours;      // 1..256
    uint16_t frame_size;   // sizeof(opan_frame_t) when written
    uint32_t frame_count;
    uint32_t file_size;
    uint8_t reserved[8];
} opan_header_t;

typedef struct __attribute__((packed)) {
    uint32_t offset;    // from the start of the file
    uint32_t size;
    uint16_t delay_ms;  // how long the frame stays up
    uint16_t reserved;
} opan_frame_t;

_Static_assert(sizeof(opan_header_t) == 32, "OPAN header is 32 bytes");
_Static_assert(sizeof(opan_frame_t) == 12, "OPAN frame entry is 12 bytes");

typedef struct {
    const uint8_t *data;  // borrowed
    const opan_frame_t *frames;
    uint32_t frame_count;
    uint16_t width, height;
    uint16_t palette[256];  // RGB565, in the byte order asked for
} opan_t;

/**
 * Check the header and the frame table of an OPAN file (every frame inside
 * the file; the commands are checked as they are decoded) and prepare its
 * palette: RGB565, big-endian when big_endian (as an SPI panel takes it).
 * data stays borrowed (a mapped flash region is fine). False when it is not
 * an OPAN file this code reads.
 */
bool opan_open(opan_t *a, const uint8_t *data, size_t size, bool big_endian);

/**
 * Draw frame i over canvas (width x height RGB565 pixels holding the frame
 * before it; anything for frame 0). first_row/last_row (may be NULL) get the
 * rows it touched, first > last when none. False when the frame's commands
 * run past the picture or its data: the canvas then holds part of it.
 */
bool opan_decode(const opan_t *a, uint32_t i, uint16_t *canvas, uint16_t *first_row, uint16_t *last_row);

#ifdef __cplusplus
}
#endif
