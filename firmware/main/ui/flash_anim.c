#include "ui/flash_anim.h"

#include <string.h>
#include "assets/asset_pack.h"
#include "diag/diag.h"
#include "ui/ui.h"
#include "board.h"
#include "JPEGDEC.h"
#include "opan.h"
#include "display/lv_display_private.h"
// flash_anim_boot writes lv_display_t.inv_p, LVGL's private queue of invalid
// areas: a version other than the one firmware/dependencies.lock pins may
// rename or rework it, so a bump has to come here first
_Static_assert(LVGL_VERSION_MAJOR == 9 && LVGL_VERSION_MINOR == 5,
               "flash_anim_boot clears LVGL 9.5's private inv_p: check it on this LVGL");
#include "esp_attr.h"
#include "esp_heap_caps.h"
#include "esp_lcd_panel_io.h"
#include "esp_lcd_panel_ops.h"
#include "esp_log.h"
#include "esp_lvgl_port.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "freertos/semphr.h"
#include "freertos/task.h"

static const char *TAG = "flash_anim";

/*
 * Clips and stills (one-frame clips) go to the panel without LVGL, from one
 * of two frame buffers in PSRAM: the push task sends one while the next
 * frame is made in the other. A clip is an OPAN animation
 * (components/opan) or an MJPEG. An OPAN frame only says which pixels
 * changed, so its frames are decoded in order onto a canvas of their own,
 * of palette indices (OPad's: 4 and 8 ms a frame, 19 ms the heaviest), and
 * a frame buffer takes from it, as colours, the rows that changed since it
 * was sent last (~6 ms for all of them). JPEGDEC decodes a whole MJPEG
 * frame straight into the frame buffer (~25 ms). A frame takes ~19 ms to
 * send; OPad's clips, 30 frames a second, show every frame while nothing
 * writes the flash (a write stops both cores).
 * The push task sends a frame in strips copied into two DMA buffers in internal
 * RAM, one filled while the other goes out; a NOP command after each strip
 * waits for it (the panel IO finishes queued pixels before a command, and
 * the task sleeps meanwhile). LVGL's own "pixels sent" callback still sees
 * those transfers; with LVGL not drawing, it has nothing to do. Clips play
 * on core 1; the boot clip, the update loop and the ROM-flash clip share one
 * decoder and the frame buffers, so each frame is decoded and handed to the
 * push task under s_decoder (two players at once, e.g. a ROM flash asked for
 * during an update, interleave whole frames, never tables).
 *
 * No tearing, though the panel's TE pin is not wired. The panel refreshes
 * its 320 columns left to right (landscape), one every ~47 us, ~16.3 ms in
 * all with the porches, and a frame takes ~19 ms to send. So a frame goes
 * out in strips of STRIP_COLS columns, left to right as well, and starts
 * when the refresh is SCAN_START_MIN..MAX lines in: it is then ahead of the
 * strip being written, and faster, so this refresh shows the old frame
 * whole, and the next one, which reaches the frame's last strip 4.5 ms or
 * more after it went out, the new frame whole. (Strips the other way round,
 * or rows, tore in a slow-motion video of the panel; these did not.) The refresh's line is read from
 * the panel (board_display_read_scanline). Where that read does not work,
 * frames go out at once, and may tear.
 */
#define SCREEN_W 320
#define SCREEN_H 240
#define STRIP_COLS 20        // columns at a time, behind the refresh
#define STRIPS (SCREEN_W / STRIP_COLS)
// Lines of one refresh as the panel counts them: 14..333 shown, 1 in the
// porch. Measured on the pad, as is the time of one line.
#define SCAN_LINES 344
#define SCAN_LINE_US 47
#define SCAN_START_MIN 60    // the first strip's columns (14..33) are well behind it
#define SCAN_START_MAX 130   // the refresh after it still trails the last strip
#define SCAN_WAIT_US 60000   // three refreshes: past that the frame goes anyway
#define LCD_CMD_NOP 0x00
// A frame's time in an OPAN clip is never taken as less than this
#define OPAN_MIN_DELAY_MS 10
// An OPAN clip this far behind its time carries on from where it is
#define OPAN_SLIP_US 100000
#define TASK_STACK 4096
// The boot task also draws LVGL's screen for the fade (lv_snapshot)
#define BOOT_STACK 8192
// The boot image fades into the main screen over this long, eased in and out
#define FADE_US 500000
#define BOOT_PRIO 2          // as LVGL's task, which is idle meanwhile
// Below the protocol task, which receives and writes an update's pieces:
// above it, the loop took most of core 1 and 1 MB took 40 s instead of 17
#define LOOP_PRIO 2
#define RESUME_MAGIC 0x55AA0E7Au
#define BOOT_WAIT_MS 6000    // longest an update waits for the boot clip to end
// Above the decoding task, so a strip goes out as soon as the last one is
// done; it sleeps through each strip's DMA
#define PUSH_PRIO 3
#define PUSH_STACK 3072

typedef struct {
    const asset_pack_entry_t *e;  // NULL: not in the pack
    const uint8_t *data;
    bool is_opan;  // an OPAN animation, open in opan; else an MJPEG
    opan_t opan;
} clip_t;

// Set by flash_anim_stop(true), kept through esp_restart()
RTC_NOINIT_ATTR static uint32_t s_resume_magic;

static bool s_prepared;
static asset_pack_t s_pack;
static clip_t s_updating;
static clip_t s_boot;
static esp_lcd_panel_handle_t s_panel;
static esp_lcd_panel_io_handle_t s_io;
static uint16_t *s_frames[2];  // SCREEN_W x SCREEN_H, big-endian RGB565, PSRAM
static int s_dec;              // the frame buffer being decoded into
static const uint16_t *s_shown;  // the frame buffer submitted last, NULL before the first
// Internal RAM, scarce on an HE V3 pad: the strips and the decoder's state
// are allocated by the first frame of a clip and freed when it ends (review
// F6-11). Only touched under s_decoder, and by the push task for a frame
// submitted under it.
static uint16_t *s_strip[2];   // STRIP_COLS x SCREEN_H, internal DMA RAM
static TaskHandle_t s_pusher;
static QueueHandle_t s_push_req;      // a frame buffer to send
static SemaphoreHandle_t s_push_idle; // given when nothing is being sent
static JPEGIMAGE *s_jpeg;  // JPEGDEC's state, ~19 KB, for an MJPEG frame
// An OPAN clip's picture, SCREEN_W x SCREEN_H palette indices in PSRAM
// while one plays, and the rows of each frame buffer that are behind it
// (first > last: none)
static uint8_t *s_canvas;
static opan_fast_t *s_fast;          // what decoding it reads most, in internal RAM
static uint8_t *s_order;             // and the rest of the clip's colour order, in PSRAM
static const clip_t *s_canvas_clip;  // whose picture it is
static uint32_t s_canvas_next;       // the frame to decode onto it next
static uint16_t s_stale_first[2], s_stale_last[2];
// s_jpeg, the canvas, s_dec and the strips, one frame at a time
static SemaphoreHandle_t s_decoder;
static volatile bool s_send_failed;  // set by the push task

static TaskHandle_t s_task;        // the update loop
static bool s_started;             // flash_anim_start drew frame 0
static volatile bool s_stop;
static SemaphoreHandle_t s_stopped;
static SemaphoreHandle_t s_boot_done;  // given when the boot clip has handed over to LVGL
#ifdef CONFIG_OPAD_SCREEN_TEST
static volatile bool s_test_yield;  // an update or a ROM flash wants the screen
#endif

static void fill_strip(uint16_t *strip, const uint16_t *frame, int x)
{
    for (int y = 0; y < SCREEN_H; y++) {
        memcpy(strip + y * STRIP_COLS, frame + y * SCREEN_W + x, STRIP_COLS * 2);
    }
}

// Wait for the refresh to reach the start window: sleep most of the way
// there, then read it until it does (a read takes ~160 us). False when the
// line cannot be read.
static bool wait_for_scan(void)
{
    uint16_t line;
    int64_t until = esp_timer_get_time() + SCAN_WAIT_US;
    while (esp_timer_get_time() < until) {
        if (!board_display_read_scanline(&line)) return false;
        if (line >= SCAN_START_MIN && line <= SCAN_START_MAX) return true;
        int lines = line < SCAN_START_MIN ? SCAN_START_MIN - line : SCAN_LINES - line + SCAN_START_MIN;
        int us = lines * SCAN_LINE_US;
        if (us > 3000) vTaskDelay(pdMS_TO_TICKS((us - 2000) / 1000));
    }
    return true;
}

static void push_frame(const uint16_t *frame)
{
    // Nothing may be in flight while the line is read: the read borrows the bus's pins
    if (esp_lcd_panel_io_tx_param(s_io, LCD_CMD_NOP, NULL, 0) != ESP_OK) {
        s_send_failed = true;
        return;
    }
    wait_for_scan();  // without the line, the frame goes at once
    fill_strip(s_strip[0], frame, 0);
    for (int i = 0; i < STRIPS && !s_send_failed; i++) {
        int x = i * STRIP_COLS;
        if (esp_lcd_panel_draw_bitmap(s_panel, x, 0, x + STRIP_COLS, SCREEN_H, s_strip[i & 1]) != ESP_OK) {
            s_send_failed = true;
            break;
        }
        // the other buffer's strip is out already
        if (i + 1 < STRIPS) fill_strip(s_strip[(i + 1) & 1], frame, x + STRIP_COLS);
        if (esp_lcd_panel_io_tx_param(s_io, LCD_CMD_NOP, NULL, 0) != ESP_OK) s_send_failed = true;
    }
}

static void push_task(void *arg)
{
    (void)arg;
    int buf;
    for (;;) {
        xQueueReceive(s_push_req, &buf, portMAX_DELAY);
        push_frame(s_frames[buf]);
        xSemaphoreGive(s_push_idle);
    }
}

// Hand the frame just decoded to the push task, once the one before it is
// out, and decode the next one into the other buffer
static void submit_frame(void)
{
    xSemaphoreTake(s_push_idle, portMAX_DELAY);
    xQueueSend(s_push_req, &s_dec, portMAX_DELAY);
    s_shown = s_frames[s_dec];
    s_dec ^= 1;
}

// Until the last frame submitted is on the panel, and the bus is free
static void wait_pushed(void)
{
    if (!s_push_idle) return;
    xSemaphoreTake(s_push_idle, portMAX_DELAY);
    xSemaphoreGive(s_push_idle);
}

// One block of pixels, already big-endian RGB565 as the panel takes it
static int jpeg_draw(JPEGDRAW *d)
{
    int w = d->iWidthUsed;
    if (d->x + w > SCREEN_W) w = SCREEN_W - d->x;
    for (int r = 0; r < d->iHeight && d->y + r < SCREEN_H; r++) {
        memcpy(s_frames[s_dec] + (d->y + r) * SCREEN_W + d->x, d->pPixels + r * d->iWidth, (size_t)w * 2);
    }
    return 1;
}

static bool decode_frame(const clip_t *c, uint32_t i)
{
    const uint32_t *ends = (const uint32_t *)c->data;  // 4-byte aligned by the pack builder
    uint32_t start = i ? ends[i - 1] : 4 * c->e->frame_count;
    uint32_t end = ends[i];
    if (end < start || end > c->e->size) return false;

    bool ok = JPEG_openRAM(s_jpeg, (uint8_t *)c->data + start, (int)(end - start), jpeg_draw) &&
              JPEG_getWidth(s_jpeg) == SCREEN_W && JPEG_getHeight(s_jpeg) == SCREEN_H;
    if (ok) {
        JPEG_setPixelType(s_jpeg, RGB565_BIG_ENDIAN);
        ok = JPEG_decode(s_jpeg, 0, 0, 0) == 1;
    }
    if (!ok) {
        ESP_LOGW(TAG, "%s frame %lu: JPEGDEC error %d", c->e->name, (unsigned long)i,
                 JPEG_getLastError(s_jpeg));
    }
    JPEG_close(s_jpeg);
    return ok;
}

// Under s_decoder: the internal-RAM buffers a frame needs, with JPEGDEC's
// state for an MJPEG one
static bool buffers_locked(bool jpeg)
{
    for (int i = 0; i < 2; i++) {
        if (!s_strip[i]) {
            s_strip[i] = heap_caps_malloc(STRIP_COLS * SCREEN_H * 2, MALLOC_CAP_DMA | MALLOC_CAP_INTERNAL);
        }
    }
    // Its Huffman tables are read for every pixel: internal RAM if it fits
    if (jpeg && !s_jpeg) s_jpeg = heap_caps_aligned_alloc(16, sizeof(JPEGIMAGE), MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT);
    if (jpeg && !s_jpeg) s_jpeg = heap_caps_aligned_alloc(16, sizeof(JPEGIMAGE), MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    if (!s_strip[0] || !s_strip[1] || (jpeg && !s_jpeg)) {
        ESP_LOGE(TAG, "No internal memory for an animation frame");
        return false;
    }
    return true;
}

// A clip ended: its internal RAM goes back (the next frame takes it again).
// The push task reads the strips, so its last frame is waited for first.
static void release_buffers(void)
{
    xSemaphoreTake(s_decoder, portMAX_DELAY);
    wait_pushed();
    for (int i = 0; i < 2; i++) {
        heap_caps_free(s_strip[i]);
        s_strip[i] = NULL;
    }
    heap_caps_free(s_jpeg);
    s_jpeg = NULL;
    heap_caps_free(s_canvas);
    s_canvas = NULL;
    heap_caps_free(s_fast);
    s_fast = NULL;
    heap_caps_free(s_order);
    s_order = NULL;
    s_canvas_clip = NULL;
    xSemaphoreGive(s_decoder);
}

static bool draw_frame(const clip_t *c, uint32_t i)
{
    xSemaphoreTake(s_decoder, portMAX_DELAY);
    bool ok = buffers_locked(true) && decode_frame(c, i);
    if (ok) submit_frame();
    xSemaphoreGive(s_decoder);
    return ok;
}

// Under s_decoder: decode c's next frame onto the canvas, its first one when
// from_start or when the canvas held another clip. *delay_ms: how long the
// frame stays up.
static bool opan_step_locked(const clip_t *c, bool from_start, uint32_t *delay_ms)
{
    if (!s_canvas) {
        s_canvas = heap_caps_calloc(SCREEN_W * SCREEN_H, 1, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
        // In PSRAM it still decodes, slower
        s_fast = heap_caps_malloc_prefer(sizeof(*s_fast), 2, MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT,
                                         MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
        // PSRAM answers a read that misses the cache sooner than the flash
        // the clip is in; without it the order is read from there
        s_order = heap_caps_malloc(OPAN_ORDER_SIZE, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
        if (!s_canvas || !s_fast) {
            ESP_LOGE(TAG, "No memory for an animation's picture");
            heap_caps_free(s_canvas);
            s_canvas = NULL;
            heap_caps_free(s_fast);
            s_fast = NULL;
            heap_caps_free(s_order);
            s_order = NULL;
            return false;
        }
        s_canvas_clip = NULL;
    }
    if (s_canvas_clip != c) opan_prepare(&c->opan, s_fast, s_order);
    if (from_start || s_canvas_clip != c) {
        s_canvas_clip = c;
        s_canvas_next = 0;
    }
    uint32_t i = s_canvas_next;
    uint16_t first, last;
    if (!opan_decode(&c->opan, s_fast, i, s_canvas, &first, &last)) {
        ESP_LOGW(TAG, "%s frame %lu does not decode", c->e->name, (unsigned long)i);
        return false;
    }
    if (i == 0) {  // the whole picture: the frame buffers may hold anything
        first = 0;
        last = SCREEN_H - 1;
    }
    for (int b = 0; b < 2 && first <= last; b++) {
        if (s_stale_first[b] > s_stale_last[b]) {
            s_stale_first[b] = first;
            s_stale_last[b] = last;
        } else {
            if (first < s_stale_first[b]) s_stale_first[b] = first;
            if (last > s_stale_last[b]) s_stale_last[b] = last;
        }
    }
    s_canvas_next = i + 1 < c->opan.frame_count ? i + 1 : 0;
    opan_frame_t f;
    memcpy(&f, &c->opan.frames[i], sizeof(f));
    *delay_ms = f.delay_ms < OPAN_MIN_DELAY_MS ? OPAN_MIN_DELAY_MS : f.delay_ms;
    return true;
}

// Under s_decoder: send the canvas. The frame buffer it goes out from takes
// the rows that changed since that buffer was sent last, in the clip's
// colours.
static bool opan_show_locked(void)
{
    if (!s_canvas_clip || !buffers_locked(false)) return false;
    int b = s_dec;
    if (s_stale_first[b] <= s_stale_last[b]) {
        size_t at = (size_t)s_stale_first[b] * SCREEN_W;
        opan_colours(&s_canvas_clip->opan, s_canvas + at, s_frames[b] + at,
                     (size_t)(s_stale_last[b] - s_stale_first[b] + 1) * SCREEN_W);
        s_stale_first[b] = 1;
        s_stale_last[b] = 0;
    }
    submit_frame();
    return true;
}

// A clip's first frame, on the panel's way when this returns
static bool draw_first(const clip_t *c)
{
    if (!c->is_opan) return draw_frame(c, 0);
    uint32_t delay_ms;
    xSemaphoreTake(s_decoder, portMAX_DELAY);
    bool ok = opan_step_locked(c, true, &delay_ms) && opan_show_locked();
    xSemaphoreGive(s_decoder);
    return ok;
}

static uint32_t clip_frames(const clip_t *c)
{
    return c->is_opan ? c->opan.frame_count : c->e->frame_count;
}

// The first entry of that name the image player can show wins
static clip_t find_clip(const char *name)
{
    for (uint16_t i = 0; i < s_pack.entry_count; i++) {
        const asset_pack_entry_t *e = &s_pack.entries[i];
        if (strcmp(e->name, name) != 0) continue;
        clip_t c = {.e = e, .data = asset_pack_data(&s_pack, i)};
        if (e->kind == ASSET_KIND_MJPEG && e->frame_us > 0) return c;
        // big-endian colours, as the panel takes them
        if (e->kind == ASSET_KIND_OPAN && opan_open(&c.opan, c.data, e->size, true) &&
            c.opan.width == SCREEN_W && c.opan.height == SCREEN_H) {
            c.is_opan = true;
            return c;
        }
    }
    ESP_LOGI(TAG, "No \"%s\" animation in the assets partition", name);
    return (clip_t){0};
}

// Map the pack and get the buffers, once. False without a pack or memory.
static bool prepare(void)
{
    if (s_prepared) return true;
    if (asset_pack_open(ASSET_PART_OPAD, &s_pack) != ESP_OK) return false;
    s_panel = board_display_get_panel_handle();
    s_io = board_display_get_io_handle();
    for (int i = 0; i < 2; i++) {
        s_frames[i] = heap_caps_malloc(SCREEN_W * SCREEN_H * 2, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    }
    if (!s_decoder) s_decoder = xSemaphoreCreateMutex();
    s_push_req = xQueueCreate(1, sizeof(int));
    s_push_idle = xSemaphoreCreateBinary();
    bool ok = s_panel && s_io && s_frames[0] && s_frames[1] && s_decoder && s_push_req && s_push_idle;
    if (ok) {
        xSemaphoreGive(s_push_idle);
        ok = xTaskCreatePinnedToCore(push_task, "anim_push", PUSH_STACK, NULL, PUSH_PRIO, &s_pusher, 1) == pdPASS;
    }
    if (!ok) {
        ESP_LOGE(TAG, "No display or no memory for the animations");
        for (int i = 0; i < 2; i++) {
            heap_caps_free(s_frames[i]);
            s_frames[i] = NULL;
        }
        if (s_push_req) vQueueDelete(s_push_req);
        if (s_push_idle) vSemaphoreDelete(s_push_idle);
        s_push_req = NULL;
        s_push_idle = NULL;
        return false;
    }
    s_updating = find_clip(FLASH_ANIM_ASSET);
    s_boot = find_clip(BOOT_ANIM_ASSET);
    s_prepared = true;
    return true;
}

// One DIAG_EVENT_UI_PERF for a clip that ended: the frames shown, and the
// average and longest time from one to the next
static void report_clip(uint32_t phase, uint32_t shown, int64_t elapsed_us, int64_t longest_us)
{
    if (!shown) return;
    int64_t avg = elapsed_us / shown / 100, longest = longest_us / 100;
    diag_record(DIAG_EVENT_UI_PERF, 1 /* INFO */, (phase << 16) | (shown > 0xFFFF ? 0xFFFF : shown),
                (uint32_t)(longest > 0xFFFF ? 0xFFFF : longest) << 16 | (uint32_t)(avg > 0xFFFF ? 0xFFFF : avg));
}

// An OPAN clip, each frame when its time comes: from its first frame, or on
// from the one the canvas shows (from_start false), for `frames` frames (0:
// no end), until max_us or *stop. Its frames build on one another, so a
// frame that is late is still decoded, and not shown when the one after it
// is due already; the last one always is. A clip more than OPAN_SLIP_US
// late (a flash erase stops both cores for longer) does not make that up:
// decoding the frames it missed would only hold the picture still for
// longer, so it carries on with the next frame, that much later.
static void play_opan(const clip_t *c, bool from_start, uint32_t frames, int64_t max_us, volatile bool *stop,
                      uint32_t phase)
{
    const int64_t start = esp_timer_get_time();
    int64_t t0 = start;  // the clip's time runs from here: later each time it falls behind
    int64_t due = 0;     // when the next frame is due, from t0
    int64_t last_out = 0, longest = 0;
    uint32_t decoded = 0, shown = 0;
    bool ok = true;
    s_send_failed = false;
    while (ok && !(stop && *stop) && !s_send_failed && !(frames && decoded == frames)) {
        int64_t now_us = esp_timer_get_time();
        if (now_us - start >= max_us) break;
        if (now_us - t0 - due > OPAN_SLIP_US) t0 = now_us - due;
        int64_t elapsed = now_us - t0;
        if (elapsed < due) {
            int64_t ms = (due - elapsed) / 1000;
            vTaskDelay(pdMS_TO_TICKS(ms > 20 ? 20 : ms > 0 ? ms : 1));
            continue;
        }
        uint32_t delay_ms;
        xSemaphoreTake(s_decoder, portMAX_DELAY);
        ok = opan_step_locked(c, from_start && decoded == 0, &delay_ms);
        if (ok) {
            decoded++;
            due += (int64_t)delay_ms * 1000;
            if ((frames && decoded == frames) || esp_timer_get_time() - t0 < due) {
                if (opan_show_locked()) {
                    int64_t now = esp_timer_get_time();
                    if (shown && now - last_out > longest) longest = now - last_out;
                    last_out = now;
                    shown++;
                }
            }
        }
        xSemaphoreGive(s_decoder);
        ui_notify_activity();  // no display sleep while it plays
    }
    wait_pushed();
    int64_t elapsed = esp_timer_get_time() - start;
    report_clip(phase, shown, elapsed, longest);
    ESP_LOGI(TAG, "%s: %lu of %lu frames shown in %lld ms", c->e->name, (unsigned long)shown,
             (unsigned long)decoded, (long long)(elapsed / 1000));
}

// Frames of an MJPEG c from first on (rounds times round the clip, 1 = to
// its end), each when its time comes, until max_us or *stop; returns the
// last one drawn. A frame that is late is skipped, so a slow stretch shows
// as fewer frames, not as slow motion.
static uint32_t play(const clip_t *c, uint32_t first, uint32_t rounds, int64_t max_us, volatile bool *stop)
{
    const uint32_t n = c->e->frame_count;
    int64_t t0 = esp_timer_get_time();
    int64_t shown = -1;
    uint32_t last = first;
    uint32_t drawn = 0;
    s_send_failed = false;
    while (!(stop && *stop) && !s_send_failed) {
        int64_t elapsed = esp_timer_get_time() - t0;
        if (elapsed >= max_us) break;
        int64_t due = elapsed / c->e->frame_us;
        if (first + due >= (int64_t)n * rounds) break;
        if (due == shown) {
            vTaskDelay(pdMS_TO_TICKS(5));
            continue;
        }
        uint32_t i = (uint32_t)((first + due) % n);
        if (draw_frame(c, i)) {
            drawn++;
            last = i;
        }
        shown = due;
        ui_notify_activity();  // no display sleep while it plays
    }
    wait_pushed();
    ESP_LOGI(TAG, "%s: %lu frames in %lld ms", c->e->name, (unsigned long)drawn,
             (long long)((esp_timer_get_time() - t0) / 1000));
    return last;
}

// LVGL draws again, everything at once. The port's own lock, not ui_lock():
// LVGL is up once a clip plays, but ui_lock() refuses until ui_init has
// finished, and a boot clip shorter than ui_init would then leave drawing
// off for good (review F6-04). If ui_init is still building screens this
// waits for it.
static void hand_back_to_lvgl(void)
{
    wait_pushed();
    lvgl_port_lock(0);
    lv_display_enable_invalidation(NULL, true);
    lv_obj_invalidate(lv_screen_active());
    lv_obj_invalidate(lv_layer_top());
    lvgl_port_unlock();
}

#ifdef CONFIG_OPAD_SCREEN_TEST
// An update or a ROM flash takes the screen from a test: the test gets no more
// frames, and the one it was drawing is on the panel before this returns.
// The caller sends the panel commands next (board_display_wake), and the
// panel IO does not take two tasks at once: a command sent while the push
// task had a frame in flight left the protocol task waiting for ever.
static void test_yield(void)
{
    s_test_yield = true;
    xSemaphoreTake(s_decoder, portMAX_DELAY);
    wait_pushed();
    xSemaphoreGive(s_decoder);
}
#endif

// ---- ROM bootloader flash -----------------------------------------------------------

void flash_anim_play(uint32_t max_ms)
{
    if (!ui_is_ok() || !prepare() || !s_updating.e) return;
#ifdef CONFIG_OPAD_SCREEN_TEST
    test_yield();
#endif
    if (s_boot_done) xSemaphoreTake(s_boot_done, pdMS_TO_TICKS(BOOT_WAIT_MS));
    // LVGL stops drawing for good: the pad restarts next
    ui_lock();
    lv_refr_now(NULL);  // whatever it had pending goes out before the panel is ours
    board_display_wake();
    board_backlight_hold_on();
    if (clip_frames(&s_updating) == 1) {  // a still: drawn, nothing to wait for
        s_send_failed = false;
        draw_first(&s_updating);
        wait_pushed();
        return;
    }
    if (s_updating.is_opan) {
        play_opan(&s_updating, true, clip_frames(&s_updating), (int64_t)max_ms * 1000, NULL, DIAG_UI_PERF_UPDATE_CLIP);
    } else {
        play(&s_updating, 0, 1, (int64_t)max_ms * 1000, NULL);
    }
}

// ---- update over the protocol -------------------------------------------------------

static void loop_task(void *arg)
{
    (void)arg;
    // Frame 0 is up already, and a still is nothing more. A clip goes round
    // until the update is over.
    if (clip_frames(&s_updating) > 1) {
        if (s_updating.is_opan) {
            play_opan(&s_updating, false, 0, INT64_MAX, &s_stop, DIAG_UI_PERF_UPDATE_CLIP);
        } else {
            play(&s_updating, 1, UINT32_MAX, INT64_MAX, &s_stop);
        }
    }
    // The frame that is up stays (a still, or a clip that stopped decoding)
    while (!s_stop) {
        ui_notify_activity();
        vTaskDelay(pdMS_TO_TICKS(50));
    }
    xSemaphoreGive(s_stopped);
    vTaskDelete(NULL);
}

bool flash_anim_start(void)
{
    if (s_started || !ui_is_ok() || !prepare() || !s_updating.e) return false;
    if (!s_stopped) s_stopped = xSemaphoreCreateBinary();
    if (!s_stopped) return false;
#ifdef CONFIG_OPAD_SCREEN_TEST
    test_yield();
#endif
    // An update asked for right after a restart waits for the boot clip
    if (s_boot_done && xSemaphoreTake(s_boot_done, pdMS_TO_TICKS(BOOT_WAIT_MS)) == pdTRUE) {
        xSemaphoreGive(s_boot_done);
    }

    // LVGL keeps running but draws nothing until flash_anim_stop(false)
    ui_lock();
    lv_refr_now(NULL);
    lv_display_enable_invalidation(NULL, false);
    ui_unlock();
    board_display_wake();
    board_backlight_hold_on();
    s_send_failed = false;
    draw_first(&s_updating);
    wait_pushed();
    s_started = true;
    return true;
}

void flash_anim_run(void)
{
    if (!s_started || s_task) return;
    s_stop = false;
    if (xTaskCreatePinnedToCore(loop_task, "flash_anim", TASK_STACK, NULL, LOOP_PRIO, &s_task, 1) != pdPASS) {
        s_task = NULL;  // frame 0 stays up until the end
    }
}

void flash_anim_stop(bool for_restart)
{
    if (s_task) {
        s_stop = true;
        xSemaphoreTake(s_stopped, portMAX_DELAY);  // its frame is finished
        s_task = NULL;
    }
    wait_pushed();
    s_started = false;
    if (for_restart) {
        // The frame stays on the panel, and the next boot leaves it there
        // until the boot clip starts
        s_resume_magic = RESUME_MAGIC;
        return;  // the latch holds the backlight through esp_restart()
    }
    board_backlight_release();
    hand_back_to_lvgl();
    release_buffers();
}

// ---- boot ---------------------------------------------------------------------------

bool flash_anim_resuming(void)
{
    static int s_resuming = -1;
    if (s_resuming < 0) {
        s_resuming = s_resume_magic == RESUME_MAGIC && esp_reset_reason() == ESP_RST_SW;
        s_resume_magic = 0;
    }
    return s_resuming == 1;
}

// a + (b - a) * alpha / 32 on each channel at once: RGB565 spread out as
// 0b00000gggggg00000rrrrr000000bbbbb, so no channel carries into the next
static inline uint16_t blend565(uint16_t a, uint16_t b, uint32_t alpha)
{
    uint32_t x = (a | (uint32_t)a << 16) & 0x07E0F81Fu;
    uint32_t y = (b | (uint32_t)b << 16) & 0x07E0F81Fu;
    uint32_t r = ((((y - x) * alpha) >> 5) + x) & 0x07E0F81Fu;
    return (uint16_t)(r | r >> 16);
}

// LVGL's screen and top layer as it would draw them now, native RGB565,
// into to (SCREEN_W x SCREEN_H). False if LVGL could not.
static bool render_lvgl(uint16_t *to)
{
    const size_t px = SCREEN_W * SCREEN_H;
    bool ok = false;
    lv_draw_buf_t db;
    if (!ui_lock()) return false;
    if (lv_draw_buf_init(&db, SCREEN_W, SCREEN_H, LV_COLOR_FORMAT_RGB565, LV_STRIDE_AUTO, to, px * 2) ==
        LV_RESULT_OK) {
        ok = lv_snapshot_take_to_draw_buf(lv_screen_active(), LV_COLOR_FORMAT_RGB565, &db) == LV_RESULT_OK &&
             db.header.w == SCREEN_W && db.header.h == SCREEN_H;
    }
    // The top layer holds overlays, e.g. the calibration lock screen
    lv_obj_t *top = lv_layer_top();
    uint32_t *over = NULL;
    if (ok && lv_obj_get_child_count(top) > 0) {
        over = heap_caps_aligned_alloc(LV_DRAW_BUF_ALIGN, px * 4, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
        if (over) memset(over, 0, px * 4);
        ok = over &&
             lv_draw_buf_init(&db, SCREEN_W, SCREEN_H, LV_COLOR_FORMAT_ARGB8888, LV_STRIDE_AUTO, over, px * 4) ==
                 LV_RESULT_OK &&
             lv_snapshot_take_to_draw_buf(top, LV_COLOR_FORMAT_ARGB8888, &db) == LV_RESULT_OK &&
             db.header.w == SCREEN_W && db.header.h == SCREEN_H;
    }
    ui_unlock();
    if (ok && over) {
        for (size_t i = 0; i < px; i++) {
            uint32_t c = over[i];  // 0xAARRGGBB
            uint32_t a = (c >> 24) * 32 / 255;
            if (!a) continue;
            uint16_t c565 = (uint16_t)(((c >> 8) & 0xF800) | ((c >> 5) & 0x07E0) | ((c >> 3) & 0x001F));
            to[i] = blend565(to[i], c565, a);
        }
    }
    heap_caps_free(over);
    return ok;
}

// From the frame on the panel to what LVGL is about to draw, without tearing:
// the frames of the fade go out as the clips' do
static void fade_to_lvgl(void)
{
    const size_t px = SCREEN_W * SCREEN_H;
    if (!s_shown) return;
    uint16_t *from = heap_caps_malloc(px * 2, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    uint16_t *to = heap_caps_aligned_alloc(LV_DRAW_BUF_ALIGN, px * 2, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    if (from && to && render_lvgl(to)) {
        for (size_t i = 0; i < px; i++) from[i] = __builtin_bswap16(s_shown[i]);
        s_send_failed = false;
        int64_t t0 = esp_timer_get_time();
        for (bool last = false; !last && !s_send_failed;) {
            int64_t t = esp_timer_get_time() - t0;
            last = t >= FADE_US;
            float x = last ? 1.0f : (float)t / FADE_US;
            uint32_t alpha = (uint32_t)(32.0f * x * x * (3.0f - 2.0f * x) + 0.5f);
            xSemaphoreTake(s_decoder, portMAX_DELAY);
            if (buffers_locked(false)) {
                uint16_t *out = s_frames[s_dec];
                for (size_t i = 0; i < px; i++) out[i] = __builtin_bswap16(blend565(from[i], to[i], alpha));
                submit_frame();
            } else {
                last = true;
            }
            xSemaphoreGive(s_decoder);
        }
        wait_pushed();
    } else {
        ESP_LOGW(TAG, "No fade: no memory, or LVGL could not draw its screen");
    }
    heap_caps_free(from);
    heap_caps_free(to);
}

static void boot_task(void *arg)
{
    (void)arg;
    if (s_boot.is_opan) {
        play_opan(&s_boot, true, clip_frames(&s_boot), INT64_MAX, NULL, DIAG_UI_PERF_BOOT_CLIP);
    } else {
        play(&s_boot, 0, 1, INT64_MAX, NULL);
    }
    fade_to_lvgl();
    hand_back_to_lvgl();
    release_buffers();
    xSemaphoreGive(s_boot_done);
    vTaskDelete(NULL);
}

void flash_anim_boot(lv_display_t *disp)
{
    if (!prepare() || !s_boot.e) return;
    s_boot_done = xSemaphoreCreateBinary();
    if (!s_boot_done) return;
    // Nothing LVGL has queued so far is drawn, and nothing until the clip ends.
    // Invalidation off only stops new areas: the ones ui_init already queued
    // would still be drawn over the clip, so they are dropped here, through
    // LVGL's private state (review F6-15: keep it, lv_refr_now would draw the
    // half-built UI instead). Checked against the pinned LVGL above.
    lv_display_enable_invalidation(disp, false);
    disp->inv_p = 0;
    // A panel just reset shows whatever its memory held at power-on: black
    // until the first frame. One left up by an update stays as it is.
    if (!flash_anim_resuming()) {
        xSemaphoreTake(s_decoder, portMAX_DELAY);
        if (buffers_locked(false)) {
            memset(s_frames[s_dec], 0, SCREEN_W * SCREEN_H * 2);
            s_send_failed = false;
            submit_frame();
        }
        xSemaphoreGive(s_decoder);
    }
    if (xTaskCreatePinnedToCore(boot_task, "boot_anim", BOOT_STACK, NULL, BOOT_PRIO, NULL, 1) != pdPASS) {
        lv_display_enable_invalidation(disp, true);
        lv_obj_invalidate(lv_screen_active());
        release_buffers();
        xSemaphoreGive(s_boot_done);
    }
}

#ifdef CONFIG_OPAD_SCREEN_TEST
// ---- Screen test builds (diag/lottie_test.c, diag/anim_test.c) -----------------------

bool flash_anim_test_begin(void)
{
    if (!ui_is_ok() || !prepare()) return false;
    if (s_boot_done && xSemaphoreTake(s_boot_done, pdMS_TO_TICKS(BOOT_WAIT_MS)) == pdTRUE) {
        xSemaphoreGive(s_boot_done);
    }
    if (!ui_lock()) return false;
    lv_refr_now(NULL);
    lv_display_enable_invalidation(NULL, false);
    ui_unlock();
    board_display_wake();
    s_send_failed = false;
    return true;
}

// s_decoder is held from here to flash_anim_test_submit: an update's first
// frame waits for the test's frame in progress, then the test sees the flag
uint16_t *flash_anim_test_frame(void)
{
    if (s_test_yield) return NULL;
    xSemaphoreTake(s_decoder, portMAX_DELAY);
    if (s_test_yield || !buffers_locked(false)) {
        xSemaphoreGive(s_decoder);
        return NULL;
    }
    return s_frames[s_dec];
}

void flash_anim_test_submit(void)
{
    submit_frame();
    xSemaphoreGive(s_decoder);
    ui_notify_activity();  // no display sleep while it plays
}
#endif
