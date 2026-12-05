/*
 * GIF test (CONFIG_OPAD_GIF_TEST): an evaluation build that plays a GIF with
 * AnimatedGIF (components/animatedgif) to see how fast the pad can decode
 * and show one. Not a product build.
 *
 * Once the boot image is gone, the first GIF of the "user" asset pack
 * (scripts/build_asset_pack.py --partition user --gif, written by
 * opadctl flash --full) loops for ever, straight to the panel through the
 * image player's frame buffers (ui/flash_anim.c); LVGL draws nothing
 * meanwhile. Every frame is decoded and shown, none is skipped: a frame goes
 * out when the one before it is on the panel, and the panel takes one every
 * second refresh at best (a frame takes ~19 ms to send, a refresh ~17 ms):
 * 29.5 a second, measured. A frame that is not ready by then waits a refresh
 * more. The
 * rate reached is drawn in the top left corner (frames per second, over the
 * last frames), and the turn in the top right one: the GIF plays three ways
 * in turn, s_variants below, the last one with nothing drawn over it.
 * At the end of each turn the pad sends five events (opadctl logs), in this
 * order: DIAG_EVENT_UI_PERF with phase DIAG_UI_PERF_GIF + the turn's index
 * (the frames shown, and the average and longest time AnimatedGIF took to
 * decode one), DIAG_EVENT_MEMORY (internal RAM free with the GIF still
 * open), and two the desktop prints as unknown events:
 *   DIAG_EVENT_GIF_RATE   arg0 = index << 24 | frames a second x 100,
 *                         arg1 = time to copy a frame out, us << 16 | frames
 *                         that came more than 40 ms after the one before
 *   DIAG_EVENT_GIF_MEMORY arg0 = index << 24 | the longest time between two
 *                         frames, us, arg1 = internal RAM the player took,
 *                         bytes << 16 | PSRAM it took, KB
 *   DIAG_EVENT_GIF_SLOW   arg0 = index << 24 | frames that took more than
 *                         28 ms to decode and copy, arg1 = the longest decode
 *                         of a frame that is not the GIF's first, us
 * Everything runs on core 1 below every other task there. Keys and touch
 * keep working, and an update over USB takes the screen as usual. After a
 * restart that was not a clean one (a panic, a watchdog) the test stays off,
 * so a crash in it cannot loop.
 */
#include "gif_test.h"
#include "sdkconfig.h"

#ifdef CONFIG_OPAD_GIF_TEST

#include <string.h>
#include "assets/asset_pack.h"
#include "diag/diag.h"
#include "diag/screen_test.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "gif_player.h"
#include "ui/flash_anim.h"

static const char *TAG = "gif_test";

#define TASK_STACK 8192
#define TASK_PRIO 1  // below LVGL's task and the image player's
#define TURN_MS 9000
// Never two frames closer than this: a GIF that decodes in no time still
// plays at the panel's every-second-refresh rate, not faster
#define FRAME_GAP_US 30000
#define LATE_US 40000  // more than two refreshes and a half after the last one
#define DIAG_UI_PERF_GIF 32
#define DIAG_EVENT_GIF_RATE 901    // this build only; no desktop knows them
#define DIAG_EVENT_GIF_MEMORY 902
#define DIAG_EVENT_GIF_SLOW 904
#define SLOW_US 28000  // decoding and copying: past this a frame misses its refresh
#define DIAG_EVENT_GIF_FAILED 903  // arg0: 1 no pack, 2 no GIF in it, 3 not this screen's size, 4 broken frame

typedef struct {
    const char *name;
    bool turbo;           // AnimatedGIF's faster decoder (not exact, see its README.md)
    bool internal_state;  // the decoder's 24 KB of state in internal RAM
    bool counters;        // the rate and the turn drawn over the GIF
} variant_t;

static const variant_t s_variants[] = {
    {"state in internal RAM", false, true, true},
    {"state in PSRAM", false, false, true},
    {"state in PSRAM, nothing drawn over it", false, false, false},
};

static const uint8_t *s_gif;
static size_t s_gif_size;

// The GIF one way for its turn. False when the screen was taken from the test.
static bool play_variant(const variant_t *v, int index)
{
    gif_player_t *g = gif_open(s_gif, s_gif_size, v->turbo, v->internal_state);
    if (!g || gif_width(g) != SCREEN_W || gif_height(g) != SCREEN_H) {
        ESP_LOGE(TAG, "%s: not a %d x %d GIF, or no memory for it", v->name, SCREEN_W, SCREEN_H);
        diag_record(DIAG_EVENT_GIF_FAILED, 3 /* ERROR */, 3, (uint32_t)index);
        gif_close(g);
        vTaskDelay(pdMS_TO_TICKS(1000));
        return true;
    }

    uint32_t frames = 0, late = 0, slow = 0, decode_max = 0, decode_max_rest = 0, gap_max = 0, interval_us = 0;
    uint64_t decode_sum = 0, copy_sum = 0;
    bool taken = false, first = true;  // first: the GIF's first frame, the whole picture
    int64_t t0 = esp_timer_get_time(), last_out = 0;
    while (esp_timer_get_time() - t0 < (int64_t)TURN_MS * 1000) {
        int64_t a = esp_timer_get_time();
        int more = gif_next(g, NULL);
        if (more < 0) {
            ESP_LOGE(TAG, "%s: frame %lu does not decode", v->name, (unsigned long)frames);
            diag_record(DIAG_EVENT_GIF_FAILED, 3 /* ERROR */, 4, frames);
            break;
        }
        uint32_t decode_us = (uint32_t)(esp_timer_get_time() - a);

        uint16_t *fb = flash_anim_test_frame();
        if (!fb) {
            taken = true;
            break;
        }
        int64_t c = esp_timer_get_time();
        memcpy(fb, gif_frame(g), SCREEN_W * SCREEN_H * 2);
        uint32_t copy_us = (uint32_t)(esp_timer_get_time() - c);
        if (v->counters) {
            if (interval_us) screen_test_rate(fb, (10000000u + interval_us / 2) / interval_us);
            screen_test_turn(fb, index + 1);
        }
        while (last_out && esp_timer_get_time() - last_out < FRAME_GAP_US) vTaskDelay(1);
        flash_anim_test_submit();  // returns once the frame before this one is out

        int64_t now = esp_timer_get_time();
        if (last_out) {
            uint32_t gap = (uint32_t)(now - last_out);
            interval_us = interval_us ? (interval_us * 3 + gap) / 4 : gap;
            if (gap > gap_max) gap_max = gap;
            if (gap > LATE_US) late++;
        }
        last_out = now;
        frames++;
        decode_sum += decode_us;
        copy_sum += copy_us;
        if (decode_us > decode_max) decode_max = decode_us;
        if (!first && decode_us > decode_max_rest) decode_max_rest = decode_us;
        if (decode_us + copy_us > SLOW_US) slow++;
        first = more == 0;  // the last frame is followed by the first
    }
    uint32_t elapsed_ms = (uint32_t)((esp_timer_get_time() - t0) / 1000);

    // What is left with the GIF open
    uint32_t internal_free = (uint32_t)heap_caps_get_free_size(MALLOC_CAP_INTERNAL);
    uint32_t dma_block = (uint32_t)heap_caps_get_largest_free_block(MALLOC_CAP_INTERNAL | MALLOC_CAP_DMA);
    uint32_t internal_used = gif_internal_used(g), psram_kb = gif_psram_used(g) / 1024;
    gif_close(g);

    uint32_t decode_avg = frames ? (uint32_t)(decode_sum / frames) : 0;
    uint32_t copy_avg = frames ? (uint32_t)(copy_sum / frames) : 0;
    uint32_t fps_x100 = elapsed_ms ? frames * 100000u / elapsed_ms : 0;
#define U16(x) ((x) > 0xFFFF ? 0xFFFFu : (uint32_t)(x))
    diag_record(DIAG_EVENT_UI_PERF, 1 /* INFO */, ((uint32_t)(DIAG_UI_PERF_GIF + index) << 16) | U16(frames),
                (U16(decode_max / 100) << 16) | U16(decode_avg / 100));
    diag_record(DIAG_EVENT_MEMORY, 1 /* INFO */, internal_free, dma_block);
    diag_record(DIAG_EVENT_GIF_RATE, 1 /* INFO */, ((uint32_t)index << 24) | U16(fps_x100),
                (U16(copy_avg) << 16) | U16(late));
    diag_record(DIAG_EVENT_GIF_MEMORY, 1 /* INFO */, ((uint32_t)index << 24) | (gap_max & 0xFFFFFF),
                (U16(internal_used) << 16) | U16(psram_kb));
    diag_record(DIAG_EVENT_GIF_SLOW, 1 /* INFO */, ((uint32_t)index << 24) | U16(slow), decode_max_rest);
#undef U16
    ESP_LOGI(TAG, "%s: %lu frames in %lu ms, decode avg %lu us, max %lu us, copy %lu us, %lu late", v->name,
             (unsigned long)frames, (unsigned long)elapsed_ms, (unsigned long)decode_avg, (unsigned long)decode_max,
             (unsigned long)copy_avg, (unsigned long)late);
    return !taken;
}

static void gif_task(void *arg)
{
    (void)arg;
    static asset_pack_t pack;
    if (asset_pack_open(ASSET_PART_USER, &pack) != ESP_OK) {
        ESP_LOGE(TAG, "No asset pack in the user partition: the test does not run");
        diag_record(DIAG_EVENT_GIF_FAILED, 3 /* ERROR */, 1, 0);
        vTaskDelete(NULL);
    }
    for (uint16_t i = 0; i < pack.entry_count && !s_gif; i++) {
        if (pack.entries[i].kind == ASSET_KIND_GIF) {
            s_gif = asset_pack_data(&pack, i);
            s_gif_size = pack.entries[i].size;
        }
    }
    if (!s_gif) {
        ESP_LOGE(TAG, "No GIF in the user asset pack: the test does not run");
        diag_record(DIAG_EVENT_GIF_FAILED, 3 /* ERROR */, 2, 0);
        vTaskDelete(NULL);
    }
    if (!flash_anim_test_begin()) {
        ESP_LOGE(TAG, "No display or no frame buffers: the test does not run");
        vTaskDelete(NULL);
    }
    for (;;) {
        for (int i = 0; i < (int)(sizeof(s_variants) / sizeof(s_variants[0])); i++) {
            if (!play_variant(&s_variants[i], i)) {
                ESP_LOGI(TAG, "The screen was taken: the test ends");
                vTaskDelete(NULL);
            }
        }
    }
}

void gif_test_start(void)
{
    // A pad the test restarted must not restart for ever: after anything but
    // a clean start it does not run, and the pad is its usual self until the
    // next power-on or update
    esp_reset_reason_t why = esp_reset_reason();
    if (why != ESP_RST_POWERON && why != ESP_RST_SW && why != ESP_RST_USB) {
        ESP_LOGW(TAG, "Reset reason %d: the test does not run", (int)why);
        return;
    }
    if (xTaskCreatePinnedToCore(gif_task, "gif_test", TASK_STACK, NULL, TASK_PRIO, NULL, 1) != pdPASS) {
        ESP_LOGE(TAG, "No memory for the test task");
    }
}

#else

void gif_test_start(void) {}

#endif
