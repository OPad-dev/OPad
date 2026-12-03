#pragma once

#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>
#include "esp_err.h"

#ifdef __cplusplus
extern "C" {
#endif

/**
 * @brief Check if host is connected over CDC (DTR line asserted).
 */
bool usb_cdc_is_connected(void);

/**
 * @brief Queue one whole frame on the USB CDC interface, or none of it.
 * Waits briefly for FIFO room. Writers on different tasks are serialised.
 * @param data Data buffer to transmit
 * @param len Length in bytes
 * @return len when queued, 0 when the frame was dropped
 */
size_t usb_cdc_write(const uint8_t *data, size_t len);

/**
 * @brief Start the core-1 task that handles incoming CDC data and the host protocol.
 */
esp_err_t usb_cdc_start_task(void);

#ifdef __cplusplus
}
#endif
