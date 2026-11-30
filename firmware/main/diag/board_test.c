#include "board_test.h"
#include "input/keypad.h"
#include "input/he_backend.h"
#include "driver/gpio.h"
#include "esp_rom_sys.h"
#include "esp_log.h"
#include <stdio.h>

static const char *TAG = "board_test";

typedef struct {
    bool cable_reversed;
    he_adc_test_t *out;
} he_adc_args_t;

static void run_he_adc_test(void *arg)
{
    he_adc_args_t *a = arg;
    he_adc_test_run(a->cable_reversed, a->out);
}

esp_err_t board_test_run(board_test_result_t *out)
{
    if (!out) {
        return ESP_ERR_INVALID_ARG;
    }
    board_test_result_t r = {
        .boot_module = board_boot_module(),
        .module = BOARD_MODULE_NONE,
        .id_mv = -1,
        .id_loaded_mv = -1,
    };

    keypad_line_test_t lines;
    esp_err_t err = keypad_line_test(&lines);
    if (err != ESP_OK) {
        ESP_LOGW(TAG, "Key line test did not run: %s", esp_err_to_name(err));
        return err;
    }
    r.key1_gpio = lines.gpio[KEY_ID_1];
    r.key2_gpio = lines.gpio[KEY_ID_2];
    r.keys_enabled = lines.ran;
    if (lines.ran) {
        for (int i = 0; i < lines.count; i++) {
            uint64_t bit = 1ULL << lines.gpio[i];
            r.tested_gpios |= bit;
            if (lines.high_with_pullup[i]) {
                r.high_with_pullup |= bit;
            }
            if (lines.high_with_pulldown[i]) {
                r.high_with_pulldown |= bit;
            }
        }
    }

    // GPIO8 is never a key pin (not in KEY_GPIO_ALLOWED), so ID is always free
    board_read_module_id(&r.id_mv, &r.id_loaded_mv);
    r.module = board_module_from_id(r.id_mv, r.id_loaded_mv);

    r.cable_reversed = board_boot_cable_reversed();

    if (r.module == BOARD_MODULE_HE_V3) {
        r.he_adc_present = true;
        if (he_backend_running()) {
            // The keys read this ADC: release them, stop the stream, test, restart
            he_adc_args_t a = {.cable_reversed = r.cable_reversed, .out = &r.he_adc};
            esp_err_t perr = he_backend_run_paused(run_he_adc_test, &a);
            if (perr != ESP_OK) {
                r.he_adc = (he_adc_test_t){.status_after_reset = -1, .status_after_clear = -1, .status_end = -1};
                snprintf(r.he_adc.message, sizeof(r.he_adc.message), "key input busy: %s",
                         esp_err_to_name(perr));
            }
        } else if (lines.ran) {
            // CS is GPIO10: with the keys armed, selecting the ADC would press one
            snprintf(r.he_adc.message, sizeof(r.he_adc.message),
                     "key input is on: restart the pad");
            r.he_adc.status_after_reset = -1;
            r.he_adc.status_after_clear = -1;
            r.he_adc.status_end = -1;
        } else {
            he_adc_test_run(r.cable_reversed, &r.he_adc);
        }
    }

    ESP_LOGI(TAG, "Module %d (boot %d), ID %d mV / %d mV loaded, "
             "tested 0x%llx up 0x%llx down 0x%llx",
             r.module, r.boot_module, r.id_mv, r.id_loaded_mv,
             (unsigned long long)r.tested_gpios, (unsigned long long)r.high_with_pullup,
             (unsigned long long)r.high_with_pulldown);
    *out = r;
    return ESP_OK;
}
