#include <stdio.h>
#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "tinyusb.h"
#include "tinyusb_default_config.h"

#include "boards/waveshare_esp32s3_touch_lcd_2/board.h"
#include "config/device_config.h"
#include "config/nvs_storage.h"
#include "input/keypad.h"
#include "input/touch_retry.h"
#include "input/module_monitor.h"
#include "input/latency_stats.h"
#include "usb/usb_descriptors.h"
#include "usb/usb_hid.h"
#include "usb/usb_cdc.h"
#include "ui/he_cal_engine.h"
#include "counters/counters.h"
#include "ui/ui.h"
#include "runtime/runtime.h"
#include "soc/rtc_cntl_reg.h"
#include "esp_ota_ops.h"
#include "ota/ota_usb.h"
#include "ota/ota_trial.h"
#include "protocol/protocol.h"
#include "ui/flash_anim.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "esp_heap_caps.h"
#include "tusb.h"
#include "diag/diag.h"
#include "input/he_backend.h"
#include "input/he_debug.h"
#include "input/mx_debug.h"
#include "input/he_cal.h"
#include "diag/ui_perf_test.h"
#include "diag/anim_test.h"
#include "diag/lottie_test.h"

static const char *TAG = "app_main";

/*
 * A freshly flashed image boots once as PENDING_VERIFY (opadctl writes it to
 * the other slot, see desktop/crates/opad-device/src/flash.rs, or the app
 * sends it over this connection, ota/ota_usb.c). ota_trial_step decides when
 * it is kept: once the host has configured USB, and for an image the app
 * installed also once the app's Hello was answered, so an image that boots
 * but never becomes a keyboard the app can still update is rolled back.
 * Giving up is a restart: the bootloader then boots the previous image. With
 * no host (a charger) nothing confirms it, and the next reset of any kind
 * (unplugging a bus-powered pad is one) rolls it back too: the bootloader
 * marks an image still PENDING_VERIFY at boot as aborted. A crash loop rolls
 * back the same way. Runs at the end of app_main, so everything has had its
 * chance to start.
 */
static void confirm_image_once_usb_works(void)
{
    bool expect_hello = ota_trial_take_expect_hello();  // asked once, at boot
    if (ota_running_image_confirmed()) {
        return;
    }
    ESP_LOGI(TAG, "New image: confirmed once the host configures USB%s",
             expect_hello ? " and the app says Hello" : "");
    int64_t talking_since_us = 0;  // first SETUP packet (tud_connected), not configured
    int64_t mounted_since_us = 0;  // configured and awake
    for (;;) {
        int64_t now = esp_timer_get_time();
        bool mounted = tud_mounted() && !tud_suspended();
        talking_since_us = !tud_connected() || mounted ? 0 : talking_since_us ? talking_since_us : now;
        mounted_since_us = !mounted ? 0 : mounted_since_us ? mounted_since_us : now;
        const ota_trial_input_t in = {
            .expect_hello = expect_hello,
            .hello = protocol_hello_answered(),
            .talking_us = talking_since_us ? now - talking_since_us + 1 : 0,
            .mounted_us = mounted_since_us ? now - mounted_since_us + 1 : 0,
        };
        ota_trial_action_t action = ota_trial_step(&in);
        if (action == OTA_TRIAL_CONFIRM) break;
        if (action == OTA_TRIAL_ROLLBACK) {
            ESP_LOGE(TAG, "%s: rolling back", mounted ? "The app never said Hello to this image"
                                                      : "The host never configured this image's USB");
            esp_restart();
        }
        vTaskDelay(pdMS_TO_TICKS(100));
    }
    esp_ota_mark_app_valid_cancel_rollback();
    ESP_LOGI(TAG, "OTA image marked valid");
}

static void usb_event_handler(tinyusb_event_t *event, void *arg)
{
    (void)arg;
    switch (event->id) {
    case TINYUSB_EVENT_ATTACHED:
        diag_record(DIAG_EVENT_HID_MOUNTED, 1 /* INFO */, 0, 0);
        usb_hid_resync();
        break;
#ifdef CONFIG_TINYUSB_RESUME_CALLBACK
    case TINYUSB_EVENT_RESUMED:
        usb_hid_resync();
        break;
#endif
    case TINYUSB_EVENT_DETACHED:
        diag_record(DIAG_EVENT_HID_UNMOUNTED, 1 /* INFO */, 0, 0);
        break;
#ifdef CONFIG_TINYUSB_SUSPEND_CALLBACK
    case TINYUSB_EVENT_SUSPENDED:
        diag_record(DIAG_EVENT_HID_SUSPENDED, 1 /* INFO */, 0, 0);
        // TinyUSB task, core 0: no NVS here, the runtime task writes
        counters_request_checkpoint();
        break;
#endif
    default:
        break;
    }
}

void app_main(void)
{
    // Clear any previous software bootloader download flag
    REG_WRITE(RTC_CNTL_OPTION1_REG, 0);

    diag_init();
    esp_reset_reason_t rst_reason = esp_reset_reason();
    diag_record(DIAG_EVENT_BOOT, 1 /* INFO */, (uint32_t)rst_reason, 0);

    ESP_LOGI(TAG, "========================================");
    ESP_LOGI(TAG, "  OPad ESP32-S3 Firmware v1.0.0         ");
    ESP_LOGI(TAG, "  Ultra Low-Latency Rhythm Gaming Keypad");
    ESP_LOGI(TAG, "========================================");

    // 1. NVS once for every module, then the device configuration from it (or
    // the defaults) (NON-FATAL)
    nvs_storage_init();
    device_config_init();
    device_config_data_t dev_cfg;
    device_config_get(&dev_cfg);

    // 1b. Which input module is on the carrier's connector (ID divider on GPIO8).
    // Hand-wired pads read as none and keep their configured pins.
    board_module_type_t module = board_detect_module();
    // Each module generation keeps its own HE calibration
    if (module == BOARD_MODULE_HE_V3) {
        he_cal_use_v3_store();
    }
    he_cal_init();
    bool he_v3 = module == BOARD_MODULE_HE_V3;
    // An MX V3 module on a cable the right way round has its keys 1 and 2 on
    // GPIO10/GPIO7, and key 3 on GPIO6
    bool mx_pins = module == BOARD_MODULE_MX_V3 && !board_boot_cable_reversed();
    // Modules this firmware cannot read keys from: their lines stay off. The
    // prototype modules never left the bench (one puts analog levels on the
    // key pins); an MX V3 on a turned-over cable has its keys on other pins
    bool prototype = module == BOARD_MODULE_PROTOTYPE;
    bool keys_unsupported = prototype || (module == BOARD_MODULE_MX_V3 && !mx_pins);
    if (mx_pins &&
        dev_cfg.key1_gpio == DEVICE_CONFIG_DEFAULT_KEY1_GPIO &&
        dev_cfg.key2_gpio == DEVICE_CONFIG_DEFAULT_KEY2_GPIO) {
        // The carrier routes the MX keys to GPIO10/GPIO7; the defaults are the
        // hand-wired pins. Pins someone chose themselves are left alone.
        ESP_LOGI(TAG, "MX module on the default hand-wired pins: moving keys to GPIO%d/GPIO%d",
                 BOARD_MX_KEY1_GPIO, BOARD_MX_KEY2_GPIO);
        dev_cfg.key1_gpio = BOARD_MX_KEY1_GPIO;
        dev_cfg.key2_gpio = BOARD_MX_KEY2_GPIO;
        device_config_set(&dev_cfg);
    } else if (he_v3) {
        ESP_LOGI(TAG, "Hall Effect module%s: three keys from its ADC over SPI",
                 board_boot_cable_reversed() ? " on a turned-over cable" : "");
    } else if (keys_unsupported) {
        ESP_LOGW(TAG, "%s: no key input for it (board test only)",
                 prototype ? "Prototype input module" : "MX V3 module on a turned-over cable");
    }

    keypad_config_t k_cfg = {
        .keycode1 = (uint8_t)dev_cfg.key1_usage,
        .keycode2 = (uint8_t)dev_cfg.key2_usage,
        .debounce_us = dev_cfg.debounce_us,
        .key1_gpio = (uint8_t)dev_cfg.key1_gpio,
        .key2_gpio = (uint8_t)dev_cfg.key2_gpio,
    };

    // 2. Initialize Keypad: switch GPIOs, usages and debouncing (FATAL if fails)
    key_event_init();
    if (module == BOARD_MODULE_MX_V3 && mx_pins) {
        ESP_ERROR_CHECK(keypad_set_key3_gpio(BOARD_MX3_KEY3_GPIO));
        ESP_LOGI(TAG, "MX V3 module: key 3 on GPIO%d", BOARD_MX3_KEY3_GPIO);
    }
    if (keys_unsupported) {
        // Before the ISR is armed: the prototype module's Hall sensors drive
        // analog levels on the key pins, so they stay off and no host config
        // re-arms them
        keypad_set_input_enabled(false);
        board_keys_set_analog(true);
    } else if (he_v3) {
        // The key pins are the module's SPI lines: the keypad never touches them
        keypad_set_input_enabled(false);
        board_keys_set_detached(true);
    }
    ESP_ERROR_CHECK(keypad_init(&k_cfg));
    keypad_config_t armed;
    keypad_get_config(&armed);
    if (armed.key1_gpio != k_cfg.key1_gpio || armed.key2_gpio != k_cfg.key2_gpio) {
        // keypad_init fell back to the default pins: the config the host is
        // shown must name the pins the keys are really on
        dev_cfg.key1_gpio = armed.key1_gpio;
        dev_cfg.key2_gpio = armed.key2_gpio;
        device_config_set(&dev_cfg);
    }

    // 4. Initialize USB HID Subsystem and install TinyUSB stack (FATAL if fails)
    ESP_ERROR_CHECK(usb_hid_init());

    ESP_LOGI(TAG, "Configuring TinyUSB Composite Stack (HID 1000Hz + CDC-ACM)...");
    usb_descriptors_init();
    tinyusb_config_t tusb_cfg = TINYUSB_DEFAULT_CONFIG();
    tusb_cfg.descriptor.device = &opad_usb_device_desc;
    tusb_cfg.descriptor.full_speed_config = opad_usb_config_desc;
    tusb_cfg.descriptor.string = opad_usb_string_desc;
    tusb_cfg.descriptor.string_count = STRID_COUNT;
#if (TUD_OPT_HIGH_SPEED)
    tusb_cfg.descriptor.high_speed_config = opad_usb_config_desc;
#endif
    // Core 0 with the key ISR and keypad task (the only higher priority), so HID
    // submits and USB completions never wait on the display or protocol on core 1
    tusb_cfg.task.xCoreID = 0;
    tusb_cfg.task.priority = configMAX_PRIORITIES - 2;
    tusb_cfg.event_cb = usb_event_handler;

    ESP_ERROR_CHECK(tinyusb_driver_install(&tusb_cfg));
    ESP_LOGI(TAG, "TinyUSB stack installed successfully (HID operational)");

    // Step ii complete: HID is now fully operational! Everything below is NON-FATAL.

#if defined(CONFIG_OPAD_BENCH_HID_ONLY)
    ESP_LOGW(TAG, "========================================");
    ESP_LOGW(TAG, "  BENCHMARK STAGE A: HID-ONLY MODE      ");
    ESP_LOGW(TAG, "  CDC, Runtime, and Display Disabled    ");
    ESP_LOGW(TAG, "========================================");

    // No CDC in this build and TinyUSB owns the USB PHY, so these lines only reach UART0
    while (1) {
        vTaskDelay(pdMS_TO_TICKS(10000));
        latency_stats_t stats;
        latency_stats_get(&stats);
        ESP_LOGI("bench", "STAGE A STATS: samples=%lu, p50=%lu us, p99=%lu us, p99.9=%lu us, max=%lu us, deferred=%lu",
                 (unsigned long)stats.samples,
                 (unsigned long)stats.p50_us,
                 (unsigned long)stats.p99_us,
                 (unsigned long)stats.p999_us,
                 (unsigned long)stats.max_us,
                 (unsigned long)stats.deferred_reports);
    }
#else

    // 5. Persistent NVS Lifetime Counters (NON-FATAL)
    // Keypad starts with RAM counters at 0. counters_init adds NVS values
    // (key_event_add_lifetime_presses) rather than overwriting, so any keypresses
    // that occurred between HID-ready and counters_init are preserved.
    // Before the protocol task: a HelloAck sent earlier would report
    // generation 1 and counts without NVS, which the host reconciles from
    esp_err_t err = counters_init();
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "counters_init failed: %s (continuing with RAM counters)", esp_err_to_name(err));
    }

    // 5b. USB CDC-ACM and protocol task (core 1), after the counters
    err = usb_cdc_start_task();
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "usb_cdc_start_task failed: %s (continuing)", esp_err_to_name(err));
    }

    if (he_v3) {
        // After TinyUSB: reports before the host configures USB are not
        // delivered. ADC1 stays with the module monitor's ID reads: the keys
        // come over SPI
        err = he_backend_start();
        if (err != ESP_OK) {
            ESP_LOGE(TAG, "he_backend_start failed: %s (keys stay off)", esp_err_to_name(err));
        }
    }

    // The calibration flow, screen or not: a headless HE pad still calibrates
    // from the app (ui/he_cal_engine.h). Nothing on an MX pad.
    err = he_cal_engine_start();
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "he_cal_engine_start failed: %s (an uncalibrated pad stays locked)", esp_err_to_name(err));
    }

    // 6. Runtime Supervisor and State Machine (core 1, NON-FATAL)
    err = runtime_init();
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "runtime_init failed: %s (continuing)", esp_err_to_name(err));
    }

#if !defined(CONFIG_OPAD_BENCH_NO_DISPLAY)
    // 7. Backlight PWM and Display UI (LVGL, core 1, NON-FATAL)
    // Dark until ui_init has initialised the panel, unless an update's last
    // frame is still up from before the restart
    err = board_backlight_init(flash_anim_resuming());
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "board_backlight_init failed: %s (continuing)", esp_err_to_name(err));
    }
    err = ui_init();
    if (err != ESP_OK) {
        diag_record(DIAG_EVENT_LCD_INIT_FAILED, 3 /* ERROR */, (uint32_t)err, 0);
        ESP_LOGE(TAG, "ui_init failed: %s (continuing in headless mode)", esp_err_to_name(err));
    } else if (keys_unsupported) {
        ui_show_notice(prototype
                           ? "Prototype input module.\nThis firmware cannot read its keys."
                           : "MX V3 module on a turned-over cable.\nThis firmware cannot read its keys.");
    }
    // HE debug firmware only, and after the display: its draw buffers need
    // DMA-capable internal RAM that the debug task would otherwise take first
    if (he_backend_running()) {
        he_debug_start();
    } else if (!keys_unsupported && !he_v3) {
        mx_debug_start();
    }
#ifdef CONFIG_OPAD_UI_PERF_TEST
    ui_perf_test_start();
#endif
#ifdef CONFIG_OPAD_ANIM_TEST
    anim_test_start();
#endif
#ifdef CONFIG_OPAD_LOTTIE_TEST
    lottie_test_start();
#endif

    // Apply brightness and sleep timeout to display & UI. Read again: the host
    // may have sent a config since dev_cfg was taken, and the keypad already
    // has whatever is current
    device_config_get(&dev_cfg);
    board_backlight_set((uint8_t)dev_cfg.brightness);
    ui_set_brightness((uint8_t)dev_cfg.brightness);
    ui_set_sleep_timeout(dev_cfg.sleep_s);

    // 8. Capacitive Touchscreen Quick Retry (core 1, NON-FATAL)
    err = touch_retry_init();
    if (err != ESP_OK) {
        ESP_LOGW(TAG, "touch_retry_init failed: %s (continuing without touch)", esp_err_to_name(err));
    }
#else
    ESP_LOGW(TAG, "BENCHMARK STAGE B: Display UI and Backlight Disabled");
#endif

    // 9. Input module swapped while powered: keys off, LCD notice (core 1, NON-FATAL).
    // Not on an MX pad: its ID is read once, at boot, and ADC1 is let go, so
    // nothing samples next to the key pins (GPIO8 sits between GPIO7 and
    // GPIO10) or can turn the keys off mid-map. Swap modules with USB out
    if (mx_pins) {
        board_module_id_release();
    } else {
        err = module_monitor_start();
        if (err != ESP_OK) {
            ESP_LOGE(TAG, "module_monitor_start failed: %s (continuing)", esp_err_to_name(err));
        }
    }

    // What every task and buffer above left of the internal RAM, the memory the
    // keys and USB run from; opadctl monitor shows it
    size_t internal_free = heap_caps_get_free_size(MALLOC_CAP_INTERNAL);
    size_t dma_block = heap_caps_get_largest_free_block(MALLOC_CAP_INTERNAL | MALLOC_CAP_DMA);
    diag_record(DIAG_EVENT_MEMORY, 1 /* INFO */, (uint32_t)internal_free, (uint32_t)dma_block);
    ESP_LOGI(TAG, "OPad initialized and ready (internal RAM free %u, largest DMA block %u)",
             (unsigned)internal_free, (unsigned)dma_block);
#endif
    confirm_image_once_usb_works();
}
