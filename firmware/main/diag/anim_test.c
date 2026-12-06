/*
 * Animation test (CONFIG_OPAD_ANIM_TEST): an evaluation build that plays the
 * animations of the "user" asset pack to see how fast the pad can decode and
 * show them. Not a product build.
 *
 * Once the boot image is gone, every GIF (AnimatedGIF, components/animatedgif)
 * and OPAN animation (components/opan) of the pack plays in turn, for ever,
 * straight to the panel through the image player's frame buffers
 * (ui/flash_anim.c); LVGL draws nothing meanwhile. The pack is written by
 * opadctl flash --full (test/anim/README.md). Each animation has two turns:
 * one with the rate reached in the top left corner (frames per second, over
 * the last frames) and the turn in the top right one, then one with nothing
 * drawn over it.
 * Every frame is decoded and shown, none is skipped: a frame goes out when
 * the one before it is on the panel and never less than 30 ms after it,
 * which puts one on every second refresh of the panel (a frame takes ~19 ms
 * to send, a refresh ~17 ms): 29.5 a second, measured. That is this test's
 * pace, not the image player's limit. A frame that is not ready by then
 * waits a refresh more.
 * At the end of each turn the pad sends five events (opadctl logs), in this
 * order: DIAG_EVENT_UI_PERF with phase DIAG_UI_PERF_ANIM + the turn's index
 * (the frames shown, and the average and longest time to decode one),
 * DIAG_EVENT_MEMORY (internal RAM free with the animation still open), and
 * three the desktop prints as unknown events:
 *   DIAG_EVENT_ANIM_RATE   arg0 = index << 24 | frames a second x 100,
 *                          arg1 = time to copy a frame out, us << 16 | frames
 *                          that came more than 40 ms after the one before
 *   DIAG_EVENT_ANIM_MEMORY arg0 = index << 24 | the longest time between two
 *                          frames, us, arg1 = internal RAM the player took,
 *                          bytes << 16 | PSRAM it took, KB
 *   DIAG_EVENT_ANIM_SLOW   arg0 = index << 24 | frames that took more than
 *                          28 ms to decode and copy, arg1 = asset kind << 24
 *                          | the longest decode of a frame that is not the
 *                          animation's first, us
 * Everything runs on core 1 below every other task there. Keys and touch
 * keep working, and an update over USB takes the screen as usual. After a
 * restart that was not a clean one (a panic, a watchdog) the test stays off,
 * so a crash in it cannot loop.
 */
#include "anim_test.h"
#include "sdkconfig.h"

#ifdef CONFIG_OPAD_ANIM_TEST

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
#include "opan.h"
#include "ui/flash_anim.h"

static const char *TAG = "anim_test";

#define TASK_STACK 8192
#define TASK_PRIO 1  // below LVGL's task and the image player's
#define TURN_MS 11000
#define MAX_ANIMS 4
// Never two frames closer than this: an animation that decodes in no time
// still plays at the panel's every-second-refresh rate, not faster
#define FRAME_GAP_US 30000
#define LATE_US 40000  // more than two refreshes and a half after the last one
#define SLOW_US 28000  // decoding and copying: past this a frame misses its refresh
#define COUNTER_ROWS 21  // the rows screen_test_rate and screen_test_turn draw on
#define DIAG_UI_PERF_ANIM 32
#define DIAG_EVENT_ANIM_RATE 901    // this build only; no desktop knows them
#define DIAG_EVENT_ANIM_MEMORY 902
#define DIAG_EVENT_ANIM_FAILED 903  // arg0: 1 no pack, 2 nothing to play in it, 3 not this screen's size, 4 broken frame
#define DIAG_EVENT_ANIM_SLOW 904

// An animation being played: its next frame over a canvas it owns
typedef struct source {
    // Decode the next frame, after the last one the first again; the rows it
    // changed in *first..*last (first > last: none). 1: more follow, 0: it
    // was the last, -1: broken
    int (*next)(struct source *s, uint16_t *first, uint16_t *last);
    // Rows from..to of the picture into a frame buffer (big-endian RGB565)
    void (*copy)(struct source *s, uint16_t *fb, uint16_t from, uint16_t to);
    void (*close)(struct source *s);
    const uint16_t *canvas;  // a GIF's picture: SCREEN_W x SCREEN_H big-endian RGB565
    uint8_t *indices;        // an OPAN animation's: SCREEN_W x SCREEN_H palette indices
    uint32_t internal_used, psram_used;
    gif_player_t *gif;
    opan_t opan;
    opan_fast_t *fast;  // internal RAM
    uint8_t *order;     // PSRAM
    uint32_t frame;
} source_t;

static int gif_source_next(source_t *s, uint16_t *first, uint16_t *last)
{
    // AnimatedGIF does not say which rows a frame touched: all of them
    *first = 0;
    *last = SCREEN_H - 1;
    return gif_next(s->gif, NULL);
}

static void gif_source_copy(source_t *s, uint16_t *fb, uint16_t from, uint16_t to)
{
    memcpy(fb + from * SCREEN_W, s->canvas + from * SCREEN_W, (size_t)(to - from + 1) * SCREEN_W * 2);
}

static void gif_source_close(source_t *s)
{
    gif_close(s->gif);
}

static int opan_source_next(source_t *s, uint16_t *first, uint16_t *last)
{
    if (!opan_decode(&s->opan, s->fast, s->frame, s->indices, first, last)) return -1;
    s->frame = s->frame + 1 < s->opan.frame_count ? s->frame + 1 : 0;
    return s->frame != 0;
}

static void opan_source_copy(source_t *s, uint16_t *fb, uint16_t from, uint16_t to)
{
    opan_colours(&s->opan, s->indices + from * SCREEN_W, fb + from * SCREEN_W, (size_t)(to - from + 1) * SCREEN_W);
}

static void opan_source_close(source_t *s)
{
    heap_caps_free(s->indices);
    heap_caps_free(s->fast);
    heap_caps_free(s->order);
}

static bool source_open(source_t *s, const asset_pack_entry_t *e, const uint8_t *data)
{
    memset(s, 0, sizeof(*s));
    if (e->kind == ASSET_KIND_GIF) {
        // The standard decoder, its state in PSRAM: 1 ms a frame slower than in internal RAM
        s->gif = gif_open(data, e->size, false, false);
        if (!s->gif) return false;
        s->next = gif_source_next;
        s->copy = gif_source_copy;
        s->close = gif_source_close;
        s->canvas = gif_frame(s->gif);
        s->internal_used = gif_internal_used(s->gif);
        s->psram_used = gif_psram_used(s->gif);
        if (gif_width(s->gif) == SCREEN_W && gif_height(s->gif) == SCREEN_H) return true;
    } else {
        if (!opan_open(&s->opan, data, e->size, true)) return false;
        s->indices = heap_caps_malloc(SCREEN_W * SCREEN_H, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
        s->fast = heap_caps_malloc(sizeof(*s->fast), MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT);
        s->order = heap_caps_malloc(OPAN_ORDER_SIZE, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
        s->next = opan_source_next;
        s->copy = opan_source_copy;
        s->close = opan_source_close;
        if (!s->indices || !s->fast || !s->order) {
            s->close(s);
            return false;
        }
        opan_prepare(&s->opan, s->fast, s->order);
        s->internal_used = sizeof(*s->fast);
        s->psram_used = SCREEN_W * SCREEN_H + OPAN_ORDER_SIZE;
        if (s->opan.width == SCREEN_W && s->opan.height == SCREEN_H) return true;
    }
    s->close(s);
    return false;
}

// One animation for its turn. False when the screen was taken from the test.
static bool play_turn(const asset_pack_entry_t *e, const uint8_t *data, bool counters, int index)
{
    source_t s;
    if (!source_open(&s, e, data)) {
        ESP_LOGE(TAG, "%s: not a %d x %d animation, or no memory for it", e->name, SCREEN_W, SCREEN_H);
        diag_record(DIAG_EVENT_ANIM_FAILED, 3 /* ERROR */, 3, (uint32_t)index);
        vTaskDelay(pdMS_TO_TICKS(1000));
        return true;
    }

    uint32_t frames = 0, late = 0, slow = 0, decode_max = 0, decode_max_rest = 0, gap_max = 0, interval_us = 0;
    uint64_t decode_sum = 0, copy_sum = 0;
    bool taken = false, first = true;  // first: the animation's first frame, the whole picture
    // The frame buffer a frame goes to holds the frame before the last one:
    // it needs the rows of both. Whole frames until two have gone out.
    uint16_t prev_first = 0, prev_last = SCREEN_H - 1;
    int64_t t0 = esp_timer_get_time(), last_out = 0;
    while (esp_timer_get_time() - t0 < (int64_t)TURN_MS * 1000) {
        int64_t a = esp_timer_get_time();
        uint16_t row0, row1;
        int more = s.next(&s, &row0, &row1);
        if (more < 0) {
            ESP_LOGE(TAG, "%s: frame %lu does not decode", e->name, (unsigned long)frames);
            diag_record(DIAG_EVENT_ANIM_FAILED, 3 /* ERROR */, 4, frames);
            break;
        }
        uint32_t decode_us = (uint32_t)(esp_timer_get_time() - a);

        uint16_t *fb = flash_anim_test_frame();
        if (!fb) {
            taken = true;
            break;
        }
        int64_t c = esp_timer_get_time();
        uint16_t from = prev_first, to = prev_last;
        if (row0 <= row1) {
            if (from > to) {
                from = row0;
                to = row1;
            } else {
                if (row0 < from) from = row0;
                if (row1 > to) to = row1;
            }
        }
        if (frames < 2) {
            from = 0;
            to = SCREEN_H - 1;
        } else if (counters) {
            from = 0;  // the counters of two frames ago are in this buffer
            if (to < COUNTER_ROWS - 1 || from > to) to = COUNTER_ROWS - 1;
        }
        if (from <= to) s.copy(&s, fb, from, to);
        prev_first = row0;
        prev_last = row1;
        uint32_t copy_us = (uint32_t)(esp_timer_get_time() - c);
        if (counters) {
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

    // What is left with the animation open
    uint32_t internal_free = (uint32_t)heap_caps_get_free_size(MALLOC_CAP_INTERNAL);
    uint32_t dma_block = (uint32_t)heap_caps_get_largest_free_block(MALLOC_CAP_INTERNAL | MALLOC_CAP_DMA);
    uint32_t internal_used = s.internal_used, psram_kb = s.psram_used / 1024;
    s.close(&s);

    uint32_t decode_avg = frames ? (uint32_t)(decode_sum / frames) : 0;
    uint32_t copy_avg = frames ? (uint32_t)(copy_sum / frames) : 0;
    uint32_t fps_x100 = elapsed_ms ? frames * 100000u / elapsed_ms : 0;
#define U16(x) ((x) > 0xFFFF ? 0xFFFFu : (uint32_t)(x))
    diag_record(DIAG_EVENT_UI_PERF, 1 /* INFO */, ((uint32_t)(DIAG_UI_PERF_ANIM + index) << 16) | U16(frames),
                (U16(decode_max / 100) << 16) | U16(decode_avg / 100));
    diag_record(DIAG_EVENT_MEMORY, 1 /* INFO */, internal_free, dma_block);
    diag_record(DIAG_EVENT_ANIM_RATE, 1 /* INFO */, ((uint32_t)index << 24) | U16(fps_x100),
                (U16(copy_avg) << 16) | U16(late));
    diag_record(DIAG_EVENT_ANIM_MEMORY, 1 /* INFO */, ((uint32_t)index << 24) | (gap_max & 0xFFFFFF),
                (U16(internal_used) << 16) | U16(psram_kb));
    diag_record(DIAG_EVENT_ANIM_SLOW, 1 /* INFO */, ((uint32_t)index << 24) | U16(slow),
                ((uint32_t)e->kind << 24) | (decode_max_rest & 0xFFFFFF));
#undef U16
    ESP_LOGI(TAG, "%s: %lu frames in %lu ms, decode avg %lu us, max %lu us, copy %lu us, %lu late", e->name,
             (unsigned long)frames, (unsigned long)elapsed_ms, (unsigned long)decode_avg, (unsigned long)decode_max,
             (unsigned long)copy_avg, (unsigned long)late);
    return !taken;
}

static void anim_task(void *arg)
{
    (void)arg;
    static asset_pack_t pack;
    if (asset_pack_open(ASSET_PART_USER, &pack) != ESP_OK) {
        ESP_LOGE(TAG, "No asset pack in the user partition: the test does not run");
        diag_record(DIAG_EVENT_ANIM_FAILED, 3 /* ERROR */, 1, 0);
        vTaskDelete(NULL);
    }
    uint16_t anims[MAX_ANIMS];
    int count = 0;
    for (uint16_t i = 0; i < pack.entry_count && count < MAX_ANIMS; i++) {
        uint8_t kind = pack.entries[i].kind;
        if (kind == ASSET_KIND_GIF || kind == ASSET_KIND_OPAN) anims[count++] = i;
    }
    if (!count) {
        ESP_LOGE(TAG, "No GIF or OPAN animation in the user asset pack: the test does not run");
        diag_record(DIAG_EVENT_ANIM_FAILED, 3 /* ERROR */, 2, 0);
        vTaskDelete(NULL);
    }
    if (!flash_anim_test_begin()) {
        ESP_LOGE(TAG, "No display or no frame buffers: the test does not run");
        vTaskDelete(NULL);
    }
    for (;;) {
        for (int i = 0; i < count * 2; i++) {
            uint16_t e = anims[i / 2];
            if (!play_turn(&pack.entries[e], asset_pack_data(&pack, e), i % 2 == 0, i)) {
                ESP_LOGI(TAG, "The screen was taken: the test ends");
                vTaskDelete(NULL);
            }
        }
    }
}

void anim_test_start(void)
{
    // A pad the test restarted must not restart for ever: after anything but
    // a clean start it does not run, and the pad is its usual self until the
    // next power-on or update
    esp_reset_reason_t why = esp_reset_reason();
    if (why != ESP_RST_POWERON && why != ESP_RST_SW && why != ESP_RST_USB) {
        ESP_LOGW(TAG, "Reset reason %d: the test does not run", (int)why);
        return;
    }
    if (xTaskCreatePinnedToCore(anim_task, "anim_test", TASK_STACK, NULL, TASK_PRIO, NULL, 1) != pdPASS) {
        ESP_LOGE(TAG, "No memory for the test task");
    }
}

#else

void anim_test_start(void) {}

#endif
