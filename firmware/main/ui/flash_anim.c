#include "ui/flash_anim.h"

#include <string.h>
#include "assets/asset_pack.h"
#include "ui/ui.h"
#include "board.h"
#include "JPEGDEC.h"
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
#include "freertos/semphr.h"
#include "freertos/task.h"

static const char *TAG = "flash_anim";

/*
 * Clips go to the panel without LVGL. JPEGDEC decodes a whole frame into
 * s_frame (PSRAM) first, and only then is it sent, through a DMA buffer in
 * internal RAM. After each piece a NOP command waits for it: the panel IO
 * finishes queued pixels before it sends a command. LVGL's own "pixels sent"
 * callback still sees those transfers; with LVGL not drawing, it has nothing
 * to do. Clips play on core 1; the boot clip, the update loop and the
 * ROM-flash clip share one decoder and frame buffer, so each frame is decoded
 * and sent under s_decoder (two players at once, e.g. a ROM flash asked for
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
 * frames go out in rows, as soon as decoded, and may tear.
 */
#define SCREEN_W 320
#define SCREEN_H 240
#define PUSH_LINES 40        // rows at a time, without the refresh's line
#define STRIP_COLS 40        // columns at a time, behind the refresh
// Lines of one refresh as the panel counts them: 14..333 shown, 1 in the
// porch. Measured on the pad, as is the time of one line.
#define SCAN_LINES 344
#define SCAN_LINE_US 47
#define SCAN_START_MIN 60    // the first strip's columns (14..53) are behind it
#define SCAN_START_MAX 130   // the refresh after it still trails the last strip
#define SCAN_WAIT_US 60000   // three refreshes: past that the frame goes anyway
#define LCD_CMD_NOP 0x00
// The update loop plays this many rounds, then keeps its last frame up
#define LOOP_ROUNDS 2
#define TASK_STACK 4096
#define BOOT_PRIO 2          // as LVGL's task, which is idle meanwhile
// Below the protocol task, which receives and writes an update's pieces:
// above it, the loop took most of core 1 and 1 MB took 40 s instead of 17
#define LOOP_PRIO 2
#define RESUME_MAGIC 0x55AA0E7Au
#define BOOT_WAIT_MS 6000    // longest an update waits for the boot clip to end

typedef struct {
    const asset_pack_entry_t *e;  // NULL: not in the pack
    const uint8_t *data;
} clip_t;

// Set by flash_anim_stop(true), kept through esp_restart()
RTC_NOINIT_ATTR static uint32_t s_resume_magic;

static bool s_prepared;
static asset_pack_t s_pack;
static clip_t s_updating;
static clip_t s_boot;
static esp_lcd_panel_handle_t s_panel;
static esp_lcd_panel_io_handle_t s_io;
static uint16_t *s_frame;  // SCREEN_W x SCREEN_H, big-endian RGB565, PSRAM
// Internal RAM, scarce on an HE V3 pad: allocated by the first frame of a clip
// and freed when it ends (review F6-11). Only touched under s_decoder.
static uint16_t *s_push;   // SCREEN_W x PUSH_LINES (>= STRIP_COLS x SCREEN_H), internal DMA RAM
static JPEGIMAGE *s_jpeg;  // JPEGDEC's state, ~19 KB
static bool s_send_failed;
static SemaphoreHandle_t s_decoder;  // s_jpeg, s_frame and s_push, one frame at a time

static TaskHandle_t s_task;        // the update loop
static bool s_started;             // flash_anim_start drew frame 0
static volatile bool s_stop;
static SemaphoreHandle_t s_stopped;
static SemaphoreHandle_t s_boot_done;  // given when the boot clip has handed over to LVGL

static void send(int x0, int y0, int x1, int y1)
{
    if (esp_lcd_panel_draw_bitmap(s_panel, x0, y0, x1, y1, s_push) != ESP_OK ||
        esp_lcd_panel_io_tx_param(s_io, LCD_CMD_NOP, NULL, 0) != ESP_OK) {
        s_send_failed = true;
    }
}

static void push_rows(void)
{
    for (int y = 0; y < SCREEN_H && !s_send_failed; y += PUSH_LINES) {
        int lines = SCREEN_H - y < PUSH_LINES ? SCREEN_H - y : PUSH_LINES;
        memcpy(s_push, s_frame + y * SCREEN_W, (size_t)SCREEN_W * lines * 2);
        send(0, y, SCREEN_W, y + lines);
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

static void push_frame(void)
{
    // Nothing may be in flight while the line is read: the read borrows the bus's pins
    if (esp_lcd_panel_io_tx_param(s_io, LCD_CMD_NOP, NULL, 0) != ESP_OK) {
        s_send_failed = true;
        return;
    }
    if (!wait_for_scan()) {
        push_rows();
        return;
    }
    for (int x = 0; x < SCREEN_W && !s_send_failed; x += STRIP_COLS) {
        for (int y = 0; y < SCREEN_H; y++) {
            memcpy(s_push + y * STRIP_COLS, s_frame + y * SCREEN_W + x, STRIP_COLS * 2);
        }
        send(x, 0, x + STRIP_COLS, SCREEN_H);
    }
}

// One block of pixels, already big-endian RGB565 as the panel takes it
static int jpeg_draw(JPEGDRAW *d)
{
    int w = d->iWidthUsed;
    if (d->x + w > SCREEN_W) w = SCREEN_W - d->x;
    for (int r = 0; r < d->iHeight && d->y + r < SCREEN_H; r++) {
        memcpy(s_frame + (d->y + r) * SCREEN_W + d->x, d->pPixels + r * d->iWidth, (size_t)w * 2);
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

// Under s_decoder: the internal-RAM buffers a frame needs
static bool buffers_locked(void)
{
    if (!s_push) s_push = heap_caps_malloc(SCREEN_W * PUSH_LINES * 2, MALLOC_CAP_DMA | MALLOC_CAP_INTERNAL);
    // Its Huffman tables are read for every pixel: internal RAM if it fits
    if (!s_jpeg) s_jpeg = heap_caps_aligned_alloc(16, sizeof(JPEGIMAGE), MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT);
    if (!s_jpeg) s_jpeg = heap_caps_aligned_alloc(16, sizeof(JPEGIMAGE), MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    if (!s_push || !s_jpeg) {
        ESP_LOGE(TAG, "No internal memory for an animation frame");
        return false;
    }
    return true;
}

// A clip ended: its internal RAM goes back (the next frame takes it again)
static void release_buffers(void)
{
    xSemaphoreTake(s_decoder, portMAX_DELAY);
    heap_caps_free(s_push);
    heap_caps_free(s_jpeg);
    s_push = NULL;
    s_jpeg = NULL;
    xSemaphoreGive(s_decoder);
}

static bool draw_frame(const clip_t *c, uint32_t i)
{
    xSemaphoreTake(s_decoder, portMAX_DELAY);
    bool ok = buffers_locked() && decode_frame(c, i);
    if (ok) push_frame();
    xSemaphoreGive(s_decoder);
    return ok;
}

static clip_t find_clip(const char *name)
{
    for (uint16_t i = 0; i < s_pack.entry_count; i++) {
        const asset_pack_entry_t *e = &s_pack.entries[i];
        if (e->kind == ASSET_KIND_MJPEG && strcmp(e->name, name) == 0 && e->frame_us > 0) {
            return (clip_t){.e = e, .data = asset_pack_data(&s_pack, i)};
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
    s_frame = heap_caps_malloc(SCREEN_W * SCREEN_H * 2, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    if (!s_decoder) s_decoder = xSemaphoreCreateMutex();
    if (!s_panel || !s_io || !s_frame || !s_decoder) {
        ESP_LOGE(TAG, "No display or no memory for the animations");
        heap_caps_free(s_frame);
        s_frame = NULL;
        return false;
    }
    s_updating = find_clip(FLASH_ANIM_ASSET);
    s_boot = find_clip(BOOT_ANIM_ASSET);
    s_prepared = true;
    return true;
}

// Frames of c from first on (rounds times round the clip, 1 = to its end),
// each when its time comes, until max_us or *stop; returns the last one
// drawn. A frame that is late is skipped, so a slow stretch shows as fewer
// frames, not as slow motion.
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
    lvgl_port_lock(0);
    lv_display_enable_invalidation(NULL, true);
    lv_obj_invalidate(lv_screen_active());
    lv_obj_invalidate(lv_layer_top());
    lvgl_port_unlock();
}

// ---- ROM bootloader flash -----------------------------------------------------------

void flash_anim_play(uint32_t max_ms)
{
    if (!ui_is_ok() || !prepare() || !s_updating.e) return;
    if (s_boot_done) xSemaphoreTake(s_boot_done, pdMS_TO_TICKS(BOOT_WAIT_MS));
    // LVGL stops drawing for good: the pad restarts next
    ui_lock();
    lv_refr_now(NULL);  // whatever it had pending goes out before the panel is ours
    board_display_wake();
    board_backlight_hold_on();
    play(&s_updating, 0, 1, (int64_t)max_ms * 1000, NULL);
}

// ---- update over the protocol -------------------------------------------------------

static void loop_task(void *arg)
{
    (void)arg;
    play(&s_updating, 1, LOOP_ROUNDS, INT64_MAX, &s_stop);  // frame 0 is up already
    // Then its last frame stays up until the update is over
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
    draw_frame(&s_updating, 0);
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

static void boot_task(void *arg)
{
    (void)arg;
    play(&s_boot, 0, 1, INT64_MAX, NULL);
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
        if (buffers_locked()) {
            memset(s_frame, 0, SCREEN_W * SCREEN_H * 2);
            s_send_failed = false;
            push_frame();
        }
        xSemaphoreGive(s_decoder);
    }
    if (xTaskCreatePinnedToCore(boot_task, "boot_anim", TASK_STACK, NULL, BOOT_PRIO, NULL, 1) != pdPASS) {
        lv_display_enable_invalidation(disp, true);
        lv_obj_invalidate(lv_screen_active());
        release_buffers();
        xSemaphoreGive(s_boot_done);
    }
}

