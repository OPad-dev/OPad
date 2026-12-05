/*
 * Lottie test (CONFIG_OPAD_LOTTIE_TEST): an evaluation build that plays
 * vector animations with LottieMCU (components/lottiemcu) to see what the
 * pad can draw and how fast. Not a product build.
 *
 * Once the boot image is gone, the animations embedded from test/lottie play
 * one after the other, for ever, straight to the panel through the image
 * player's frame buffers (ui/flash_anim.c); LVGL draws nothing meanwhile. A
 * frame is the one due at that moment, so a slow animation skips frames
 * instead of playing in slow motion, and the rate it reached is drawn in the
 * top left corner (frames per second, over the last frames).
 * Each animation plays four times: with 4 and with 2 anti-aliasing samples,
 * and with LottieMCU's tables in PSRAM and in internal RAM. The number in the
 * top right corner is the turn (1 to 8, the order of s_clips).
 * At the end of each turn the pad sends three events (opadctl logs), in this
 * order: DIAG_EVENT_UI_PERF with phase DIAG_UI_PERF_LOTTIE + its index here
 * (the frames drawn, and the average and longest time LottieMCU took to
 * render one; the time to send it to the panel is not in that figure),
 * DIAG_EVENT_MEMORY (internal RAM free with the animation still open), and
 * DIAG_EVENT_LOTTIE_MEMORY, which the desktop prints as an unknown event:
 * arg0 = index << 24 | the heap LottieMCU took (bit 31: a table was too
 * small and shapes are missing), arg1 = PSRAM free, in bytes.
 * Everything runs on core 1 below every other task there. Keys and touch
 * keep working, and an update over USB takes the screen as usual. After a
 * restart that was not a clean one (a panic, a watchdog) the test stays off,
 * so a crash in it cannot loop.
 */
#include "lottie_test.h"
#include "sdkconfig.h"

#ifdef CONFIG_OPAD_LOTTIE_TEST

#include <math.h>
#include <string.h>
#include "diag/diag.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "lottie_player.h"
#include "ui/flash_anim.h"

static const char *TAG = "lottie_test";

#define SCREEN_W 320
#define SCREEN_H 240
#define TASK_STACK 8192
#define TASK_PRIO 1  // below LVGL's task and the image player's
#define DIAG_UI_PERF_LOTTIE 16
#define DIAG_EVENT_LOTTIE_MEMORY 900  // this build only; no desktop knows it

#define ASSET(name)                                              \
    extern const uint8_t name##_start[] asm("_binary_" #name "_lmc_start"); \
    extern const uint8_t name##_end[] asm("_binary_" #name "_lmc_end")

ASSET(spinner);
ASSET(result);

typedef struct {
    const char *name;
    const uint8_t *data;
    const uint8_t *end;
    uint32_t play_ms;
    lottie_limits_t limits;  // 0 = LottieMCU's default
} test_clip_t;

// The tables each animation needs, with room: the peaks LottieMCU's stats give
// for it (test/lottie/README.md). Its defaults take 57 KB, these 22 and 31 KB.
#define SPINNER_TABLES                                                                    \
    .max_points = 1024, .max_contours = 128, .max_items = 16, .max_curve_points = 128, \
    .max_path_verts = 16, .max_crossings = 64
#define RESULT_TABLES                                                                     \
    .max_points = 2560, .max_contours = 384, .max_items = 32, .max_curve_points = 128, \
    .max_path_verts = 16, .max_crossings = 32

static const test_clip_t s_clips[] = {
    {"spinner aa4 psram", spinner_start, spinner_end, 5000, {SPINNER_TABLES, .sub_samples = 4}},
    {"spinner aa4 internal", spinner_start, spinner_end, 5000,
     {SPINNER_TABLES, .sub_samples = 4, .internal_ram = true}},
    {"spinner aa2 psram", spinner_start, spinner_end, 5000, {SPINNER_TABLES, .sub_samples = 2}},
    {"spinner aa2 internal", spinner_start, spinner_end, 5000,
     {SPINNER_TABLES, .sub_samples = 2, .internal_ram = true}},
    {"result aa4 psram", result_start, result_end, 6000, {RESULT_TABLES, .sub_samples = 4}},
    {"result aa4 internal", result_start, result_end, 6000,
     {RESULT_TABLES, .sub_samples = 4, .internal_ram = true}},
    {"result aa2 psram", result_start, result_end, 6000, {RESULT_TABLES, .sub_samples = 2}},
    {"result aa2 internal", result_start, result_end, 6000,
     {RESULT_TABLES, .sub_samples = 2, .internal_ram = true}},
};

// ---- the rate, drawn over the frame -------------------------------------------------

// 3 x 5 digits, the top row in the high bits; index 10 is the decimal point
static const uint16_t s_glyphs[11] = {
    075557, 026227, 071747, 071717, 055711, 074717, 074757, 071111, 075757, 075717, 000002,
};
#define GLYPH_SCALE 3

static void draw_glyph(uint16_t *fb, int x0, int y0, int g)
{
    for (int r = 0; r < 5; r++) {
        for (int c = 0; c < 3; c++) {
            if (!(s_glyphs[g] >> (14 - (r * 3 + c)) & 1)) continue;
            for (int y = 0; y < GLYPH_SCALE; y++) {
                uint16_t *row = fb + (y0 + r * GLYPH_SCALE + y) * SCREEN_W + x0 + c * GLYPH_SCALE;
                for (int x = 0; x < GLYPH_SCALE; x++) row[x] = 0xFFFF;
            }
        }
    }
}

// fps_x10 as "NN.N" on a black box in the top left corner
static void draw_rate(uint16_t *fb, uint32_t fps_x10)
{
    if (fps_x10 > 999) fps_x10 = 999;
    int glyphs[4] = {(int)(fps_x10 / 100), (int)(fps_x10 / 10 % 10), 10, (int)(fps_x10 % 10)};
    const int step = 4 * GLYPH_SCALE, box_w = 4 * step + 6, box_h = 5 * GLYPH_SCALE + 6;
    for (int y = 0; y < box_h; y++) memset(fb + y * SCREEN_W, 0, (size_t)box_w * 2);
    for (int i = 0; i < 4; i++) {
        if (i == 0 && glyphs[0] == 0) continue;  // no leading zero
        draw_glyph(fb, 3 + i * step, 3, glyphs[i]);
    }
}

// The turn (1 to 9) on a black box in the top right corner
static void draw_turn(uint16_t *fb, int turn)
{
    const int box_w = 3 * GLYPH_SCALE + 6, box_h = 5 * GLYPH_SCALE + 6;
    for (int y = 0; y < box_h; y++) memset(fb + y * SCREEN_W + SCREEN_W - box_w, 0, (size_t)box_w * 2);
    draw_glyph(fb, SCREEN_W - box_w + 3, 3, turn % 10);
}

// ---- playing ------------------------------------------------------------------------

// One animation for its turn. False when the screen was taken from the test.
static bool play_clip(const test_clip_t *c, int index)
{
    lottie_player_t *p = lottie_open(c->data, SCREEN_W, SCREEN_H, &c->limits);
    if (!p) {
        ESP_LOGE(TAG, "%s: not an LMC1 file, or no memory for it", c->name);
        vTaskDelay(pdMS_TO_TICKS(1000));
        return true;
    }
    const float rate = lottie_frame_rate(p), first = lottie_first_frame(p);
    const float total = lottie_last_frame(p) - first;
    ESP_LOGI(TAG, "%s: %u bytes, %.0f frames at %.0f fps, %lu bytes of RAM (%lu in PSRAM)", c->name,
             (unsigned)(c->end - c->data), (double)total, (double)rate, (unsigned long)lottie_ram_used(p),
             (unsigned long)lottie_psram_used(p));

    uint32_t frames = 0, max_us = 0, interval_us = 0;
    uint64_t sum_us = 0;
    bool overflow = false, taken = false;
    int64_t t0 = esp_timer_get_time(), last_due = -1, last_shown = 0;
    for (;;) {
        int64_t elapsed = esp_timer_get_time() - t0;
        if (elapsed >= (int64_t)c->play_ms * 1000) break;
        int64_t due = (int64_t)((double)elapsed * (double)rate / 1e6);
        if (due == last_due) {
            vTaskDelay(1);
            continue;
        }
        uint16_t *fb = flash_anim_test_frame();
        if (!fb) {
            taken = true;
            break;
        }
        int64_t r0 = esp_timer_get_time();
        lottie_render(p, first + fmodf((float)due, total), fb, true);
        uint32_t us = (uint32_t)(esp_timer_get_time() - r0);
        lottie_stats_t st;
        lottie_get_stats(p, &st);
        overflow |= st.overflow;

        // the time between the last frames, smoothed
        int64_t now = esp_timer_get_time();
        if (frames) {
            uint32_t gap = (uint32_t)(now - last_shown);
            interval_us = interval_us ? (interval_us * 3 + gap) / 4 : gap;
        }
        last_shown = now;
        if (interval_us) draw_rate(fb, (10000000u + interval_us / 2) / interval_us);
        draw_turn(fb, index + 1);
        flash_anim_test_submit();

        frames++;
        sum_us += us;
        if (us > max_us) max_us = us;
        last_due = due;
        vTaskDelay(1);  // core 1's idle task gets its turn even when frames are late
    }
    // What is left with the animation open
    uint32_t internal_free = (uint32_t)heap_caps_get_free_size(MALLOC_CAP_INTERNAL);
    uint32_t dma_block = (uint32_t)heap_caps_get_largest_free_block(MALLOC_CAP_INTERNAL | MALLOC_CAP_DMA);
    uint32_t psram_free = (uint32_t)heap_caps_get_free_size(MALLOC_CAP_SPIRAM);
    uint32_t taken_bytes = lottie_ram_used(p);
    lottie_close(p);

    uint32_t avg_us = frames ? (uint32_t)(sum_us / frames) : 0;
    uint32_t f16 = frames > 0xFFFF ? 0xFFFF : frames;
    uint32_t avg_100us = avg_us / 100 > 0xFFFF ? 0xFFFF : avg_us / 100;
    uint32_t max_100us = max_us / 100 > 0xFFFF ? 0xFFFF : max_us / 100;
    diag_record(DIAG_EVENT_UI_PERF, 1 /* INFO */, ((uint32_t)(DIAG_UI_PERF_LOTTIE + index) << 16) | f16,
                (max_100us << 16) | avg_100us);
    diag_record(DIAG_EVENT_MEMORY, 1 /* INFO */, internal_free, dma_block);
    diag_record(DIAG_EVENT_LOTTIE_MEMORY, 1 /* INFO */,
                ((uint32_t)index << 24) | (overflow ? 0x80000000u : 0) | (taken_bytes & 0xFFFFFF), psram_free);
    ESP_LOGI(TAG, "%s: %lu frames in %lu ms, render avg %lu us, max %lu us%s", c->name, (unsigned long)frames,
             (unsigned long)c->play_ms, (unsigned long)avg_us, (unsigned long)max_us,
             overflow ? ", a limit overflowed" : "");
    return !taken;
}

static void lottie_task(void *arg)
{
    (void)arg;
    if (!flash_anim_test_begin()) {
        ESP_LOGE(TAG, "No display or no frame buffers: the test does not run");
        vTaskDelete(NULL);
    }
    for (;;) {
        for (int i = 0; i < (int)(sizeof(s_clips) / sizeof(s_clips[0])); i++) {
            if (!play_clip(&s_clips[i], i)) {
                ESP_LOGI(TAG, "The screen was taken: the test ends");
                vTaskDelete(NULL);
            }
        }
    }
}

void lottie_test_start(void)
{
    // A pad the test restarted must not restart for ever: after anything but
    // a clean start it does not run, and the pad is its usual self until the
    // next power-on or update
    esp_reset_reason_t why = esp_reset_reason();
    if (why != ESP_RST_POWERON && why != ESP_RST_SW && why != ESP_RST_USB) {
        ESP_LOGW(TAG, "Reset reason %d: the test does not run", (int)why);
        return;
    }
    if (xTaskCreatePinnedToCore(lottie_task, "lottie_test", TASK_STACK, NULL, TASK_PRIO, NULL, 1) != pdPASS) {
        ESP_LOGE(TAG, "No memory for the test task");
    }
}

#else

void lottie_test_start(void) {}

#endif
