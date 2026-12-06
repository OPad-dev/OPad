// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
// OPAN, an animation the pad can decode in a few milliseconds a frame: a
// palette of up to 256 colours, and for each frame only the pixels that
// change. The picture is kept as palette indices, a byte a pixel. A stored
// pixel is written as how likely its colour is after the colour it replaces
// (0: the likeliest; the file carries that order for every colour), in a
// code that is short for small numbers, so decoding one is a few shifts and
// a table lookup, and nothing for the pixels that stay.
// scripts/gif2opan.py writes it from a GIF; this file and that script
// change together.
//
// Layout, little-endian:
//   opan_header_t                 at 0
//   uint8_t palette[colours][3]   red, green, blue
//   uint8_t order[256][256]       order[c]: the colours, the likeliest to
//                                 replace colour c first
//   opan_frame_t                  frame_count of them
//   frame data                    each at its frame's offset (from the start)
// A frame with OPAN_FRAME_RAW is the whole picture, a byte a pixel; the first
// frame is one, so playing it again after the last starts the loop. Any
// other frame is a string of bits, the most significant bit of each byte
// first, that walks the picture row by row from its top left pixel:
//   a number (order skip_k)      leave that many pixels as they are; the
//                                frame ends when that reaches the last pixel
//   a number (order run_k)       that many pixels plus one follow
//   a number (order rank_k) each a pixel: order[the colour it has][number]
// and so on, until the last pixel is reached. A number v in order k is
// v + 2^k in binary, after one 0 bit for each of its bits past the first
// k + 1 (order 0: 1, 010, 011, 00100, ...).
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define OPAN_MAGIC 0x4E41504Fu  // "OPAN"
#define OPAN_VERSION 2
#define OPAN_MAX_K 3
#define OPAN_MAX_PIXELS (1u << 20)
#define OPAN_FRAME_RAW 1u

typedef struct __attribute__((packed)) {
    uint32_t magic;
    uint16_t version;
    uint16_t header_size;  // sizeof(opan_header_t) when written
    uint16_t width;
    uint16_t height;       // width x height: OPAN_MAX_PIXELS at most
    uint16_t colours;      // 1..256
    uint16_t frame_size;   // sizeof(opan_frame_t) when written
    uint32_t frame_count;
    uint32_t file_size;
    uint8_t rank_k;        // the order of each kind of number, 0..OPAN_MAX_K
    uint8_t skip_k;
    uint8_t run_k;
    uint8_t reserved[5];
} opan_header_t;

typedef struct __attribute__((packed)) {
    uint32_t offset;    // from the start of the file
    uint32_t size;
    uint16_t delay_ms;  // how long the frame stays up
    uint16_t flags;     // OPAN_FRAME_*
} opan_frame_t;

_Static_assert(sizeof(opan_header_t) == 32, "OPAN header is 32 bytes");
_Static_assert(sizeof(opan_frame_t) == 12, "OPAN frame entry is 12 bytes");

typedef struct {
    const uint8_t *data;   // borrowed
    const uint8_t *order;  // 256 x 256
    const opan_frame_t *frames;
    uint32_t frame_count;
    uint16_t width, height;
    uint8_t rank_k, skip_k, run_k;
    uint16_t palette[256];  // RGB565, in the byte order asked for; black past the file's colours
} opan_t;

/**
 * Check the header and the frame table of an OPAN file (every frame inside
 * the file, the first one the whole picture; the bits are checked as they
 * are decoded) and prepare its palette: RGB565, big-endian when big_endian
 * (as an SPI panel takes it). data stays borrowed (a mapped flash region is
 * fine). False when it is not an OPAN file this code reads.
 */
bool opan_open(opan_t *a, const uint8_t *data, size_t size, bool big_endian);

// What decoding reads for nearly every number and pixel, 22 KB: the numbers
// of up to OPAN_PEEK bits, by their bits, and the first OPAN_NEAR colours of
// each row of the order. The file is in flash, where a read that misses the
// cache costs microseconds; this is for the caller to keep in internal RAM.
#define OPAN_PEEK 10
#define OPAN_NEAR 64
#define OPAN_ORDER_SIZE (256 * 256)
typedef struct {
    uint16_t number[3][1 << OPAN_PEEK];  // rank, skip, run: bits << 12 | value, 0: longer than OPAN_PEEK
    uint8_t near[256 * OPAN_NEAR];
    const uint8_t *order;  // the whole order: the file's, or the caller's copy
} opan_fast_t;

/**
 * Fill fast for the file a has open. order_copy: OPAN_ORDER_SIZE bytes for a
 * copy of the file's order, for the colours past OPAN_NEAR (one pixel in
 * twenty or so) to be read from memory faster than the file's, or NULL to
 * read them from the file. It has to outlive fast.
 */
void opan_prepare(const opan_t *a, opan_fast_t *fast, uint8_t *order_copy);

/**
 * Draw frame i over canvas (width x height palette indices holding the frame
 * before it; anything for frame 0), with the fast opan_prepare filled for a.
 * first_row/last_row (may be NULL) get the rows it touched, first > last
 * when none. False when the frame's bits run past the picture or its data:
 * the canvas then holds part of it.
 */
bool opan_decode(const opan_t *a, const opan_fast_t *fast, uint32_t i, uint8_t *canvas, uint16_t *first_row,
                 uint16_t *last_row);

/** n pixels of a canvas as the colours of the palette. */
void opan_colours(const opan_t *a, const uint8_t *canvas, uint16_t *out, size_t n);

#ifdef __cplusplus
}
#endif
