#include "key_event.h"
#include "input/game_keys.h"
#include "input/latency_stats.h"
#include "input/press_log.h"
#include "input/key_counts.h"
#include "usb/usb_hid.h"
#include "ui/ui.h"
#include "esp_attr.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "driver/gpio.h"
#include "freertos/FreeRTOS.h"
#include <stdatomic.h>

// 64 bits without a lock on the ISR side (input/key_counts.h, F1-I4): a
// 64-bit atomic here took ESP-IDF's global atomic spinlock on every press.
// s_counts_lock is the readers' lock; the ISR never takes it.
static count64_t s_lifetime_presses[KEY_ID_COUNT];
static portMUX_TYPE s_counts_lock = portMUX_INITIALIZER_UNLOCKED;
// Presses in the current osu! attempt; zeroed by the host on every new play
static atomic_uint_least32_t s_map_presses[KEY_ID_COUNT];
static stamp64_t s_last_press_us[KEY_ID_COUNT];
static volatile bool s_reported[KEY_ID_COUNT];
// Bit k: key k+1 counts toward the total and tap rate (device config)
static volatile uint8_t s_game_keys = 0x03;

void key_event_init(void)
{
#if defined(CONFIG_OPAD_BENCH_DEBUG_GPIO)
    gpio_config_t dbg_io_conf = {
        .pin_bit_mask = (1ULL << CONFIG_OPAD_BENCH_DEBUG_GPIO_NUM),
        .mode = GPIO_MODE_OUTPUT,
        .pull_up_en = GPIO_PULLUP_DISABLE,
        .pull_down_en = GPIO_PULLDOWN_ENABLE,
        .intr_type = GPIO_INTR_DISABLE,
    };
    gpio_config(&dbg_io_conf);
    gpio_set_level(CONFIG_OPAD_BENCH_DEBUG_GPIO_NUM, 0);
    ESP_LOGI("key_event", "Debug GPIO initialized on pin %d", CONFIG_OPAD_BENCH_DEBUG_GPIO_NUM);
#endif
}

void IRAM_ATTR key_event_press_accepted(uint8_t key_index, int64_t t_us)
{
    if (key_index >= KEY_ID_COUNT) {
        return;
    }
    // Every key puts off the counters' flash write while it is being tapped
    stamp64_store(&s_last_press_us[key_index], t_us);
    // Only game keys are counted (DeviceConfig game_keys): any other key
    // types its key and nothing else
    if (!game_keys_counted(s_game_keys, key_index)) {
        return;
    }
    count64_inc(&s_lifetime_presses[key_index]);
    atomic_fetch_add_explicit(&s_map_presses[key_index], 1, memory_order_relaxed);
    press_log_push(key_index + 1, t_us);
}

void key_event_set_game_keys(uint8_t mask)
{
    s_game_keys = mask;
}

uint8_t key_event_game_keys(void)
{
    return s_game_keys;
}

void IRAM_ATTR key_event_report(uint8_t key_index, bool pressed, int64_t edge_us)
{
    if (key_index >= KEY_ID_COUNT) {
        return;
    }
    s_reported[key_index] = pressed;
    // HID report first; activity bookkeeping only after it is submitted
    switch (usb_hid_handle_key_event(key_index, pressed, edge_us)) {
    case USB_HID_SENT:
        latency_stats_record((uint32_t)(esp_timer_get_time() - edge_us));
        break;
    case USB_HID_DEFERRED:
        // Resent by the HID layer, which records the latency then
        latency_stats_record_deferred();
        break;
    case USB_HID_HOST_ABSENT:
        // The host reads nothing (unmounted or suspended): not the pad's wait
        break;
    }
#if defined(CONFIG_OPAD_BENCH_DEBUG_GPIO)
    gpio_set_level(CONFIG_OPAD_BENCH_DEBUG_GPIO_NUM, pressed ? 1 : 0);
#endif
    if (pressed) {
        ui_notify_activity();
    }
}

bool key_event_is_down(keypad_key_id_t key_id)
{
    return key_id < KEY_ID_COUNT && s_reported[key_id];
}

void key_event_get_lifetime_presses(uint64_t *key1_presses, uint64_t *key2_presses)
{
    portENTER_CRITICAL(&s_counts_lock);
    uint64_t k1 = count64_fold(&s_lifetime_presses[KEY_ID_1]);
    uint64_t k2 = count64_fold(&s_lifetime_presses[KEY_ID_2]);
    portEXIT_CRITICAL(&s_counts_lock);
    if (key1_presses) {
        *key1_presses = k1;
    }
    if (key2_presses) {
        *key2_presses = k2;
    }
}

void key_event_add_lifetime_presses(uint64_t key1_presses, uint64_t key2_presses)
{
    portENTER_CRITICAL(&s_counts_lock);
    count64_add(&s_lifetime_presses[KEY_ID_1], key1_presses);
    count64_add(&s_lifetime_presses[KEY_ID_2], key2_presses);
    portEXIT_CRITICAL(&s_counts_lock);
}

void key_event_get_map_presses(uint32_t *key1_presses, uint32_t *key2_presses)
{
    if (key1_presses) {
        *key1_presses = atomic_load_explicit(&s_map_presses[KEY_ID_1], memory_order_relaxed);
    }
    if (key2_presses) {
        *key2_presses = atomic_load_explicit(&s_map_presses[KEY_ID_2], memory_order_relaxed);
    }
}

void key_event_reset_map_presses(void)
{
    for (int k = 0; k < KEY_ID_COUNT; k++) {
        atomic_store_explicit(&s_map_presses[k], 0, memory_order_relaxed);
    }
}

uint64_t key_event_get_lifetime_key3(void)
{
    portENTER_CRITICAL(&s_counts_lock);
    uint64_t v = count64_fold(&s_lifetime_presses[KEY_ID_3]);
    portEXIT_CRITICAL(&s_counts_lock);
    return v;
}

void key_event_add_lifetime_key3(uint64_t presses)
{
    portENTER_CRITICAL(&s_counts_lock);
    count64_add(&s_lifetime_presses[KEY_ID_3], presses);
    portEXIT_CRITICAL(&s_counts_lock);
}

uint32_t key_event_get_map_key3(void)
{
    return atomic_load_explicit(&s_map_presses[KEY_ID_3], memory_order_relaxed);
}

int64_t key_event_get_last_press_us(keypad_key_id_t key_id)
{
    if (key_id >= KEY_ID_COUNT) {
        return 0;
    }
    return stamp64_load(&s_last_press_us[key_id]);
}
