#include "runtime.h"
#include "counters/counters.h"
#include "counters/counter_sync_rules.h"
#include "input/keypad.h"
#include "input/key_event.h"
#include "input/he_cal.h"
#include "config/device_config.h"
#include "ui/ui_store.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "freertos/semphr.h"
#include "esp_timer.h"
#include "esp_log.h"
#include "esp_ota_ops.h"
#include "esp_system.h"
#include <stdatomic.h>

static const char *TAG = "runtime";

static atomic_int s_state = ATOMIC_VAR_INIT(OPAD_STATE_IDLE);
static int64_t s_boot_time_us = 0;
static int64_t s_cooldown_start_us = 0;
// A counters checkpoint that failed (NVS full) counts as a press, so the
// retry waits for the next quiet period instead of running every tick
static int64_t s_checkpoint_failed_us = 0;

static atomic_llong s_last_gameplay_us = ATOMIC_VAR_INIT(0);
static atomic_bool s_restart_requested = ATOMIC_VAR_INIT(false);

static const int64_t COOLDOWN_DURATION_US = 5000000; // 5 seconds
// Host streams gameplay at >=1 Hz; leave PLAYING if it stops (daemon/tosu died)
static const int64_t GAMEPLAY_TIMEOUT_US = 3000000; // 3 seconds

static void flush_layouts(void)
{
    esp_err_t err = ui_store_flush_dirty();
    if (err != ESP_OK) {
        ESP_LOGW(TAG, "Deferred layout write failed: %s (kept, retrying later)", esp_err_to_name(err));
    }
}

// A freshly flashed image is confirmed once a host configures USB (app_main.c);
// restarting before that would make the bootloader roll it back
static bool image_confirmed(void)
{
    esp_ota_img_states_t st;
    return esp_ota_get_state_partition(esp_ota_get_running_partition(), &st) != ESP_OK ||
           st != ESP_OTA_IMG_PENDING_VERIFY;
}

// Run last before a requested restart (runtime_request_restart_then)
static void (*volatile s_before_restart)(void);

// One saver at a time: the runtime task, and the CDC task before the ROM
// download reboot (usb_cdc.c)
static SemaphoreHandle_t s_save_lock;
static StaticSemaphore_t s_save_lock_buf;

static void save_lock(void)
{
    if (s_save_lock) {
        xSemaphoreTake(s_save_lock, portMAX_DELAY);
    }
}

static void save_unlock(void)
{
    if (s_save_lock) {
        xSemaphoreGive(s_save_lock);
    }
}

void runtime_save_state(void)
{
    save_lock();
    counters_checkpoint(true);
    device_config_flush();
    flush_layouts();
    he_cal_flush();
    save_unlock();
}

static void restart_now(void)
{
    ESP_LOGW(TAG, "Restarting (host request)");
    runtime_save_state();
    void (*before)(void) = s_before_restart;
    if (before) {
        before();
    }
    esp_restart();
}

static void runtime_supervisor_task(void *pvParameters)
{
    (void)pvParameters;
    ESP_LOGI(TAG, "Runtime supervisor task started");

    while (1) {
        vTaskDelay(pdMS_TO_TICKS(100));
        // IDLE: counters are never written in a map or its cooldown
        if (atomic_load(&s_restart_requested) && atomic_load(&s_state) == OPAD_STATE_IDLE &&
            image_confirmed()) {
            restart_now();
        }
        int64_t now = esp_timer_get_time();
        opad_state_t current = (opad_state_t)atomic_load(&s_state);

        if (current == OPAD_STATE_PLAYING) {
            if ((now - atomic_load(&s_last_gameplay_us)) >= GAMEPLAY_TIMEOUT_US) {
                ESP_LOGI(TAG, "No gameplay updates from host, leaving PLAYING");
                runtime_notify_gameplay(false);
            }
        } else if (current == OPAD_STATE_COOLDOWN) {
            if ((now - s_cooldown_start_us) >= COOLDOWN_DURATION_US) {
                atomic_store(&s_state, OPAD_STATE_IDLE);
                ESP_LOGI(TAG, "State transition: COOLDOWN -> IDLE");

                // Checkpoint dirty counters, config, and layouts safely now that gameplay has ended
                save_lock();
                counters_checkpoint(false);
                device_config_flush();
                flush_layouts();
                he_cal_flush();
                save_unlock();
            }
        } else if (current == OPAD_STATE_IDLE) {
            // A flash write stalls the key core, and with no daemon the pad
            // is IDLE all through a map: nothing is written on a timer while
            // any key is in use, only after COUNTERS_CHECKPOINT_QUIET_US
            // without a press (DEC-4)
            int64_t last_press[KEY_ID_COUNT + 1];
            for (int k = 0; k < KEY_ID_COUNT; k++) {
                last_press[k] = key_event_get_last_press_us((keypad_key_id_t)k);
            }
            save_lock();
            if (counters_keys_quiet(now, last_press, KEY_ID_COUNT)) {
                device_config_flush();
                flush_layouts();
                he_cal_flush();
            }
            last_press[KEY_ID_COUNT] = s_checkpoint_failed_us;
            // Host suspend (PC sleeping, possibly losing power) writes at once
            bool requested = counters_take_checkpoint_request();
            if (requested ||
                counters_checkpoint_due(counters_is_dirty(), now, last_press, KEY_ID_COUNT + 1)) {
                if (counters_checkpoint(false) != ESP_OK) {
                    s_checkpoint_failed_us = now;
                }
            }
            save_unlock();
        }
    }
}

esp_err_t runtime_init(void)
{
    s_boot_time_us = esp_timer_get_time();
    s_save_lock = xSemaphoreCreateMutexStatic(&s_save_lock_buf);

    // Core 1: counter checkpoints write NVS, which must stay away from the key/USB core
    BaseType_t res = xTaskCreatePinnedToCore(
        runtime_supervisor_task,
        "runtime_task",
        4096,
        NULL,
        tskIDLE_PRIORITY + 1,
        NULL,
        1
    );
    if (res != pdPASS) {
        ESP_LOGE(TAG, "Failed to create runtime supervisor task");
        return ESP_FAIL;
    }

    ESP_LOGI(TAG, "Runtime state machine initialized (Initial state: IDLE)");
    return ESP_OK;
}

opad_state_t runtime_get_state(void)
{
    return (opad_state_t)atomic_load(&s_state);
}

void runtime_request_restart(void)
{
    atomic_store(&s_restart_requested, true);
}

void runtime_request_restart_then(void (*before_restart)(void))
{
    s_before_restart = before_restart;
    atomic_store(&s_restart_requested, true);
}

void runtime_notify_gameplay(bool is_playing)
{
    opad_state_t current = (opad_state_t)atomic_load(&s_state);

    if (is_playing) {
        atomic_store(&s_last_gameplay_us, esp_timer_get_time());
        if (current != OPAD_STATE_PLAYING) {
            atomic_store(&s_state, OPAD_STATE_PLAYING);
            ESP_LOGI(TAG, "State transition: %d -> PLAYING", current);
            // A pin scan reconfigures GPIOs on the keypad task: not during a map
            keypad_detect_pin_cancel();
        }
    } else {
        if (current == OPAD_STATE_PLAYING) {
            s_cooldown_start_us = esp_timer_get_time();
            atomic_store(&s_state, OPAD_STATE_COOLDOWN);
            ESP_LOGI(TAG, "State transition: PLAYING -> COOLDOWN (5s window)");
        }
    }
}

uint32_t runtime_get_uptime_seconds(void)
{
    return (uint32_t)((esp_timer_get_time() - s_boot_time_us) / 1000000);
}
