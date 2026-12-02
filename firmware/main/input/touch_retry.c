#include "touch_retry.h"
#include "boards/waveshare_esp32s3_touch_lcd_2/board_pins.h"
#include "usb/usb_hid.h"
#include "usb/usb_media.h"
#include "input/gesture.h"
#include "input/touch_fsm.h"
#include "input/swipe_labels.h"
#include "input/he_backend.h"
#include "input/he_cal_runner.h"
#include "input/he_cal_touch_guard.h"
#include "ui/he_cal_engine.h"
#include "config/device_config.h"
#include "runtime/runtime.h"
#include "ui/ui.h"
#include "ui/core/ui_core.h"
#include "lvgl.h"
#include "esp_timer.h"
#include "driver/i2c_master.h"
#include "driver/gpio.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "esp_log.h"
#include <stdatomic.h>
#include <stdbool.h>

static const char *TAG = "touch_retry";

#define CST816_I2C_ADDR         0x15
#define CST816_I2C_PORT         I2C_NUM_0
#define CST816_I2C_FREQ_HZ      100000 // 100 kHz standard clock speed
#define CST816_I2C_TIMEOUT_MS   20

#define CST816_REG_TOUCH_NUM    0x02
#define CST816_REG_TOUCH_XH     0x03
#define CST816_REG_CHIP_ID      0xA7
#define CST816_REG_AUTO_SLEEP   0xFE

static volatile bool s_touch_pressed = false;
static he_cal_touch_guard_t s_cal_guard;
static TaskHandle_t s_touch_task = NULL;
static bool s_auto_sleep_disabled = false;
static i2c_master_bus_handle_t s_bus = NULL;
static i2c_master_dev_handle_t s_dev = NULL;

static esp_err_t cst816_read_reg(uint8_t reg, uint8_t *buf, size_t len)
{
    // Register pointer write with STOP, then a read from a fresh START (matching
    // the Waveshare driver)
    esp_err_t err = i2c_master_transmit(s_dev, &reg, 1, CST816_I2C_TIMEOUT_MS);
    if (err != ESP_OK) {
        // Fallback to repeated-start in case controller expects Sr
        return i2c_master_transmit_receive(s_dev, &reg, 1, buf, len, CST816_I2C_TIMEOUT_MS);
    }
    return i2c_master_receive(s_dev, buf, len, CST816_I2C_TIMEOUT_MS);
}

static esp_err_t cst816_write_reg(uint8_t reg, uint8_t val)
{
    uint8_t buf[2] = {reg, val};
    return i2c_master_transmit(s_dev, buf, sizeof(buf), CST816_I2C_TIMEOUT_MS);
}

static void cst816_disable_auto_sleep(void)
{
    esp_err_t err = cst816_write_reg(CST816_REG_AUTO_SLEEP, 0xFF);
    if (err == ESP_OK) {
        s_auto_sleep_disabled = true;
        ESP_LOGI(TAG, "CST816 auto-sleep disabled (dynamic active mode)");
    }
}

// Poll period while a touch is down (release detection; the release itself
// is TOUCH_RELEASE_READS "up" reads in a row, touch_fsm.h)
#define TOUCH_POLL_MS           10
// With no finger down the task sleeps on the INT edge; this is only a safety
// net for a miswired or silent INT line, so a held touch is still seen.
#define TOUCH_IDLE_CHECK_MS     1000

// The daemon sends HostStatus every second; this long without one and the pad
// can no longer tell a map from a menu
#define HOST_STATUS_TIMEOUT_US  3000000
// How long a swipe waits for the host to take a keyboard report, and the gap
// that keeps Alt (keyboard) ahead of the wheel (media interface) on the host
#define TOUCH_KEY_WAIT_MS       30
#define TOUCH_ORDER_GAP_MS      4
// How long a swipe's keyboard key stays down
#define TOUCH_KEY_TAP_MS        15

#define HID_MOD_LEFT_ALT        0x04
// Tapped before Alt is let go: Windows reads an Alt press and release with
// no key in between as "open the window menu" (SC_KEYMENU), which can make a
// game drop the next key. Nothing uses F24.
#define HID_KEY_F24             0x73

/*
 * Panel coordinates (portrait, 240 x 320) to the screen as the UI draws it
 * (landscape, 320 x 240; ui_port.c rotates with swap_xy + mirror_x), so "up"
 * is up as the pad is held.
 */
#define TOUCH_SWAP_XY           1
#define TOUCH_MIRROR_X          0
#define TOUCH_MIRROR_Y          1

static bool s_int_wakeup = false; // INT falling edge wakes the task

// Written by the protocol task, read here on every read while a finger is down
static atomic_llong s_host_seen_us = 0;     // last HostStatus with tosu connected, 0 = none
static atomic_bool s_osu_active = false;
// Swipe actions (swipe_action_t) and keys from the device config, one byte
// each in gesture_t order: up (bits 0-7), down, left, right
static atomic_uint s_swipe_actions = SWIPE_ACTION_VOLUME_UP | (SWIPE_ACTION_VOLUME_DOWN << 8) |
                                     (SWIPE_ACTION_PREV_TRACK << 16) | (SWIPE_ACTION_NEXT_TRACK << 24);
static atomic_uint s_swipe_keys = 0;
static atomic_uint s_swipe_mods = 0;

// The CST816 pulls INT low on a touch (held or pulsed, depending on mode); the
// edge just wakes the task, which confirms over I2C.
static void IRAM_ATTR touch_int_isr(void *arg)
{
    (void)arg;
    if (s_touch_task) {
        BaseType_t woken = pdFALSE;
        vTaskNotifyGiveFromISR(s_touch_task, &woken);
        portYIELD_FROM_ISR(woken);
    }
}

// The INT edge only wakes the idle task. While a finger is down the task
// polls, so INT is turned off: its pulses at the controller's report rate
// would otherwise run the GPIO ISR on core 0, where the shared ISR service
// lives with the key edges (F4-04). Back on after the release, with the
// notifications from before cleared; an INT already low then (a new touch
// that came first) wakes the task at once instead of waiting for an edge.
static void touch_int_while(bool down)
{
    if (down) {
        gpio_intr_disable(BOARD_TOUCH_INT_GPIO);
        return;
    }
    ulTaskNotifyTake(pdTRUE, 0);
    gpio_intr_enable(BOARD_TOUCH_INT_GPIO);
    if (gpio_get_level(BOARD_TOUCH_INT_GPIO) == 0) {
        xTaskNotifyGive(xTaskGetCurrentTaskHandle());
    }
}

// One sample: the active-low INT level or a non-zero touch count means down,
// a zero count up, and a failed read with INT high unknown.
#ifdef CONFIG_OPAD_HE_DEBUG
// HE debug firmware: I2C reads of the touch controller, finger or not
static volatile uint32_t s_debug_reads;
uint32_t touch_retry_debug_reads(void) { return s_debug_reads; }
bool touch_retry_debug_int_wakeup(void) { return s_int_wakeup; }
#endif

static touch_sample_t touch_read(void)
{
#ifdef CONFIG_OPAD_HE_DEBUG
    s_debug_reads++;  // touch task only
#endif
    touch_sample_t s = {0};
    bool int_active = (gpio_get_level(BOARD_TOUCH_INT_GPIO) == 0);

    // Touch count, then X and Y (12 bits each, the top nibble of XH/YH)
    uint8_t buf[5] = {0};
    esp_err_t err = cst816_read_reg(CST816_REG_TOUCH_NUM, buf, sizeof(buf));

    if (int_active || (err == ESP_OK && buf[0] > 0)) {
        s.read = TOUCH_READ_DOWN;
    } else {
        // INT may only pulse per report, so a failed read with INT high says
        // nothing: it must not count toward a release (touch_fsm.h)
        s.read = err == ESP_OK ? TOUCH_READ_UP : TOUCH_READ_UNKNOWN;
    }
    if (err == ESP_OK && buf[0] > 0) {
        int16_t px = (int16_t)(((buf[1] & 0x0F) << 8) | buf[2]);
        int16_t py = (int16_t)(((buf[3] & 0x0F) << 8) | buf[4]);
#if TOUCH_SWAP_XY
        int16_t t = px;
        px = py;
        py = t;
#endif
#if TOUCH_MIRROR_X
        px = (int16_t)(UI_SCREEN_W - 1 - px);
#endif
#if TOUCH_MIRROR_Y
        py = (int16_t)(UI_SCREEN_H - 1 - py);
#endif
        s.x = px;
        s.y = py;
        s.has_pos = true;
    }
    if (s.read == TOUCH_READ_DOWN && !s_auto_sleep_disabled) {
        cst816_disable_auto_sleep();
    }
    return s;
}

static touch_mode_t touch_mode_now(void)
{
    int64_t seen = atomic_load(&s_host_seen_us);
    if (seen == 0 || esp_timer_get_time() - seen > HOST_STATUS_TIMEOUT_US) {
        return TOUCH_MODE_RETRY;
    }
    return runtime_get_state() == OPAD_STATE_PLAYING ? TOUCH_MODE_PLAY : TOUCH_MODE_MENU;
}

static void wait_touch_key_delivered(void)
{
    for (int i = 0; i < TOUCH_KEY_WAIT_MS && !usb_hid_touch_key_delivered(); i++) {
        vTaskDelay(pdMS_TO_TICKS(1));
    }
}

// Menus only: a keyboard key with its modifiers, pressed and released. The
// modifiers go down first and come up last, as from a keyboard.
static void tap_keyboard_key(uint8_t key, uint8_t mods)
{
    // s_cal_guard stays busy throughout this sequence and release_alt.
    if (mods) {
        usb_hid_set_touch_key(0, mods);
        wait_touch_key_delivered();
    }
    usb_hid_set_touch_key(key, mods);
    wait_touch_key_delivered();
    vTaskDelay(pdMS_TO_TICKS(TOUCH_KEY_TAP_MS));
    if (mods) {
        usb_hid_set_touch_key(0, mods);
        wait_touch_key_delivered();
    }
    usb_hid_set_touch_key(0, 0);
}

/*
 * One volume step. Goes to osu! when the host says it is in front (Windows)
 * or running (Linux, osu!lazer): Alt+wheel in menus, where a plain wheel
 * scrolls song select; the plain wheel during a map, so the keyboard report
 * never carries Alt next to K1/K2. Otherwise the system volume.
 * *alt_held: Alt stays down for the rest of the touch once a menu volume swipe
 * pressed it, so a long drag is one Alt press with several wheel notches.
 */
static const char *step_volume(bool up, bool playing, bool *alt_held)
{
    bool osu = atomic_load(&s_osu_active);
    if (osu && playing) {
        usb_media_wheel(up ? 1 : -1);
    } else if (osu) {
        if (!*alt_held) {
            usb_hid_set_touch_key(0, HID_MOD_LEFT_ALT);
            wait_touch_key_delivered();
            vTaskDelay(pdMS_TO_TICKS(TOUCH_ORDER_GAP_MS));
            *alt_held = true;
        }
        usb_media_wheel(up ? 1 : -1);
    } else {
        usb_media_consumer_tap(up ? USB_MEDIA_VOLUME_UP : USB_MEDIA_VOLUME_DOWN);
    }
    return osu ? (up ? "osu! Vol +" : "osu! Vol -") : (up ? "Vol +" : "Vol -");
}

static const char *icon_symbol(swipe_icon_t icon)
{
    switch (icon) {
    case SWIPE_ICON_SHUFFLE:    return LV_SYMBOL_SHUFFLE;
    case SWIPE_ICON_LIST:       return LV_SYMBOL_LIST;
    case SWIPE_ICON_BARS:       return LV_SYMBOL_BARS;
    case SWIPE_ICON_LEFT:       return LV_SYMBOL_LEFT;
    case SWIPE_ICON_RIGHT:      return LV_SYMBOL_RIGHT;
    case SWIPE_ICON_UP:         return LV_SYMBOL_UP;
    case SWIPE_ICON_DOWN:       return LV_SYMBOL_DOWN;
    case SWIPE_ICON_DIRECTORY:  return LV_SYMBOL_DIRECTORY;
    case SWIPE_ICON_BACKSPACE:  return LV_SYMBOL_BACKSPACE;
    case SWIPE_ICON_OK:         return LV_SYMBOL_OK;
    case SWIPE_ICON_CLOSE:      return LV_SYMBOL_CLOSE;
    case SWIPE_ICON_ENVELOPE:   return LV_SYMBOL_ENVELOPE;
    case SWIPE_ICON_BELL:       return LV_SYMBOL_BELL;
    case SWIPE_ICON_SETTINGS:   return LV_SYMBOL_SETTINGS;
    case SWIPE_ICON_IMAGE:      return LV_SYMBOL_IMAGE;
    case SWIPE_ICON_VIDEO:      return LV_SYMBOL_VIDEO;
    case SWIPE_ICON_AUDIO:      return LV_SYMBOL_AUDIO;
    case SWIPE_ICON_DOWNLOAD:   return LV_SYMBOL_DOWNLOAD;
    case SWIPE_ICON_HOME:       return LV_SYMBOL_HOME;
    case SWIPE_ICON_EYE_OPEN:   return LV_SYMBOL_EYE_OPEN;
    case SWIPE_ICON_EYE_CLOSE:  return LV_SYMBOL_EYE_CLOSE;
    case SWIPE_ICON_TINT:       return LV_SYMBOL_TINT;
    case SWIPE_ICON_REFRESH:    return LV_SYMBOL_REFRESH;
    case SWIPE_ICON_KEYBOARD:
    default:                    return LV_SYMBOL_KEYBOARD;
    }
}

// Runs a swipe's action. Returns the label to show, NULL for nothing done.
static const char *run_swipe_action(uint8_t action, uint8_t key, uint8_t mods, bool playing,
                                    bool *alt_held, const char **symbol)
{
    switch (action) {
    case SWIPE_ACTION_VOLUME_UP:
        *symbol = LV_SYMBOL_VOLUME_MAX;
        return step_volume(true, playing, alt_held);
    case SWIPE_ACTION_VOLUME_DOWN:
        *symbol = LV_SYMBOL_VOLUME_MID;
        return step_volume(false, playing, alt_held);
    case SWIPE_ACTION_PREV_TRACK:
        usb_media_consumer_tap(USB_MEDIA_PREV_TRACK);
        *symbol = LV_SYMBOL_PREV;
        return "Previous";
    case SWIPE_ACTION_NEXT_TRACK:
        usb_media_consumer_tap(USB_MEDIA_NEXT_TRACK);
        *symbol = LV_SYMBOL_NEXT;
        return "Next";
    case SWIPE_ACTION_PLAY_PAUSE:
        usb_media_consumer_tap(USB_MEDIA_PLAY_PAUSE);
        *symbol = LV_SYMBOL_PLAY;
        return "Play/Pause";
    case SWIPE_ACTION_MUTE:
        usb_media_consumer_tap(USB_MEDIA_MUTE);
        *symbol = LV_SYMBOL_MUTE;
        return "Mute";
    case SWIPE_ACTION_KEY:
        // The keyboard report carries only K1, K2 and Quick Retry during a map
        if (playing || key == 0) {
            return NULL;
        }
        tap_keyboard_key(key, mods);
        {
            // Touch task only, and ui_show_swipe copies the text
            static char name[16];
            swipe_label_t l = swipe_label_for(key, mods, name, sizeof(name));
            *symbol = icon_symbol(l.icon);
            return l.label;
        }
    default:
        return NULL;
    }
}

/*
 * One swipe step in direction g. repeat: not the touch's first step (a long
 * vertical drag steps every GESTURE_SWIPE_PX). Volume repeats; every other
 * action fires once per touch.
 */
static void handle_swipe(gesture_t g, touch_mode_t mode, bool repeat, bool *alt_held)
{
    bool playing = (mode == TOUCH_MODE_PLAY);
    unsigned shift = 8u * (unsigned)(g - GESTURE_UP);
    uint8_t action = (uint8_t)(atomic_load(&s_swipe_actions) >> shift);
    uint8_t key = (uint8_t)(atomic_load(&s_swipe_keys) >> shift);
    uint8_t mods = (uint8_t)(atomic_load(&s_swipe_mods) >> shift);
    if (repeat && action != SWIPE_ACTION_VOLUME_UP && action != SWIPE_ACTION_VOLUME_DOWN) {
        return;
    }

    const char *symbol = NULL;
    const char *text = run_swipe_action(action, key, mods, playing, alt_held, &symbol);
    ESP_LOGI(TAG, "Swipe %d -> %s", (int)g, text ? text : "nothing");
    // Gameplay draws nothing extra. The feedback moves the way the finger did.
    if (text && !playing) {
        int dx = g == GESTURE_LEFT ? -1 : g == GESTURE_RIGHT ? 1 : 0;
        int dy = g == GESTURE_UP ? -1 : g == GESTURE_DOWN ? 1 : 0;
        ui_show_swipe(dx, dy, symbol, text);
    }
}

// Lets go of Alt after the wheel notches it was held for have reached the host
static void release_alt(void)
{
    usb_media_wait_ready(TOUCH_KEY_WAIT_MS);
    vTaskDelay(pdMS_TO_TICKS(TOUCH_ORDER_GAP_MS));
    usb_hid_set_touch_key(HID_KEY_F24, HID_MOD_LEFT_ALT);
    wait_touch_key_delivered();
    usb_hid_set_touch_key(0, HID_MOD_LEFT_ALT);
    wait_touch_key_delivered();
    usb_hid_set_touch_key(0, 0);
}

// Quick Retry pressed and released at once: a tap during a map that ended
// before it could count as a hold
static void tap_retry(void)
{
    usb_hid_set_touch_retry(true);
    wait_touch_key_delivered();
    usb_hid_set_touch_retry(false);
}

// Runs what one touch_fsm_step asked for, in the order touch_fsm.h lists
static void run_actions(const touch_actions_t *a, touch_fsm_t *f)
{
    if (a->clear_key) {
        usb_hid_set_touch_key(0, 0);
    }
    if (a->retry_release) {
        usb_hid_set_touch_retry(false);
        ESP_LOGI(TAG, "Touch up -> Quick Retry released");
    }
    for (uint8_t i = 0; i < a->swipe_count; i++) {
        handle_swipe(a->swipes[i].g, a->swipe_mode, a->swipes[i].repeat, &f->alt_held);
    }
    if (a->retry_press) {
        usb_hid_set_touch_retry(true);
        ESP_LOGI(TAG, "Touch %s -> Quick Retry pressed ('`')", a->activity ? "down" : "held");
    }
    if (a->retry_tap) {
        tap_retry();
        ESP_LOGI(TAG, "Touch tap -> Quick Retry pressed and released");
    }
    if (a->release_alt) {
        release_alt();
    }
    if (a->touch_end) {
        // The button callback can start calibration on this release
        he_cal_touch_end(&s_cal_guard);
    }
    if (a->cal_sample) {
        he_cal_engine_touch_sample(a->cal_down, a->cal_x, a->cal_y);
    }
    if (a->activity) {
        ui_notify_activity();
    }
}

static void touch_retry_task(void *arg)
{
    (void)arg;
    ESP_LOGI(TAG, "Touch task running on core %d (%s, INT: GPIO%d)",
             xPortGetCoreID(), s_int_wakeup ? "INT wake, 100 Hz while down" : "100 Hz poll",
             BOARD_TOUCH_INT_GPIO);

    static touch_fsm_t fsm;
    touch_fsm_init(&fsm);

    while (1) {
        bool was_down = touch_fsm_is_down(&fsm);
        if (!was_down) {
            // Idle: no I2C traffic and no CPU until INT fires (or the safety
            // interval passes). Without an ISR this is the old 100 Hz poll.
            ulTaskNotifyTake(pdTRUE, pdMS_TO_TICKS(s_int_wakeup ? TOUCH_IDLE_CHECK_MS : TOUCH_POLL_MS));
        } else {
            // Down: poll for the release (INT may only pulse per report, so
            // the touch count is what keeps the key held) and follow the finger
            vTaskDelay(pdMS_TO_TICKS(TOUCH_POLL_MS));
        }
        touch_sample_t s = touch_read();
        bool cal_gate;
        if (!was_down) {
            if (s.read != TOUCH_READ_DOWN) {
                continue; // spurious edge, or the safety check found nothing
            }
            s_touch_pressed = true;
            bool start_reserved = he_cal_touch_begin(&s_cal_guard);
            cal_gate = start_reserved ||
                       he_cal_suppress_input(he_backend_is_locked(), he_backend_is_calibrating());
        } else {
            cal_gate = he_cal_suppress_input(he_backend_is_locked(), he_backend_is_calibrating());
        }
        touch_actions_t actions;
        touch_fsm_step(&fsm, &s, esp_timer_get_time(), touch_mode_now(), cal_gate, &actions);
        bool down = touch_fsm_is_down(&fsm);
        s_touch_pressed = down;
        run_actions(&actions, &fsm);
        if (s_int_wakeup && down != was_down) {
            touch_int_while(down);
        }
    }
}

void touch_retry_set_host_status(bool tosu_connected, bool osu_active)
{
    // Without tosu the host cannot say when a map is played either
    atomic_store(&s_host_seen_us, tosu_connected ? esp_timer_get_time() : 0);
    atomic_store(&s_osu_active, osu_active);
}

void touch_retry_set_swipe_actions(const uint8_t actions[4], const uint8_t keys[4],
                                   const uint8_t mods[4])
{
    unsigned a = 0;
    unsigned k = 0;
    unsigned m = 0;
    for (unsigned i = 0; i < 4; i++) {
        a |= (unsigned)actions[i] << (8 * i);
        k |= (unsigned)keys[i] << (8 * i);
        m |= (unsigned)mods[i] << (8 * i);
    }
    atomic_store(&s_swipe_actions, a);
    atomic_store(&s_swipe_keys, k);
    atomic_store(&s_swipe_mods, m);
}

esp_err_t touch_retry_init(void)
{
    // 1. Configure INT pin as input with pull-up
    gpio_config_t int_cfg = {
        .pin_bit_mask = (1ULL << BOARD_TOUCH_INT_GPIO),
        .mode = GPIO_MODE_INPUT,
        .pull_up_en = GPIO_PULLUP_ENABLE,
        .pull_down_en = GPIO_PULLDOWN_DISABLE,
        .intr_type = GPIO_INTR_NEGEDGE,
    };
    esp_err_t err = gpio_config(&int_cfg);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "Failed to configure INT GPIO%d: %s", BOARD_TOUCH_INT_GPIO, esp_err_to_name(err));
    } else {
        // Same shared ISR service the keypad uses (already installed is fine).
        // If any of this fails the task falls back to polling.
        err = gpio_install_isr_service(ESP_INTR_FLAG_IRAM);
        if (err == ESP_OK || err == ESP_ERR_INVALID_STATE) {
            err = gpio_isr_handler_add(BOARD_TOUCH_INT_GPIO, touch_int_isr, NULL);
        }
        if (err == ESP_OK) {
            s_int_wakeup = true;
        } else {
            ESP_LOGW(TAG, "INT wake unavailable (%s); polling at 100 Hz instead", esp_err_to_name(err));
        }
    }

    // 2. Configure I2C bus
    i2c_master_bus_config_t bus_cfg = {
        .i2c_port = CST816_I2C_PORT,
        .sda_io_num = BOARD_I2C_SDA_GPIO,
        .scl_io_num = BOARD_I2C_SCL_GPIO,
        .clk_source = I2C_CLK_SRC_DEFAULT,
        .glitch_ignore_cnt = 7,
        .flags.enable_internal_pullup = true,
    };
    err = i2c_new_master_bus(&bus_cfg, &s_bus);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "i2c_new_master_bus failed: %s", esp_err_to_name(err));
        return err;
    }

    i2c_device_config_t dev_cfg = {
        .dev_addr_length = I2C_ADDR_BIT_LEN_7,
        .device_address = CST816_I2C_ADDR,
        .scl_speed_hz = CST816_I2C_FREQ_HZ,
    };
    err = i2c_master_bus_add_device(s_bus, &dev_cfg, &s_dev);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "i2c_master_bus_add_device failed: %s", esp_err_to_name(err));
        return err;
    }

#if CONFIG_OPAD_DEBUG_I2C_SCAN
    // 3. Scan I2C bus to discover devices (debug only: up to ~1.3 s of boot)
    ESP_LOGI(TAG, "Scanning I2C bus (SDA: GPIO%d, SCL: GPIO%d)...", BOARD_I2C_SDA_GPIO, BOARD_I2C_SCL_GPIO);
    int devices_found = 0;
    for (uint16_t addr = 1; addr < 127; addr++) {
        if (i2c_master_probe(s_bus, addr, 10) == ESP_OK) {
            ESP_LOGI(TAG, " - Found I2C device at 0x%02X", addr);
            devices_found++;
        }
    }
    ESP_LOGI(TAG, "I2C scan complete (%d devices found)", devices_found);
#endif

    // 4. Try reading CST816 Chip ID
    uint8_t chip_id = 0;
    esp_err_t id_err = cst816_read_reg(CST816_REG_CHIP_ID, &chip_id, 1);
    if (id_err == ESP_OK) {
        ESP_LOGI(TAG, "CST816 Touch Controller detected! Chip ID: 0x%02X", chip_id);
    } else {
        ESP_LOGI(TAG, "CST816 touch controller standby/idle on boot (INT=GPIO%d, INT level=%d)",
                 BOARD_TOUCH_INT_GPIO, gpio_get_level(BOARD_TOUCH_INT_GPIO));
    }

    // Try disabling auto-sleep upfront
    cst816_disable_auto_sleep();

    // 5. The task is pinned to core 1, away from the keypad task and TinyUSB.
    // The INT interrupt itself runs on core 0 (the shared GPIO ISR service),
    // so it is only enabled while no finger is down (touch_int_while).
    BaseType_t res = xTaskCreatePinnedToCore(
        touch_retry_task,
        "touch_retry",
        3072,
        NULL,
        2, // Low priority
        &s_touch_task,
        1  // Core 1
    );

    if (res != pdPASS) {
        ESP_LOGE(TAG, "Failed to create touch_retry task");
        return ESP_FAIL;
    }

    ESP_LOGI(TAG, "Touch Retry initialized (I2C SDA:%d, SCL:%d, INT:%d, Address:0x%02X)",
             BOARD_I2C_SDA_GPIO, BOARD_I2C_SCL_GPIO, BOARD_TOUCH_INT_GPIO, CST816_I2C_ADDR);
    return ESP_OK;
}

bool touch_retry_is_pressed(void)
{
    return s_touch_pressed;
}

bool touch_retry_reserve_calibration(void)
{
    return he_cal_touch_reserve_start(&s_cal_guard);
}

void touch_retry_finish_calibration_start(void)
{
    he_cal_touch_finish_start(&s_cal_guard);
}
