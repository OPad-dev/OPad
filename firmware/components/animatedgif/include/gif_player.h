// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
// AnimatedGIF (AnimatedGIF.h, C++) for the firmware's C code: one GIF, decoded
// frame after frame onto a canvas the player owns. Nothing here is
// thread-safe: one task per player.
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct gif_player gif_player_t;

/**
 * data stays borrowed until gif_close (a mapped flash region is fine).
 * The canvas is always in PSRAM: the GIF's 8-bit pixels and the finished
 * frame, 3 bytes a pixel. The decoder's own state (24 KB) goes to internal
 * RAM when internal_state, else to PSRAM. turbo is AnimatedGIF's faster
 * decoder, which takes 25 KB plus a byte a pixel more, in PSRAM.
 * NULL when the data is not a GIF or memory ran out.
 */
gif_player_t *gif_open(const uint8_t *data, size_t size, bool turbo, bool internal_state);
void gif_close(gif_player_t *p);

uint16_t gif_width(const gif_player_t *p);
uint16_t gif_height(const gif_player_t *p);

/**
 * Decode the next frame onto the canvas; after the last one, the first again.
 * 1: done, more follow. 0: done, and it was the GIF's last. -1: the GIF is
 * broken from here. delay_ms (may be NULL) is the time the frame asks for.
 */
int gif_next(gif_player_t *p, int *delay_ms);

/** The canvas as it is now: width x height big-endian RGB565, row by row. */
const uint16_t *gif_frame(const gif_player_t *p);

/** Heap taken by gif_open, by where it is. */
uint32_t gif_internal_used(const gif_player_t *p);
uint32_t gif_psram_used(const gif_player_t *p);

#ifdef __cplusplus
}
#endif
