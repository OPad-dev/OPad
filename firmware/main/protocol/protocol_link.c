// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
/*
 * The protocol's link: frames in and out, the host's framing (latched from
 * the first message we know, host_dispatch_known), checked frames and the
 * Hello negotiation, nanopb encode/decode and the whole-frame CDC write.
 */
#include "esp_attr.h"
#include "protocol.h"
#include "protocol_internal.h"
#include "host_dispatch.h"
#include "protocol/nanopb/pb_encode.h"
#include "protocol/nanopb/pb_decode.h"
#include "usb/usb_cdc.h"
#include "ui/he_cal_engine.h"
#include "esp_timer.h"
#include "esp_log.h"
#include "diag/diag.h"
#include "frame_parser.h"
#include "freertos/FreeRTOS.h"
#include <stdatomic.h>
#include <string.h>

static const char *TAG = "protocol";

// PSRAM, as the decoded message and layout below: the protocol task only, off
// the key path
EXT_RAM_BSS_ATTR static frame_parser_t s_parser;
// Host frames are written in one go, so a partial frame that started this
// long ago is a false start (stray AA 55 + length), however many bytes came
// since: drop it rather than wait for bytes that swallow the real frames
// behind it
#define RX_STALE_US 500000
// Framing of the host on the other end, so a host that predates the AA 55
// marker is answered in the framing it parses. Latched once per connection from
// the first frame that decodes to a message we know, then the parser is locked
// to it: a false header of the other framing inside a payload can no longer
// capture the parser or flip our replies. Cleared only by protocol_reset_rx.
// Until the host has sent anything we do not know, and send nothing: an
// unsolicited frame in the wrong framing would desynchronise an old host.
// Protocol state is owned by the CDC task.
static bool s_host_framing_known = false;
static frame_format_t s_host_framing = FRAME_FORMAT_MARKED;
// Checked frames ([AA 5A] ... CRC-16) on the marked framing: on once a Hello
// asked for them and our HelloAck said yes; off again when the port closes.
// s_crc_answer is what the HelloAck being built says.
static bool s_tx_crc = false;
static bool s_crc_answer = false;
// The host's Hello said claim_ownership_ack: ClaimOwnership gets an answer.
// Off again when the port closes.
static bool s_host_claim_ack = false;
// A Hello was answered since boot: the trial boot's proof that the app can
// still talk to this image (ota/ota_trial.h)
static atomic_bool s_hello_answered = false;

bool protocol_hello_answered(void)
{
    return atomic_load(&s_hello_answered);
}
static uint32_t s_out_sequence = 1;

uint32_t protocol_next_sequence(void)
{
    return s_out_sequence++;
}

bool protocol_host_framing_known(void)
{
    return s_host_framing_known;
}

bool protocol_link_crc_answer(void)
{
    return s_crc_answer;
}

bool protocol_link_host_claim_ack(void)
{
    return s_host_claim_ack;
}

void protocol_link_on_hello(const opad_HostToDevice *msg)
{
    // Checked frames only on the marked framing. The HelloAck goes out as
    // a marked frame; everything after it is checked.
    s_host_claim_ack = msg->payload.hello.claim_ownership_ack;
    s_crc_answer = msg->payload.hello.frame_crc && s_host_framing != FRAME_FORMAT_LEGACY;
    s_tx_crc = false;
    if (protocol_send_hello_ack(msg->sequence_number) == ESP_OK) {
        atomic_store(&s_hello_answered, true);
    }
    s_tx_crc = s_crc_answer;
}

esp_err_t protocol_encode_device_message(const opad_DeviceToHost *msg, uint8_t *out_buf, size_t max_len, size_t *out_len)
{
    if (!msg || !out_buf || !out_len || max_len <= FRAME_HEADER_SIZE) {
        return ESP_ERR_INVALID_ARG;
    }

    frame_format_t format = s_host_framing;
    if (s_tx_crc && format != FRAME_FORMAT_LEGACY) {
        format = FRAME_FORMAT_CHECKED;
    }
    size_t trailer = frame_trailer_size(format);
    if (max_len <= FRAME_HEADER_SIZE + trailer) {
        return ESP_ERR_INVALID_ARG;
    }
    size_t room = max_len - FRAME_HEADER_SIZE - trailer;
    if (room > FRAME_MAX_PAYLOAD) {
        room = FRAME_MAX_PAYLOAD;
    }
    pb_ostream_t stream = pb_ostream_from_buffer(out_buf + FRAME_HEADER_SIZE, room);
    if (!pb_encode(&stream, opad_DeviceToHost_fields, msg)) {
        ESP_LOGE(TAG, "NanoPB encode failed: %s", PB_GET_ERROR(&stream));
        return ESP_FAIL;
    }

    frame_write_header(out_buf, (uint16_t)stream.bytes_written, format);
    if (trailer) {
        frame_write_crc(out_buf, stream.bytes_written);
    }
    *out_len = FRAME_HEADER_SIZE + stream.bytes_written + trailer;
    return ESP_OK;
}

// nanopb's error message as a DIAG_DECODE_* code
static uint8_t decode_reason(const char *err)
{
    static const struct {
        const char *msg;
        uint8_t code;
    } k_reasons[] = {
        {"string overflow", DIAG_DECODE_STRING_OVERFLOW},
        {"array overflow", DIAG_DECODE_ARRAY_OVERFLOW},
        {"bytes overflow", DIAG_DECODE_BYTES_OVERFLOW},
        {"end-of-stream", DIAG_DECODE_END_OF_STREAM},
        {"wrong wire type", DIAG_DECODE_WRONG_WIRE_TYPE},
        {"invalid wire_type", DIAG_DECODE_INVALID_WIRE_TYPE},
        {"varint overflow", DIAG_DECODE_VARINT_OVERFLOW},
        {"size too large", DIAG_DECODE_SIZE_TOO_LARGE},
        {"parent stream too short", DIAG_DECODE_PARENT_TOO_SHORT},
        {"invalid utf8", DIAG_DECODE_INVALID_UTF8},
        {"zero tag", DIAG_DECODE_ZERO_TAG},
        {"io error", DIAG_DECODE_IO_ERROR},
        {"invalid union tag", DIAG_DECODE_INVALID_UNION_TAG},
    };
    for (size_t i = 0; err && i < sizeof(k_reasons) / sizeof(k_reasons[0]); i++) {
        if (strcmp(err, k_reasons[i].msg) == 0) {
            return k_reasons[i].code;
        }
    }
    return DIAG_DECODE_OTHER;
}

// The HostToDevice payload field (the oneof member) a message carries, read
// from its top-level tags alone, so a payload that fails to decode is named
// too. 0 if none is found.
static uint32_t payload_field_of(const uint8_t *payload, size_t payload_len)
{
    pb_istream_t stream = pb_istream_from_buffer(payload, payload_len);
    uint32_t field = 0;
    while (stream.bytes_left > 0) {
        pb_wire_type_t wire_type;
        uint32_t tag;
        bool eof;
        if (!pb_decode_tag(&stream, &wire_type, &tag, &eof) || eof) {
            break;
        }
        if (tag != opad_HostToDevice_sequence_number_tag) {
            field = tag;  // the last one wins, as in nanopb's oneof decoding
        }
        if (!pb_skip_field(&stream, wire_type)) {
            break;
        }
    }
    return field;
}

// Little-endian word of payload bytes [at, at + 4), 0 past the end
static uint32_t payload_word(const uint8_t *payload, size_t payload_len, size_t at)
{
    uint32_t w = 0;
    for (size_t i = 0; i < 4 && at + i < payload_len; i++) {
        w |= (uint32_t)payload[at + i] << (8 * i);
    }
    return w;
}

bool protocol_decode_host_message(const uint8_t *payload, size_t payload_len, opad_HostToDevice *out_msg)
{
    if (!payload || !out_msg) {
        return false;
    }

    pb_istream_t stream = pb_istream_from_buffer(payload, payload_len);
    if (!pb_decode(&stream, opad_HostToDevice_fields, out_msg)) {
        const char *err = PB_GET_ERROR(&stream);
        uint32_t reason = decode_reason(err);
        uint32_t field = payload_field_of(payload, payload_len);
        size_t offset = payload_len - stream.bytes_left;
        uint32_t detail = (reason << 24) | ((field & 0xFFu) << 16) |
                          (uint32_t)(offset > 0xFFFF ? 0xFFFF : offset);
        diag_record(DIAG_EVENT_DECODE_FAILED, 3 /* ERROR */, (uint32_t)payload_len, detail);
        diag_record(DIAG_EVENT_DECODE_BYTES, 3 /* ERROR */, payload_word(payload, payload_len, 0),
                    payload_word(payload, payload_len, 4));
        ESP_LOGE(TAG, "NanoPB decode failed: %s (%u bytes, payload field %lu, stopped at byte %u)",
                 err, (unsigned)payload_len, (unsigned long)field, (unsigned)offset);
        return false;
    }

    return true;
}

esp_err_t protocol_send_envelope(const opad_DeviceToHost *msg)
{
    if (!s_host_framing_known) {
        return ESP_ERR_INVALID_STATE;
    }

    uint8_t tx_buf[1024];
    size_t tx_len = 0;
    _Static_assert(sizeof(tx_buf) <= CONFIG_TINYUSB_CDC_TX_BUFSIZE,
                   "a whole frame must fit the CDC TX FIFO to be sent atomically");

    esp_err_t err = protocol_encode_device_message(msg, tx_buf, sizeof(tx_buf), &tx_len);
    if (err != ESP_OK) {
        return err;
    }

    size_t written = usb_cdc_write(tx_buf, tx_len);
    if (written < tx_len) {
        diag_record(DIAG_EVENT_CDC_WRITE_DROPPED, 2 /* WARN */, (uint32_t)tx_len, (uint32_t)(tx_len - written));
        ESP_LOGW(TAG, "CDC TX frame dropped (%zu bytes, FIFO full)", tx_len);
        return ESP_FAIL;
    }

    return ESP_OK;
}

static void on_frame_received(const uint8_t *payload, size_t payload_len, void *user_data)
{
    (void)user_data;
    EXT_RAM_BSS_ATTR static opad_HostToDevice msg;
    msg = (opad_HostToDevice)opad_HostToDevice_init_zero;
    if (protocol_decode_host_message(payload, payload_len, &msg)) {
        // nanopb accepts most varint garbage with no payload set: only a
        // recognised message is evidence of the host's framing
        if (!s_host_framing_known && host_dispatch_known(msg.which_payload)) {
            // A checked frame is the marked framing with a CRC
            s_host_framing = s_parser.last_format == FRAME_FORMAT_LEGACY ? FRAME_FORMAT_LEGACY
                                                                          : FRAME_FORMAT_MARKED;
            s_host_framing_known = true;
        }
        protocol_handle_host_message(&msg);
    }
}

// Which framings a frame may arrive in: any until the host's is known
static frame_accept_t current_accept(void)
{
    if (!s_host_framing_known) {
        return FRAME_ACCEPT_ANY;
    }
    return s_host_framing == FRAME_FORMAT_LEGACY ? FRAME_ACCEPT_LEGACY : FRAME_ACCEPT_MARKED;
}

// A partial frame the host stopped sending half a second ago will never complete
static void expire_stale_partial(int64_t now)
{
    if (frame_parser_stale(&s_parser, now, RX_STALE_US)) {
        size_t before = s_parser.rx_len;
        ESP_LOGW(TAG, "Dropping stale partial frame (%u bytes)", (unsigned)before);
        diag_record(DIAG_EVENT_FRAME_TOO_LARGE, 2 /* WARN */, (uint32_t)before,
                    DIAG_FRAME_DROP_STALE);
        // A checked partial is dropped by one byte: whole frames behind it still arrive
        frame_parser_expire(&s_parser, current_accept(), on_frame_received, NULL);
        frame_parser_track_head(&s_parser, before, 0, esp_timer_get_time());
    }
}

void protocol_feed_cdc_bytes(const uint8_t *data, size_t len)
{
    int64_t now = esp_timer_get_time();
    expire_stale_partial(now);

    uint32_t prev_resync = s_parser.resync_bytes;
    uint32_t prev_crc = s_parser.crc_errors;
    size_t before = s_parser.rx_len;
    frame_parser_feed(&s_parser, data, len, current_accept(), on_frame_received, NULL);
    // A frame handled above can take long (a firmware update erasing flash):
    // a partial behind it is timed from now, not from when it arrived
    frame_parser_track_head(&s_parser, before, len, esp_timer_get_time());
    uint32_t bad_crc = s_parser.crc_errors - prev_crc;
    if (bad_crc > 0) {
        diag_record(DIAG_EVENT_FRAME_TOO_LARGE, 2 /* WARN */, bad_crc, DIAG_FRAME_DROP_CRC);
        ESP_LOGW(TAG, "Dropped %lu frame(s) with a bad CRC", (unsigned long)bad_crc);
    }
    uint32_t skipped = s_parser.resync_bytes - prev_resync;
    if (skipped > 0) {
        diag_record(DIAG_EVENT_FRAME_TOO_LARGE, 2 /* WARN */, skipped, DIAG_FRAME_DROP_RESYNC);
        ESP_LOGW(TAG, "Skipped %lu bytes looking for a frame (resync)", (unsigned long)skipped);
    }
}

void protocol_reset_rx(void)
{
    frame_parser_reset(&s_parser);
    // Called when the host closes the port: the next one may frame differently
    s_host_framing_known = false;
    s_tx_crc = false;
    s_crc_answer = false;
    s_host_claim_ack = false;
    protocol_handlers_on_disconnect();
    protocol_tx_on_disconnect();
}

bool protocol_rx_idle(void)
{
    expire_stale_partial(esp_timer_get_time());
    return frame_parser_is_idle(&s_parser);
}
