#pragma once
#include "esp_partition.h"
typedef enum {
    ESP_OTA_IMG_VALID = 2,
    ESP_OTA_IMG_PENDING_VERIFY = 1,
} esp_ota_img_states_t;
const esp_partition_t *esp_ota_get_running_partition(void);
const esp_partition_t *esp_ota_get_next_update_partition(const esp_partition_t *start_from);
esp_err_t esp_ota_get_state_partition(const esp_partition_t *part, esp_ota_img_states_t *state);
esp_err_t esp_ota_set_boot_partition(const esp_partition_t *part);
