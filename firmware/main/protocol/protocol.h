#pragma once

#include <stdbool.h>
#include <stdint.h>
#include "esp_err.h"
#include "protocol/opad.pb.h"

#ifdef __cplusplus
extern "C" {
#endif

/**
 * @brief Encode a DeviceToHost message as one frame in the host's framing
 * (frame_parser.h: a 4-byte header, then the payload, then a CRC-16 on
 * checked frames).
 * @param msg Source message struct
 * @param out_buf Destination buffer (a whole frame: header, payload, CRC)
 * @param max_len Size of destination buffer
 * @param out_len Total bytes written (the whole frame)
 */
esp_err_t protocol_encode_device_message(const opad_DeviceToHost *msg, uint8_t *out_buf, size_t max_len, size_t *out_len);

/**
 * @brief Decode a HostToDevice protobuf message from raw payload bytes.
 * @param payload Pointer to raw protobuf bytes (the frame's payload, without
 *        its header or CRC)
 * @param payload_len Length of payload bytes
 * @param out_msg Target decoded message struct
 */
bool protocol_decode_host_message(const uint8_t *payload, size_t payload_len, opad_HostToDevice *out_msg);

/**
 * @brief Feed raw incoming serial CDC bytes into the protocol framing state machine.
 * When a complete frame is received, it decodes and executes the message handler.
 * @param data Received bytes from CDC
 * @param len Number of received bytes
 */
void protocol_feed_cdc_bytes(const uint8_t *data, size_t len);

/**
 * @brief Reset the RX framing buffer (called on CDC disconnect or framing reset).
 */
void protocol_reset_rx(void);

/**
 * @brief True when no partial frame is buffered (the next byte starts a new frame).
 */
bool protocol_rx_idle(void);

/**
 * @brief Send current DeviceStatus to host over CDC.
 */
esp_err_t protocol_send_status(void);

/**
 * @brief Send HelloAck response to host over CDC.
 */
esp_err_t protocol_send_hello_ack(uint32_t seq);

/** A host's Hello was answered since boot (any task). */
bool protocol_hello_answered(void);

/**
 * @brief Send ConfigAck response to host over CDC.
 */
esp_err_t protocol_send_config_ack(uint32_t seq, bool success, const char *msg);

/**
 * @brief Report the result of a SetLayout / reset_layout request.
 */
esp_err_t protocol_send_layout_ack(uint32_t seq, uint32_t screen, bool success, const char *msg);

/**
 * @brief Send CounterSyncResponse to host over CDC.
 */
esp_err_t protocol_send_counter_sync_resp(uint32_t seq, bool success, const char *msg);

/**
 * @brief Report the result of a detect_pin request.
 */
esp_err_t protocol_send_detect_pin_resp(uint32_t seq, uint32_t key_id, uint32_t gpio, bool success);

/**
 * @brief Run the board test and send its BoardTestResult. Refused, with a
 * message, outside IDLE or when `refusal` is not NULL (the message then).
 * Blocks the protocol task about 30 ms.
 */
esp_err_t protocol_send_board_test(uint32_t seq, const char *refusal);

/**
 * @brief Send a batch of diagnostic log events to host over CDC (only in IDLE).
 */
esp_err_t protocol_send_log_batch(void);

/**
 * @brief Periodically check and drain diagnostic log events over CDC.
 */
void protocol_drain_diag_logs(void);

/** Sends the DetectPinResult of a finished pin scan. CDC task, like the rest. */
void protocol_poll_detect_pin(void);

/**
 * @brief Send the key presses logged since the last call, while a map is played
 *        (KeyPressBatch, issue #2); drops them otherwise. Protocol task only.
 */
void protocol_send_key_presses(void);

/**
 * @brief Queue the latest HE calibration progress (thread-safe; coalesces).
 */
esp_err_t protocol_send_he_calibration_progress(const opad_HeCalibrationProgress *prog);

// CDC task only: frame and transmit queued progress, retrying a full TX FIFO.
void protocol_poll_he_calibration(void);

/**
 * Live key view (HostToDevice.he_live_view): sends a HeLiveSample every 20 ms
 * while the host keeps asking, never during a map or its cooldown. CDC task.
 */
void protocol_poll_he_live(void);

// A firmware update over USB the host went quiet on, or a map started during, ends here
void protocol_poll_ota(void);

/** True while the host has the live key view open: the CDC task polls faster. */
bool protocol_he_live_active(void);

/** HE debug firmware only: send its log lines (any state). CDC task. */
void protocol_send_he_debug_logs(void);

#ifdef __cplusplus
}
#endif
