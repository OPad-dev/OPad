#include "esp_attr.h"
#include "ui.h"
#include "ui/ui_store.h"
#include "ui/easter_egg.h"
#include "ui/flash_anim.h"
#include "ui/he_cal_ui.h"
#include "input/he_backend.h"
#include "ui/core/ui_internal.h"
#include "ui/core/ui_anim.h"
#include "boards/waveshare_esp32s3_touch_lcd_2/board.h"
#include "input/key_event.h"
#include "input/game_keys.h"
#include "config/device_config.h"
#include "runtime/runtime.h"
#include "diag/diag.h"
#include "usb/usb_cdc.h"
#include "esp_lvgl_port.h"
#include "esp_log.h"
#include "esp_timer.h"
#include <stdatomic.h>
#include <stdio.h>
#include <string.h>
#include <sys/time.h>
#include <time.h>

static const char *TAG = "ui";

#define PAD_TIMER_PERIOD_MS 20
#define KEY_FLASH_HOLD_US   80000     // keep a tap visible for at least one frame or two
#define KPS_WINDOW          (1000 / PAD_TIMER_PERIOD_MS)

static lv_display_t *s_disp;

EXT_RAM_BSS_ATTR static ui_layout_t s_layouts[UI_SCREEN_COUNT];  // PSRAM, as all of LVGL
static lv_obj_t *s_screens[UI_SCREEN_COUNT];
static int s_active_screen = -1;

static atomic_llong s_last_activity_us;
static volatile uint8_t s_brightness = 80;
static volatile uint32_t s_sleep_timeout_s = 600;
static volatile bool s_asleep;

static uint64_t s_kps_ring[KPS_WINDOW];
static int s_kps_pos;
static int s_kps_fill;  // samples in the ring, up to KPS_WINDOW
static time_t s_clock_minute = -1;  // t / 60 of the last formatted pad.clock/pad.date
static bool s_pc_connected;

// ---- helpers (LVGL lock held) -------------------------------------------------------

static uint32_t ui_tick_ms(void)
{
    return (uint32_t)(esp_timer_get_time() / 1000);
}

// False when LVGL is out of memory: the screen on show stays as it was
static bool rebuild_screen(uint8_t screen)
{
    lv_obj_t *old = s_screens[screen];
    lv_obj_t *fresh = ui_screen_create(&s_layouts[screen]);
    if (!fresh) {
        ESP_LOGE(TAG, "Failed to build screen %u", screen);
        return false;
    }
    s_screens[screen] = fresh;
    if (s_active_screen == screen) {
        lv_screen_load(fresh);
    }
    ui_screen_delete(old);
    return true;
}

static void update_pad_sources(int64_t now_us)
{
    uint64_t life[GAME_KEYS_MAX] = {0};
    uint32_t map32[GAME_KEYS_MAX] = {0};
    key_event_get_lifetime_presses(&life[0], &life[1]);
    key_event_get_map_presses(&map32[0], &map32[1]);
    life[2] = key_event_get_lifetime_key3();
    map32[2] = key_event_get_map_key3();
    const uint64_t map[GAME_KEYS_MAX] = {map32[0], map32[1], map32[2]};

    // The two key cards show the first and second game key (input/game_keys.h)
    uint8_t game = key_event_game_keys();
    int slot[2];
    game_keys_slots(game, slot);
    static const uint8_t LIFE_SRC[2] = {UI_SRC_PAD_K1_LIFETIME, UI_SRC_PAD_K2_LIFETIME};
    static const uint8_t MAP_SRC[2] = {UI_SRC_PAD_K1_MAP, UI_SRC_PAD_K2_MAP};
    static const uint8_t DOWN_SRC[2] = {UI_SRC_PAD_K1_DOWN, UI_SRC_PAD_K2_DOWN};
    static const uint8_t LABEL_SRC[2] = {UI_SRC_PAD_K1_LABEL, UI_SRC_PAD_K2_LABEL};
    device_config_data_t cfg;
    device_config_get(&cfg);
    device_config_ext_t ext;
    device_config_get_ext(&ext);
    const uint8_t usage[GAME_KEYS_MAX] = {(uint8_t)cfg.key1_usage, (uint8_t)cfg.key2_usage, ext.key3_usage};
    for (int i = 0; i < 2; i++) {
        int k = slot[i];
        bool down = k >= 0 && (key_event_is_down((keypad_key_id_t)k) ||
                               (now_us - key_event_get_last_press_us((keypad_key_id_t)k)) < KEY_FLASH_HOLD_US);
        char label[2];
        game_keys_label(k >= 0 ? usage[k] : 0, label);
        ui_data_set_number(LIFE_SRC[i], k >= 0 ? (double)life[k] : 0);
        ui_data_set_number(MAP_SRC[i], k >= 0 ? (double)map[k] : 0);
        ui_data_set_number(DOWN_SRC[i], down);
        // Copying a string notifies every label bound to it: only on a change
        static char shown[2][2] = {{'\x01'}, {'\x01'}};
        if (strcmp(shown[i], label) != 0) {
            strcpy(shown[i], label);
            ui_data_set_string(LABEL_SRC[i], label);
        }
    }
    uint64_t total = game_keys_sum(game, life);
    ui_data_set_number(UI_SRC_PAD_TOTAL_LIFETIME, (double)total);
    ui_data_set_number(UI_SRC_PAD_TOTAL_MAP, (double)game_keys_sum(game, map));

    // Taps in the last second, or since the oldest sample while the ring fills.
    // Lifetime counters drop on a forced sync or reset, and the total jumps
    // when the game keys change: start the window over.
    static uint8_t s_kps_game = 0xFF;
    if (game != s_kps_game ||
        (s_kps_fill > 0 && total < s_kps_ring[(s_kps_pos + KPS_WINDOW - 1) % KPS_WINDOW])) {
        s_kps_game = game;
        s_kps_fill = 0;
    }
    uint64_t oldest = s_kps_fill ? s_kps_ring[(s_kps_pos + KPS_WINDOW - s_kps_fill) % KPS_WINDOW] : total;
    int64_t taps = (int64_t)(total - oldest);
    s_kps_ring[s_kps_pos] = total;
    s_kps_pos = (s_kps_pos + 1) % KPS_WINDOW;
    if (s_kps_fill < KPS_WINDOW) {
        s_kps_fill++;
    }
    ui_data_set_number(UI_SRC_PAD_KPS, taps > 0 ? (double)taps : 0);

    // The daemon closed the port (or the cable went): nothing it sent is current any more
    bool pc = usb_cdc_is_connected();
    if (s_pc_connected && !pc) {
        ui_data_clear_daemon_sources();
        ui_data_set_number(UI_SRC_STATUS_TOSU, 0);
        ui_data_set_number(UI_SRC_STATUS_OSU, 0);
    }
    s_pc_connected = pc;
    ui_data_set_number(UI_SRC_STATUS_PC, pc);
    ui_data_set_number(UI_SRC_PAD_UPTIME, (double)(now_us / 1000000 * 1000));

    // Both strings have minute resolution (no TZ on the device): format once a minute
    time_t t = time(NULL);
    if (t > 1600000000 && t / 60 != s_clock_minute) {  // set by the host
        s_clock_minute = t / 60;
        struct tm tm;
        localtime_r(&t, &tm);
        char buf[24];
        strftime(buf, sizeof(buf), "%H:%M", &tm);
        ui_data_set_string(UI_SRC_PAD_CLOCK, buf);
        strftime(buf, sizeof(buf), "%a %d %b", &tm);
        ui_data_set_string(UI_SRC_PAD_DATE, buf);
    }
}

static void update_sleep(int64_t now_us)
{
    int64_t idle_us = now_us - atomic_load(&s_last_activity_us);
    bool should_sleep = s_sleep_timeout_s > 0 && idle_us > (int64_t)s_sleep_timeout_s * 1000000;

    if (should_sleep && !s_asleep) {
        s_asleep = true;
        lv_display_enable_invalidation(s_disp, false);
        board_display_sleep();
        diag_record(DIAG_EVENT_DISPLAY_SLEEP, 1 /* INFO */, 0, 0);
        ESP_LOGI(TAG, "Display asleep");
    } else if (!should_sleep && s_asleep) {
        s_asleep = false;
        board_display_wake();
        // The brightness may have changed while asleep
        board_display_set_brightness(s_brightness);
        lv_display_enable_invalidation(s_disp, true);
        lv_obj_invalidate(lv_screen_active());
        diag_record(DIAG_EVENT_DISPLAY_WAKE, 1 /* INFO */, 0, 0);
    }
}

// One thing on top at a time: the egg replaces a result animation, and while
// it plays ui_play_animation starts none. LVGL lock held.
static void play_easter_egg(void)
{
    easter_egg_trigger();
    if (easter_egg_is_active()) {
        ui_anim_stop();
    }
}

// Runs in the LVGL task (core 1) every PAD_TIMER_PERIOD_MS
static void pad_timer_cb(lv_timer_t *timer)
{
    (void)timer;
    int64_t now_us = esp_timer_get_time();

    opad_state_t st = runtime_get_state();
    static opad_state_t s_prev_runtime_state = OPAD_STATE_IDLE;
    if (s_prev_runtime_state == OPAD_STATE_PLAYING && (st == OPAD_STATE_COOLDOWN || st == OPAD_STATE_IDLE)) {
        lv_subject_t *subj = ui_data_subject(UI_SRC_PLAY_PP);
        if (subj) {
            int32_t raw_pp = lv_subject_get_int(subj);
            if (raw_pp != UI_VALUE_EMPTY && raw_pp > 0) {
                int32_t pp = (raw_pp + 50) / 100;
                ESP_LOGI(TAG, "Song finished with PP: %ld", (long)pp);
                if (pp > 0 && (pp % 100 == 67)) {
                    ESP_LOGI(TAG, "Score PP ends in 67 -> Triggering easter egg!");
                    play_easter_egg();
                }
            }
        }
    }
    s_prev_runtime_state = st;

    int want = st == OPAD_STATE_PLAYING ? UI_SCREEN_PLAYING : UI_SCREEN_IDLE;
    if (he_backend_is_locked() || he_backend_is_calibrating()) {
        want = UI_SCREEN_IDLE;
    }
    if (want == UI_SCREEN_PLAYING) {
        // A retry from the results screen: nothing extra during a map
        if (ui_anim_active()) {
            ui_anim_stop();
        }
        easter_egg_stop();
    }
    if (want != s_active_screen && s_screens[want]) {
        s_active_screen = want;
        lv_screen_load(s_screens[want]);
    }

    update_sleep(now_us);
    if (!s_asleep) {
        update_pad_sources(now_us);
    }
}

static bool s_ui_ok = false;

// ---- public API ----------------------------------------------------------------------

bool ui_is_ok(void)
{
    return s_ui_ok;
}

esp_err_t ui_init(void)
{
    s_ui_ok = false;

    esp_lcd_panel_io_handle_t io = NULL;
    esp_lcd_panel_handle_t panel = NULL;
    // After an update over USB the panel still shows the update animation's
    // last frame: it stays up until the boot clip starts
    bool resuming = flash_anim_resuming();
    board_display_keep_image(resuming);
    esp_err_t err = board_display_init(&io, &panel);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "board_display_init failed: %s", esp_err_to_name(err));
        return err;
    }

    // Core 1, low priority: rendering never competes with the key/USB path on core 0
    lvgl_port_cfg_t port_cfg = ESP_LVGL_PORT_INIT_CONFIG();
    port_cfg.task_affinity = 1;
    port_cfg.task_priority = 2;
    port_cfg.task_max_sleep_ms = 500;
    err = lvgl_port_init(&port_cfg);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "lvgl_port_init failed: %s", esp_err_to_name(err));
        return err;
    }

    const lvgl_port_display_cfg_t disp_cfg = {
        .io_handle = io,
        .panel_handle = panel,
        .buffer_size = UI_SCREEN_W * UI_DRAW_BUF_LINES,
        .double_buffer = true,
        .hres = UI_SCREEN_W,
        .vres = UI_SCREEN_H,
        .color_format = LV_COLOR_FORMAT_RGB565,
        .rotation = { .swap_xy = true, .mirror_x = true, .mirror_y = false },
        // ST7789 over SPI wants big-endian RGB565; with the panel in RGB order (see
        // board_display.c) this gives the exact design colors
        .flags = { .buff_dma = true, .swap_bytes = true },
    };
    s_disp = lvgl_port_add_disp(&disp_cfg);
    if (!s_disp) {
        ESP_LOGE(TAG, "lvgl_port_add_disp failed");
        return ESP_FAIL;
    }

    atomic_store(&s_last_activity_us, esp_timer_get_time());

    lvgl_port_lock(0);
    // esp_lvgl_port drives lv_tick from a periodic esp_timer, whose task and ISR live on
    // core 0. Stop it and let LVGL read the clock directly instead.
    lvgl_port_stop();
    lv_tick_set_cb(ui_tick_ms);
    lv_timer_enable(true);
    // LV_USE_TJPGD is on for TJpgDec itself (flash_anim.c); LVGL also makes
    // it an image decoder, asked first about every image drawn. Its info
    // callback keeps a 4 KB work buffer on the stack: with it the easter egg's
    // GIF overflowed this task's stack and restarted the pad. No JPEG goes
    // through LVGL, so the decoder goes
    lv_tjpgd_deinit();
    // The boot clip first; the screens below are built behind it
    flash_anim_boot(s_disp);
    easter_egg_init();

    ui_data_init();
    for (int s = 0; s < UI_SCREEN_COUNT; s++) {
        bool stored = ui_store_load(s, &s_layouts[s]);
        if (!stored) {
            s_layouts[s] = *ui_default_layout(s);
        }
        if (!rebuild_screen(s) && stored) {
            // A stored layout too large for LVGL's memory: the built-in one,
            // rather than a headless pad on every boot
            s_layouts[s] = *ui_default_layout(s);
            rebuild_screen(s);
        }
    }
    if (s_screens[UI_SCREEN_IDLE] == NULL) {
        // Out of LVGL memory: fall back to headless rather than load a NULL screen
        lvgl_port_unlock();
        ESP_LOGE(TAG, "Idle screen could not be built");
        return ESP_ERR_NO_MEM;
    }
    s_active_screen = UI_SCREEN_IDLE;
    lv_screen_load(s_screens[UI_SCREEN_IDLE]);
    he_cal_ui_init();
    lv_timer_create(pad_timer_cb, PAD_TIMER_PERIOD_MS, NULL);
    lvgl_port_unlock();

    board_display_set_brightness(s_brightness);
    s_ui_ok = true;
    ESP_LOGI(TAG, "LVGL UI started on core 1");
    return ESP_OK;
}

void ui_notify_activity(void)
{
    if (!s_ui_ok) return;
    atomic_store(&s_last_activity_us, esp_timer_get_time());
}

void ui_set_time(uint32_t year, uint32_t month, uint32_t day, uint32_t hour, uint32_t minute, uint32_t second)
{
    // Host local time stored as UTC (no TZ on the device), so localtime() returns it unchanged
    struct tm tm = {
        .tm_year = (int)year - 1900, .tm_mon = (int)month - 1, .tm_mday = (int)day,
        .tm_hour = (int)hour, .tm_min = (int)minute, .tm_sec = (int)second,
    };
    struct timeval tv = { .tv_sec = mktime(&tm) };
    settimeofday(&tv, NULL);
}

// s_brightness is the only record of the setting: applied now if awake, on wake
// otherwise. Under the LVGL lock so it cannot interleave with update_sleep().
void ui_set_brightness(uint8_t percent)
{
    if (!s_ui_ok) {
        s_brightness = percent > 100 ? 100 : percent;  // ui_init applies it
        return;
    }
    lvgl_port_lock(0);
    s_brightness = percent > 100 ? 100 : percent;
    if (!s_asleep) {
        board_display_set_brightness(s_brightness);
    }
    lvgl_port_unlock();
}

void ui_set_sleep_timeout(uint32_t seconds)
{
    s_sleep_timeout_s = seconds;
}

bool ui_is_asleep(void)
{
    if (!s_ui_ok) return false;
    return s_asleep;
}

void ui_set_tosu_connected(bool connected)
{
    if (!s_ui_ok) return;
    lvgl_port_lock(0);
    ui_data_set_number(UI_SRC_STATUS_TOSU, connected);
    if (!connected) {
        ui_data_clear_host_sources();
        ui_data_set_number(UI_SRC_STATUS_OSU, 0);
    }
    lvgl_port_unlock();
}

bool ui_lock(void)
{
    if (!s_ui_ok) return false;
    lvgl_port_lock(0);
    return true;
}

void ui_unlock(void)
{
    if (!s_ui_ok) return;
    lvgl_port_unlock();
}

void ui_set_number(uint8_t source, double value)
{
    if (!s_ui_ok) return;
    lvgl_port_lock(0);
    ui_data_set_number(source, value);
    lvgl_port_unlock();
}

void ui_set_string(uint8_t source, const char *value)
{
    if (!s_ui_ok) return;
    lvgl_port_lock(0);
    ui_data_set_string(source, value);
    lvgl_port_unlock();
}

bool ui_set_layout(uint8_t screen, const ui_layout_t *layout, char *err, size_t err_len)
{
    if (!s_ui_ok) {
        if (err && err_len > 0) {
            snprintf(err, err_len, "UI disabled (LCD init failed)");
        }
        return false;
    }
    if (screen >= UI_SCREEN_COUNT) {
        snprintf(err, err_len, "unknown screen %u", screen);
        return false;
    }
    if (!ui_layout_validate(layout, err, err_len)) {
        return false;
    }
    EXT_RAM_BSS_ATTR static ui_layout_t previous;  // ~2 KB, under the LVGL lock
    lvgl_port_lock(0);
    previous = s_layouts[screen];
    s_layouts[screen] = *layout;
    bool built = rebuild_screen(screen);
    if (!built) {
        // The old screen is still up: keep the layout it was built from, so
        // nothing stores a layout the pad cannot show
        s_layouts[screen] = previous;
        snprintf(err, err_len, "out of display memory");
    }
    lvgl_port_unlock();
    return built;
}

void ui_trigger_easter_egg(void)
{
    if (!s_ui_ok) return;
    // From the host (PlayAnimation UI_ANIM_EASTER_EGG, FREAKY67): never during or around a map
    if (runtime_get_state() != OPAD_STATE_IDLE) return;
    lvgl_port_lock(0);
    play_easter_egg();
    lvgl_port_unlock();
}

void ui_play_animation(uint8_t id, const char *grade)
{
    if (!s_ui_ok) return;
    lvgl_port_lock(0);
    if (id == 0) {
        ui_anim_stop();
    } else if (runtime_get_state() != OPAD_STATE_PLAYING && !easter_egg_is_active()) {
        ui_anim_play(id, grade);
    }
    lvgl_port_unlock();
}

static lv_obj_t *s_notice_box;

void ui_show_notice(const char *text)
{
    if (!s_ui_ok || !text) return;
    lvgl_port_lock(0);
    if (s_notice_box) {
        lv_obj_delete(s_notice_box);  // replaced by the new message
    }
    lv_obj_t *box = lv_obj_create(lv_layer_top());
    s_notice_box = box;
    lv_obj_set_size(box, lv_pct(92), LV_SIZE_CONTENT);
    lv_obj_align(box, LV_ALIGN_BOTTOM_MID, 0, -8);
    lv_obj_set_style_bg_color(box, lv_color_hex(0x7A1F1F), 0);
    lv_obj_set_style_bg_opa(box, LV_OPA_90, 0);
    lv_obj_set_style_border_width(box, 0, 0);
    lv_obj_set_style_radius(box, 8, 0);
    lv_obj_set_style_pad_all(box, 8, 0);
    lv_obj_remove_flag(box, LV_OBJ_FLAG_SCROLLABLE);
    lv_obj_t *label = lv_label_create(box);
    lv_obj_set_width(label, lv_pct(100));
    lv_label_set_long_mode(label, LV_LABEL_LONG_WRAP);
    lv_obj_set_style_text_color(label, lv_color_white(), 0);
    lv_obj_set_style_text_font(label, &lv_font_montserrat_14, 0);
    lv_label_set_text(label, text);
    lvgl_port_unlock();
}

void ui_clear_notice(void)
{
    if (!s_ui_ok) return;
    lvgl_port_lock(0);
    if (s_notice_box) {
        lv_obj_delete(s_notice_box);
        s_notice_box = NULL;
    }
    lvgl_port_unlock();
}

// ---- swipe feedback ------------------------------------------------------------------

#define SWIPE_ANIM_MS       400
#define SWIPE_ANIM_TRAVEL   28   // px moved in the swipe's direction

static lv_obj_t *s_swipe_box;    // on the top layer, hidden between swipes
static lv_obj_t *s_swipe_label;
static int s_swipe_dx;
static int s_swipe_dy;

// v: 0..1000 through the animation. Fully shown for the first 40 %, then fades
static void swipe_anim_cb(void *var, int32_t v)
{
    lv_obj_t *box = var;
    int32_t travel = SWIPE_ANIM_TRAVEL * v / 1000;
    lv_obj_set_style_translate_x(box, s_swipe_dx * travel, 0);
    lv_obj_set_style_translate_y(box, s_swipe_dy * travel, 0);
    int32_t opa = v < 400 ? LV_OPA_COVER : LV_OPA_COVER * (1000 - v) / 600;
    lv_obj_set_style_bg_opa(box, (lv_opa_t)(opa * 9 / 10), 0);
    lv_obj_set_style_text_opa(box, (lv_opa_t)opa, 0);
}

static void swipe_anim_done(lv_anim_t *a)
{
    lv_obj_add_flag((lv_obj_t *)a->var, LV_OBJ_FLAG_HIDDEN);
}

void ui_show_swipe(int dx, int dy, const char *symbol, const char *text)
{
    // Asleep: this touch is what wakes the screen, nothing to show it on yet
    if (!s_ui_ok || s_asleep || !text) return;
    lvgl_port_lock(0);
    if (!s_swipe_box) {
        s_swipe_box = lv_obj_create(lv_layer_top());
        lv_obj_set_size(s_swipe_box, LV_SIZE_CONTENT, LV_SIZE_CONTENT);
        lv_obj_align(s_swipe_box, LV_ALIGN_CENTER, 0, 0);
        lv_obj_set_style_bg_color(s_swipe_box, lv_color_hex(0x1E1E2E), 0);
        lv_obj_set_style_border_width(s_swipe_box, 0, 0);
        lv_obj_set_style_radius(s_swipe_box, 12, 0);
        lv_obj_set_style_pad_hor(s_swipe_box, 16, 0);
        lv_obj_set_style_pad_ver(s_swipe_box, 10, 0);
        lv_obj_remove_flag(s_swipe_box, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
        s_swipe_label = lv_label_create(s_swipe_box);
        lv_obj_set_style_text_color(s_swipe_label, lv_color_white(), 0);
        lv_obj_set_style_text_font(s_swipe_label, &lv_font_montserrat_24, 0);
    }
    lv_label_set_text_fmt(s_swipe_label, "%s  %s", symbol ? symbol : "", text);
    s_swipe_dx = dx;
    s_swipe_dy = dy;

    // A swipe during the previous one's fade restarts it
    lv_anim_delete(s_swipe_box, swipe_anim_cb);
    swipe_anim_cb(s_swipe_box, 0);
    lv_obj_remove_flag(s_swipe_box, LV_OBJ_FLAG_HIDDEN);

    lv_anim_t a;
    lv_anim_init(&a);
    lv_anim_set_var(&a, s_swipe_box);
    lv_anim_set_values(&a, 0, 1000);
    lv_anim_set_duration(&a, SWIPE_ANIM_MS);
    lv_anim_set_exec_cb(&a, swipe_anim_cb);
    lv_anim_set_completed_cb(&a, swipe_anim_done);
    lv_anim_start(&a);
    lvgl_port_unlock();
}
