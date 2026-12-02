#pragma once
// Host-test stand-in: an app slot the test can watch being erased and written
#include <stddef.h>
#include <stdint.h>
#include "esp_err.h"
typedef struct {
    uint32_t size;
    const char *label;
} esp_partition_t;
esp_err_t esp_partition_erase_range(const esp_partition_t *part, size_t offset, size_t size);
esp_err_t esp_partition_write(const esp_partition_t *part, size_t offset, const void *src, size_t size);
