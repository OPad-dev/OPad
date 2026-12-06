#pragma once

#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>

#define DIAG_RING_SIZE 64

// Diagnostic Event IDs (§24.2, P2-1)
enum {
    DIAG_EVENT_NONE = 0,
    DIAG_EVENT_BOOT = 1,                 // arg0 = esp_reset_reason_t
    DIAG_EVENT_HID_MOUNTED = 2,
    DIAG_EVENT_HID_UNMOUNTED = 3,
    DIAG_EVENT_HID_SUSPENDED = 4,
    DIAG_EVENT_CDC_OPENED = 5,
    DIAG_EVENT_CDC_CLOSED = 6,
    DIAG_EVENT_NVS_INIT_FAILED = 7,      // arg0 = esp_err
    DIAG_EVENT_NVS_ERASED = 8,
    DIAG_EVENT_LCD_INIT_FAILED = 9,      // arg0 = esp_err
    // arg0 = message length; arg1 = DIAG_DECODE_* reason << 24 | HostToDevice
    // payload field number << 16 | byte offset where decoding stopped
    DIAG_EVENT_DECODE_FAILED = 10,
    DIAG_EVENT_FRAME_TOO_LARGE = 11,     // CDC bytes dropped: arg0 = count, arg1 = DIAG_FRAME_DROP_*
    // arg0 = 1: a SetConfig failed validation; DIAG_CONFIG_REJECTED_STORED_FIELDS:
    // stored config fields reset at boot, arg1 = DEVICE_CONFIG_FIELD_* bits;
    // otherwise the esp_err of a key pin move that failed
    DIAG_EVENT_CONFIG_REJECTED = 12,
    DIAG_EVENT_COUNTER_SYNC_REJECTED = 13, // arg0 = reason code
    DIAG_EVENT_LAYOUT_REJECTED = 14,     // arg0 = screen_id
    DIAG_EVENT_DEFERRED_WRITE_FLUSHED = 15, // arg0 = count
    DIAG_EVENT_DISPLAY_SLEEP = 16,
    DIAG_EVENT_DISPLAY_WAKE = 17,
    DIAG_EVENT_LATENCY_OUTLIER = 18,     // arg0 = latency_us, arg1 = count
    DIAG_EVENT_CDC_WRITE_DROPPED = 19,   // arg0 = expected, arg1 = written
    DIAG_EVENT_BUFFER_OVERFLOW = 20,     // arg0 = dropped_count
    DIAG_EVENT_UNKNOWN_HOST_MSG = 21,    // arg0 = field tag
    // Right after DIAG_EVENT_DECODE_FAILED: the message's first 8 bytes,
    // arg0 = bytes 0-3, arg1 = bytes 4-7 (byte 0 in the low byte; 0 past the end)
    DIAG_EVENT_DECODE_BYTES = 22,
    // Once, when the pad is up: arg0 = internal RAM free (bytes), arg1 = its
    // largest free DMA-capable block (bytes)
    DIAG_EVENT_MEMORY = 23,
    // At the end of a phase of a UI perf test build (CONFIG_OPAD_UI_PERF_TEST),
    // and when the boot clip or an update's clip ends (ui/flash_anim.c; an
    // update that restarts the pad takes its own with it):
    // arg0 = DIAG_UI_PERF_* << 16 | frames drawn,
    // arg1 = longest frame << 16 | average frame, both in 0.1 ms
    DIAG_EVENT_UI_PERF = 24,
    // A reboot into the ROM download bootloader (BOOTLOADER command or the
    // 1200-baud touch) refused outside IDLE: arg0 = opad_state_t
    DIAG_EVENT_BOOTLOADER_REFUSED = 25,
};

// DIAG_EVENT_CONFIG_REJECTED arg0 for stored fields reset at boot
#define DIAG_CONFIG_REJECTED_STORED_FIELDS 2

// DIAG_EVENT_UI_PERF phases
enum {
    DIAG_UI_PERF_IDLE = 0,
    DIAG_UI_PERF_SONG = 1,
    DIAG_UI_PERF_RESULT = 2,
    DIAG_UI_PERF_BOOT_CLIP = 3,    // frame: from one frame shown to the next
    DIAG_UI_PERF_UPDATE_CLIP = 4,
};

// DIAG_EVENT_DECODE_FAILED reason: nanopb's error message, as a code
enum {
    DIAG_DECODE_OTHER = 0,          // a message not listed here
    DIAG_DECODE_STRING_OVERFLOW = 1,
    DIAG_DECODE_ARRAY_OVERFLOW = 2,
    DIAG_DECODE_BYTES_OVERFLOW = 3,
    DIAG_DECODE_END_OF_STREAM = 4,
    DIAG_DECODE_WRONG_WIRE_TYPE = 5,
    DIAG_DECODE_INVALID_WIRE_TYPE = 6,
    DIAG_DECODE_VARINT_OVERFLOW = 7,
    DIAG_DECODE_SIZE_TOO_LARGE = 8,
    DIAG_DECODE_PARENT_TOO_SHORT = 9,
    DIAG_DECODE_INVALID_UTF8 = 10,
    DIAG_DECODE_ZERO_TAG = 11,
    DIAG_DECODE_IO_ERROR = 12,
    DIAG_DECODE_INVALID_UNION_TAG = 13,
};

// DIAG_EVENT_FRAME_TOO_LARGE arg1: why the bytes were dropped
enum {
    DIAG_FRAME_DROP_RESYNC = 0,  // skipped looking for a frame start (junk, impossible length)
    DIAG_FRAME_DROP_STALE = 1,   // partial frame the host stopped sending
    DIAG_FRAME_DROP_CRC = 2,     // checked frames whose CRC did not match (arg0 = frames)
};

typedef struct {
    uint32_t timestamp_ms;
    uint16_t event_id;
    uint8_t level;
    uint32_t arg0;
    uint32_t arg1;
} diag_entry_t;

void diag_init(void);
void diag_record(uint16_t event_id, uint8_t level, uint32_t arg0, uint32_t arg1);
size_t diag_drain(diag_entry_t *out_entries, size_t max_entries, uint32_t *out_dropped);
size_t diag_available(void);
