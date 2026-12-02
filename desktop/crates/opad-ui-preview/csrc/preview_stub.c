// Headless stub for opad-ui-preview when firmware LVGL sources are missing
// (e.g. on clean CI checkouts where ESP-IDF components have not been fetched).
// The structs, source table, layout validation and default layouts are the
// firmware's own (ui_core.h, ui_model.c, ui_defaults.c, compiled with a
// one-line lvgl.h in csrc/stub); only the drawing is mocked, so cargo build
// and cargo test pass without a full ESP-IDF setup.

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include "ui_core.h"

void preview_init(void) {}

int preview_render(const ui_layout_t *layout, uint8_t *out_rgba)
{
    if (!ui_layout_validate(layout, NULL, 0) || !out_rgba) {
        return -1;
    }
    uint32_t bg = layout->background;
    uint8_t r = (uint8_t)((bg >> 16) & 0xFF);
    uint8_t g = (uint8_t)((bg >> 8) & 0xFF);
    uint8_t b = (uint8_t)(bg & 0xFF);
    for (int i = 0; i < UI_SCREEN_W * UI_SCREEN_H; i++) {
        out_rgba[4 * i] = r;
        out_rgba[4 * i + 1] = g;
        out_rgba[4 * i + 2] = b;
        out_rgba[4 * i + 3] = 0xFF;
    }
    for (int i = 0; i < layout->count; i++) {
        const ui_widget_t *w = &layout->widgets[i];
        int x0 = w->x, y0 = w->y, x1 = w->x + w->w, y1 = w->y + w->h;
        if (x0 < 0) x0 = 0;
        if (y0 < 0) y0 = 0;
        if (x1 > UI_SCREEN_W) x1 = UI_SCREEN_W;
        if (y1 > UI_SCREEN_H) y1 = UI_SCREEN_H;
        uint32_t color = w->fg ? w->fg : (w->bg ? w->bg : 0xFFFFFF);
        uint8_t wr = (uint8_t)((color >> 16) & 0xFF);
        uint8_t wg = (uint8_t)((color >> 8) & 0xFF);
        uint8_t wb = (uint8_t)(color & 0xFF);
        for (int y = y0; y < y1; y++) {
            for (int x = x0; x < x1; x++) {
                int px = y * UI_SCREEN_W + x;
                out_rgba[4 * px] = wr;
                out_rgba[4 * px + 1] = wg;
                out_rgba[4 * px + 2] = wb;
                out_rgba[4 * px + 3] = 0xFF;
            }
        }
    }
    return 0;
}

int preview_render_animation(const ui_layout_t *layout, uint8_t id, const char *grade,
                             uint32_t t_ms, uint8_t *out_rgba)
{
    (void)id;
    (void)grade;
    (void)t_ms;
    return preview_render(layout, out_rgba);
}

size_t preview_sizeof_widget(void) { return sizeof(ui_widget_t); }
size_t preview_sizeof_layout(void) { return sizeof(ui_layout_t); }

void ui_data_set_number(uint8_t source, double value) { (void)source; (void)value; }
void ui_data_set_string(uint8_t source, const char *value) { (void)source; (void)value; }
void ui_data_clear(uint8_t source) { (void)source; }
