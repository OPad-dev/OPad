#pragma once
// Host-test stand-in: one partition whose bytes the test writes, mapped in place
#include <stddef.h>
#include <stdint.h>
#include "esp_err.h"
typedef int esp_partition_type_t;
typedef int esp_partition_subtype_t;
typedef int esp_partition_mmap_handle_t;
typedef enum { ESP_PARTITION_MMAP_DATA } esp_partition_mmap_memory_t;
typedef struct {
    uint32_t size;
    const char *label;
} esp_partition_t;
const esp_partition_t *esp_partition_find_first(esp_partition_type_t type, esp_partition_subtype_t subtype,
                                                const char *label);
esp_err_t esp_partition_mmap(const esp_partition_t *part, size_t offset, size_t size,
                             esp_partition_mmap_memory_t memory, const void **out_ptr,
                             esp_partition_mmap_handle_t *out_handle);
void esp_partition_munmap(esp_partition_mmap_handle_t handle);
