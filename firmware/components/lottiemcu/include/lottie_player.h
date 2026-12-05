// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
// LottieMCU (LottieMCU.h, C++) for the firmware's C code: one animation in
// the LMC1 format tools/lottie2mcu.py writes, rendered into a frame buffer
// the caller owns. Nothing here is thread-safe: one task per player.
#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct lottie_player lottie_player_t;

// LottieMCU's working-memory limits; 0 keeps its default. See LottieMCU.h.
typedef struct {
    uint16_t max_points;
    uint16_t max_contours;
    uint16_t max_items;
    uint16_t max_curve_points;
    uint16_t max_path_verts;
    uint16_t max_crossings;
    uint8_t sub_samples;  // vertical anti-aliasing: 1, 2, 4 or 8
    bool internal_ram;    // the working tables in internal RAM, not in PSRAM
} lottie_limits_t;

typedef struct {
    uint16_t points, contours, items;  // of the last frame
    bool overflow;                     // a limit was too low: the frame is missing shapes
} lottie_stats_t;

/**
 * data stays borrowed until lottie_close (a mapped flash region is fine: it
 * is read byte by byte). w x h is the output size; the animation is scaled
 * to fit and centred. NULL when the data is not LMC1 or memory ran out.
 */
lottie_player_t *lottie_open(const uint8_t *data, uint16_t w, uint16_t h, const lottie_limits_t *limits);
void lottie_close(lottie_player_t *p);

/**
 * Render one frame (a Lottie frame number, fractions allowed) into frame:
 * w x h RGB565 pixels, row by row, the bytes swapped when big_endian (as an
 * SPI panel takes them). The whole frame is drawn every time.
 */
bool lottie_render(lottie_player_t *p, float frame_no, uint16_t *frame, bool big_endian);

float lottie_frame_rate(const lottie_player_t *p);
float lottie_first_frame(const lottie_player_t *p);
float lottie_last_frame(const lottie_player_t *p);
/** Heap taken by lottie_open: all of it, and the part of it in PSRAM. */
uint32_t lottie_ram_used(const lottie_player_t *p);
uint32_t lottie_psram_used(const lottie_player_t *p);
void lottie_get_stats(const lottie_player_t *p, lottie_stats_t *out);

#ifdef __cplusplus
}
#endif
