#pragma once

#include <stdbool.h>
#include "esp_err.h"

#ifdef __cplusplus
extern "C" {
#endif

/**
 * @brief Bring up the NVS partition once at boot, before any module opens it:
 * nvs_flash_init(), erase and retry on NO_FREE_PAGES / NEW_VERSION_FOUND,
 * the diag events, and the osupad* -> opad* namespace copy (nvs_ns_migrate).
 * CONFIG_OPAD_TEST_FAIL_NVS makes it fail without touching flash. Non-fatal:
 * on failure config runs on defaults and the counters in RAM only.
 */
esp_err_t nvs_storage_init(void);

/** @brief True once nvs_storage_init() succeeded. */
bool nvs_storage_ready(void);

#ifdef __cplusplus
}
#endif
