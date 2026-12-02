#include "config/nvs_storage.h"
#include "config/nvs_ns.h"
#include "diag/diag.h"
#include "nvs_flash.h"
#include "esp_log.h"

static const char *TAG = "nvs_storage";
static bool s_ready = false;

esp_err_t nvs_storage_init(void)
{
#if defined(CONFIG_OPAD_TEST_FAIL_NVS)
    ESP_LOGW(TAG, "FORCED NVS FAILURE (OPAD_TEST_FAIL_NVS active)");
    diag_record(DIAG_EVENT_NVS_INIT_FAILED, 3 /* ERROR */, (uint32_t)ESP_FAIL, 0);
    return ESP_FAIL;
#endif

    esp_err_t err = nvs_flash_init();
    if (err == ESP_ERR_NVS_NEW_VERSION_FOUND) {
        // Written by a firmware built with a newer ESP-IDF NVS format: this is
        // an older image (an update that rolled back, or a downgrade). Erasing
        // would lose the counters, owner and calibration the newer one keeps
        // using, so run from RAM and leave NVS as it is (review F7-10).
        ESP_LOGE(TAG, "NVS was written by a newer firmware: not touching it (RAM-only this boot)");
        diag_record(DIAG_EVENT_NVS_INIT_FAILED, 3 /* ERROR */, (uint32_t)err, 0);
        return err;
    }
    if (err == ESP_ERR_NVS_NO_FREE_PAGES) {
        ESP_LOGW(TAG, "Erasing corrupted/outdated NVS flash...");
        diag_record(DIAG_EVENT_NVS_ERASED, 2 /* WARN */, 0, 0);
        err = nvs_flash_erase();
        if (err == ESP_OK) {
            err = nvs_flash_init();
        }
    }
    if (err != ESP_OK) {
        diag_record(DIAG_EVENT_NVS_INIT_FAILED, 3 /* ERROR */, (uint32_t)err, 0);
        ESP_LOGE(TAG, "NVS flash init failed: %s (config defaults, RAM-only counters)", esp_err_to_name(err));
        return err;
    }
    // Before any module opens its namespace: bring them to their opad names
    nvs_ns_migrate();
    s_ready = true;
    return ESP_OK;
}

bool nvs_storage_ready(void)
{
    return s_ready;
}
