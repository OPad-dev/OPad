#pragma once
// What the screen test builds (diag/lottie_test.c, diag/anim_test.c) draw over
// their own frames: the frame rate reached and the turn being played. A frame
// is SCREEN_W x SCREEN_H RGB565 pixels; white and black read the same in
// either byte order.
#include <stdint.h>
#include <string.h>

#define SCREEN_W 320
#define SCREEN_H 240

// 3 x 5 digits, the top row in the high bits; index 10 is the decimal point
static const uint16_t screen_test_glyphs[11] = {
    075557, 026227, 071747, 071717, 055711, 074717, 074757, 071111, 075757, 075717, 000002,
};
#define GLYPH_SCALE 3

static inline void screen_test_glyph(uint16_t *fb, int x0, int y0, int g)
{
    for (int r = 0; r < 5; r++) {
        for (int c = 0; c < 3; c++) {
            if (!(screen_test_glyphs[g] >> (14 - (r * 3 + c)) & 1)) continue;
            for (int y = 0; y < GLYPH_SCALE; y++) {
                uint16_t *row = fb + (y0 + r * GLYPH_SCALE + y) * SCREEN_W + x0 + c * GLYPH_SCALE;
                for (int x = 0; x < GLYPH_SCALE; x++) row[x] = 0xFFFF;
            }
        }
    }
}

// fps_x10 as "NN.N" on a black box in the top left corner
static inline void screen_test_rate(uint16_t *fb, uint32_t fps_x10)
{
    if (fps_x10 > 999) fps_x10 = 999;
    int glyphs[4] = {(int)(fps_x10 / 100), (int)(fps_x10 / 10 % 10), 10, (int)(fps_x10 % 10)};
    const int step = 4 * GLYPH_SCALE, box_w = 4 * step + 6, box_h = 5 * GLYPH_SCALE + 6;
    for (int y = 0; y < box_h; y++) memset(fb + y * SCREEN_W, 0, (size_t)box_w * 2);
    for (int i = 0; i < 4; i++) {
        if (i == 0 && glyphs[0] == 0) continue;  // no leading zero
        screen_test_glyph(fb, 3 + i * step, 3, glyphs[i]);
    }
}

// The turn (1 to 9) on a black box in the top right corner
static inline void screen_test_turn(uint16_t *fb, int turn)
{
    const int box_w = 3 * GLYPH_SCALE + 6, box_h = 5 * GLYPH_SCALE + 6;
    for (int y = 0; y < box_h; y++) memset(fb + y * SCREEN_W + SCREEN_W - box_w, 0, (size_t)box_w * 2);
    screen_test_glyph(fb, SCREEN_W - box_w + 3, 3, turn % 10);
}
