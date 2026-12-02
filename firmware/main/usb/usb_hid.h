#pragma once

#include <stdbool.h>
#include <stdint.h>
#include "esp_err.h"

#ifdef __cplusplus
extern "C" {
#endif

/**
 * @brief Initialize USB HID Keyboard driver.
 */
esp_err_t usb_hid_init(void);

/**
 * @brief Check if USB HID interface is mounted and ready to transmit.
 */
bool usb_hid_is_ready(void);

/**
 * @brief Update configured HID keycodes for Key 1 and Key 2.
 */
void usb_hid_set_keycodes(uint8_t key1_code, uint8_t key2_code);

/**
 * @brief Update configured HID keycode for Key 3 (Touch Retry).
 */
/**
 * @brief Key 3's HID usage (0 = sends nothing) and the game keys (bit k = key
 * k+1), which choose the report key 3 rides on: never one another game key uses.
 * Refused (false) while key 3 is held, so a held key never changes; the keypad
 * task keeps it staged and calls again once key 3 is up. Core 0 key tasks only.
 */
bool usb_hid_set_key3(uint8_t key3_code, uint8_t game_keys);

/** @brief The key the touchscreen holds for Quick Retry (default '`'). */
void usb_hid_set_touch_retry_code(uint8_t code);

/**
 * @brief Set the touchscreen quick retry key state (pressed/released).
 */
void usb_hid_set_touch_retry(bool pressed);

/**
 * @brief Hold a key (0 = none) and modifiers from the touchscreen, in place of
 * whatever it held before. Touch task only. During a map it is only ever
 * Quick Retry (usb_hid_set_touch_retry).
 */
void usb_hid_set_touch_key(uint8_t keycode, uint8_t modifiers);

/**
 * @brief True once the host has the last usb_hid_set_touch_key change.
 */
bool usb_hid_touch_key_delivered(void);

/** What became of a key change handed to usb_hid_handle_key_event */
typedef enum {
    USB_HID_SENT = 0,       // went out at once
    USB_HID_DEFERRED,       // waits for the endpoint, resent and measured on completion
    USB_HID_HOST_ABSENT,    // host unconfigured or suspended: resent at resync, not measured
} usb_hid_result_t;

/**
 * @brief Submit a key's new state. Via key_event_report.
 */
usb_hid_result_t usb_hid_handle_key_event(uint8_t key_index, bool pressed, int64_t edge_us);

/**
 * @brief Resend every report's current state. Call from the TinyUSB task when
 * the host configures the device or resumes it from suspend.
 */
void usb_hid_resync(void);

#ifdef __cplusplus
}
#endif
