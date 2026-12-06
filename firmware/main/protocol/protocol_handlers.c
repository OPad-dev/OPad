// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
/*
 * HostToDevice handlers, one per message, and the pollers that finish their
 * work (OTA status, pin scan, live view). Which messages exist and the state
 * each may run in is host_dispatch.c's table; a handler never re-checks
 * that. CDC protocol task only.
 */
#include "esp_attr.h"
#include "protocol.h"
#include "protocol_internal.h"
#include "protocol_handlers.h"
#include "host_dispatch.h"
#include "config/device_config.h"
#include "config/config_from_proto.h"
#include "input/touch_retry.h"
#include "input/keypad.h"
#include "input/key_event.h"
#include "input/he_backend.h"
#include "ui/he_cal_engine.h"
#include "counters/counters.h"
#include "ui/ui.h"
#include "ui/ui_store.h"
#include "ui/core/ui_anim.h"
#include "runtime/runtime.h"
#include "input/latency_stats.h"
#include "input/he_trace.h"
#include "esp_timer.h"
#include "esp_log.h"
#include "ota/ota_usb.h"
#include "diag/diag.h"
#include <string.h>

static const char *TAG = "protocol";

// Live key view (he_live_view): streamed until this time, 0 = off. Written and
// read only by the CDC protocol task.
#define HE_LIVE_KEEPALIVE_US 2000000
#define HE_LIVE_PERIOD_US    20000
static int64_t s_live_until_us;
#ifdef OPAD_HE_INPUT
static int64_t s_live_sent_us;
#endif

// Last attempt id seen from the host; a new id means a new attempt
static uint32_t s_play_id = 0;

#define DETECT_PIN_DEFAULT_MS 10000
// The host waits timeout + 2 s; the pad should never scan longer than a person would
#define DETECT_PIN_MAX_MS 30000
// Pin scan awaiting its answer (id 0: none)
static struct {
    uint32_t id;
    uint32_t seq;
    uint32_t key_id;
} s_detect;

// The newest ConfigPayload revision the connected host knows (its Hello).
// A host that never says knows the first one.
static uint32_t s_host_config_revision = CONFIG_REVISION_BASE;

// False if a widget holds a value that has no place in ui_layout_t: those are
// clamped into ones the validator rejects where it checks the field, and fail
// here where it does not
static bool layout_from_proto(const opad_SetLayout *in, ui_layout_t *out, char *err, size_t err_len)
{
    memset(out, 0, sizeof(*out));
    out->background = in->background;
    out->count = in->widgets_count > UI_MAX_WIDGETS ? UI_MAX_WIDGETS : in->widgets_count;
    for (int i = 0; i < out->count; i++) {
        const opad_UiWidget *src = &in->widgets[i];
        ui_widget_t *w = &out->widgets[i];
        w->kind = src->kind > UINT8_MAX ? UINT8_MAX : src->kind;
        w->source = src->source > UINT8_MAX ? UINT8_MAX : src->source;
        w->font = src->font > UINT8_MAX ? UINT8_MAX : src->font;
        w->align = src->align > UINT8_MAX ? UINT8_MAX : src->align;
        if (src->x < INT16_MIN || src->x > INT16_MAX || src->y < INT16_MIN || src->y > INT16_MAX) {
            snprintf(err, err_len, "widget %d: position out of range", i);
            return false;
        }
        w->x = (int16_t)src->x;
        w->y = (int16_t)src->y;
        w->w = src->w > INT16_MAX ? 0 : (int16_t)src->w;
        w->h = src->h > INT16_MAX ? 0 : (int16_t)src->h;
        w->fg = src->fg;
        w->bg = src->bg;
        w->accent = src->accent;
        w->radius = src->radius > UINT8_MAX ? UINT8_MAX : src->radius;
        w->decimals = src->decimals > UINT8_MAX ? UINT8_MAX : src->decimals;
        if (src->flags > UINT8_MAX) {
            snprintf(err, err_len, "widget %d: unknown flags 0x%lx", i, (unsigned long)src->flags);
            return false;
        }
        w->flags = (uint8_t)src->flags;
        strncpy(w->label, src->label, UI_LABEL_MAX - 1);
        strncpy(w->suffix, src->suffix, UI_SUFFIX_MAX - 1);
    }
    return true;
}

void host_on_hello(const opad_HostToDevice *msg)
{
    he_cal_engine_set_app_capable(msg->payload.hello.he_calibration);
    s_host_config_revision = msg->payload.hello.config_revision > 0
                                 ? msg->payload.hello.config_revision
                                 : CONFIG_REVISION_BASE;
    protocol_link_on_hello(msg);
}

void host_on_claim_ownership(const opad_HostToDevice *msg)
{
    // §W3-2. The host prompts the user before sending this, so the
    // firmware records it rather than arbitrating between hosts. It is an
    // NVS write, so it is refused outright while a map is running (P1-3)
    // instead of being deferred: the host claims at connect time, which is
    // already IDLE, and a deferred claim would be a silent one.
    const opad_ClaimOwnership_owner_id_t *req = &msg->payload.claim_ownership.owner_id;
    esp_err_t err = ESP_ERR_INVALID_SIZE;
    if (req->size != OWNER_ID_LEN) {
        ESP_LOGW(TAG, "Ownership claim refused: %u bytes, expected %d",
                 (unsigned)req->size, OWNER_ID_LEN);
    } else {
        err = device_config_claim_owner(req->bytes);
        if (err != ESP_OK) {
            ESP_LOGW(TAG, "Ownership claim not applied: %s", esp_err_to_name(err));
        }
    }
    // Only to a host that said it reads the answer (protocol-changes rule 4)
    if (protocol_link_host_claim_ack()) protocol_send_claim_ownership_ack(msg->sequence_number, err);
}

void host_on_set_config(const opad_HostToDevice *msg)
{
    if (!msg->payload.set_config.has_config) {
        return;
    }
    const opad_ConfigPayload *c = &msg->payload.set_config.config;
    config_set_t next;
    device_config_get(&next.cfg);
    device_config_get_ext(&next.ext);
    device_config_get_he(next.he);

    char err_msg[64] = "";
    if (!config_merge_set_config(c, s_host_config_revision, &next, err_msg, sizeof(err_msg))) {
        diag_record(DIAG_EVENT_CONFIG_REJECTED, 2 /* WARN */, 1, 0);
        protocol_send_config_ack(msg->sequence_number, false, err_msg);
    } else {
        // Two NVS records: both are applied, and the ack says which one did not save
        esp_err_t err = device_config_set(&next.cfg);
        if (err == ESP_OK && (c->has_key3_hid_usage || c->has_game_keys)) {
            err = device_config_set_ext(&next.ext);
        }
        esp_err_t he_err = ESP_OK;
        if (c->has_key1_he || c->has_key2_he || c->has_key3_he) {
            he_err = device_config_set_he(next.he);
        }
        if (err != ESP_OK || he_err != ESP_OK) {
            diag_record(DIAG_EVENT_CONFIG_REJECTED, 2 /* WARN */,
                        (uint32_t)(err != ESP_OK ? err : he_err), 0);
            protocol_send_config_ack(msg->sequence_number, false,
                                     err != ESP_OK && he_err != ESP_OK
                                         ? "Failed to persist configuration"
                                     : err != ESP_OK ? "Failed to persist configuration (HE settings saved)"
                                                     : "Failed to persist HE settings (rest saved)");
        } else {
            protocol_send_config_ack(msg->sequence_number, true, "Configuration applied successfully");
        }
    }
}

void host_on_time_sync(const opad_HostToDevice *msg)
{
    ui_set_time(
        msg->payload.time_sync.year,
        msg->payload.time_sync.month,
        msg->payload.time_sync.day,
        msg->payload.time_sync.hour,
        msg->payload.time_sync.minute,
        msg->payload.time_sync.second
    );
}

void host_on_counter_sync(const opad_HostToDevice *msg)
{
    if (!msg->payload.counter_sync.has_target_state) {
        return;
    }
    const opad_CounterState *tgt = &msg->payload.counter_sync.target_state;
    char err_msg[64] = "";
    esp_err_t err = counters_sync_from_host(
        tgt->counter_generation,
        tgt->lifetime_key1,
        tgt->lifetime_key2,
        tgt->has_lifetime_key3 ? &tgt->lifetime_key3 : NULL,
        msg->payload.counter_sync.force_restore,
        err_msg,
        sizeof(err_msg)
    );
    if (err != ESP_OK) {
        diag_record(DIAG_EVENT_COUNTER_SYNC_REJECTED, 2 /* WARN */, (uint32_t)err, 0);
    }
    protocol_send_counter_sync_resp(msg->sequence_number, (err == ESP_OK), err_msg);
}

void host_on_request_status(const opad_HostToDevice *msg)
{
    (void)msg;
    protocol_send_status();
}

void host_on_reset_latency_stats(const opad_HostToDevice *msg)
{
    (void)msg;
    latency_stats_reset();
    he_trace_arm();  // the trace build's one command; no-op outside it
}

void host_on_host_status(const opad_HostToDevice *msg)
{
    const opad_HostStatus *hs = &msg->payload.host_status;
    if (hs->play_id != s_play_id) {
        s_play_id = hs->play_id;
        key_event_reset_map_presses();
    }
#ifndef CONFIG_OPAD_UI_PERF_TEST  // the test drives the UI and state itself (ui_perf_test.c)
    ui_set_tosu_connected(hs->tosu_connected);
#endif
    touch_retry_set_host_status(hs->tosu_connected, hs->osu_active);
#ifndef CONFIG_OPAD_UI_PERF_TEST
    runtime_notify_gameplay(hs->playing);
#endif
}

void host_on_set_layout(const opad_HostToDevice *msg)
{
    EXT_RAM_BSS_ATTR static ui_layout_t layout;  // ~2 KB, protocol task only
    const opad_SetLayout *sl = &msg->payload.set_layout;
    // Out of range becomes 255, which no screen has, never screen 0
    const uint8_t screen = sl->screen > UINT8_MAX ? UINT8_MAX : (uint8_t)sl->screen;
    char err[64] = "";
    bool ok = layout_from_proto(sl, &layout, err, sizeof(err)) &&
              ui_set_layout(screen, &layout, err, sizeof(err));
    if (ok) {
        if (runtime_get_state() != OPAD_STATE_IDLE) {
            // Flash writes would stall the key core: apply in RAM now, deferred to IDLE
            ui_store_save(screen, &layout);
            snprintf(err, sizeof(err), "applied, will be saved after gameplay");
        } else if (ui_store_save(screen, &layout) != ESP_OK) {
            snprintf(err, sizeof(err), "applied, but saving to flash failed");
        }
    } else {
        diag_record(DIAG_EVENT_LAYOUT_REJECTED, 2 /* WARN */, sl->screen, 0);
    }
    protocol_send_layout_ack(msg->sequence_number, sl->screen, ok, err);
}

void host_on_reset_layout(const opad_HostToDevice *msg)
{
    uint32_t screen = msg->payload.reset_layout;
    const ui_layout_t *def = ui_default_layout(screen <= UINT8_MAX ? (uint8_t)screen : UINT8_MAX);
    char err[64] = "";
    bool ok = def && ui_set_layout((uint8_t)screen, def, err, sizeof(err));
    if (ok) {
        if (runtime_get_state() != OPAD_STATE_IDLE) {
            ui_store_erase((uint8_t)screen);
            snprintf(err, sizeof(err), "reset applied, will be persisted after gameplay");
        } else if (ui_store_erase((uint8_t)screen) != ESP_OK) {
            snprintf(err, sizeof(err), "reset applied, but erasing from flash failed");
        }
    } else {
        diag_record(DIAG_EVENT_LAYOUT_REJECTED, 2 /* WARN */, screen, 0);
    }
    protocol_send_layout_ack(msg->sequence_number, screen, ok, def ? err : "unknown screen");
}

void host_on_data_update(const opad_HostToDevice *msg)
{
    const opad_DataUpdate *du = &msg->payload.data_update;
    if (!ui_lock()) {
        return; // headless: nothing to show it on
    }
    for (pb_size_t i = 0; i < du->values_count; i++) {
        const opad_DataValue *v = &du->values[i];
        if (v->source > UINT8_MAX) {
            continue;
        }
        switch (v->which_value) {
        case opad_DataValue_number_tag: ui_data_set_number((uint8_t)v->source, v->value.number); break;
        case opad_DataValue_text_tag:   ui_data_set_string((uint8_t)v->source, v->value.text); break;
        default:                          ui_data_clear((uint8_t)v->source); break;
        }
    }
    ui_unlock();
}

// HOST_IDLE_ONLY
void host_on_request_logs(const opad_HostToDevice *msg)
{
    if (msg->payload.request_logs) {
        for (int b = 0; b < 8 && diag_available() > 0; b++) {
            if (protocol_send_log_batch() != ESP_OK) {
                break;
            }
        }
    }
}

// HOST_IDLE_ONLY. The scan runs on the keypad task; protocol_poll_detect_pin
// answers when it ends. A new request replaces one still scanning, whose
// host-side wait then times out, as it did when the host gave up.
void host_on_detect_pin(const opad_HostToDevice *msg)
{
    const opad_DetectPinRequest *req = &msg->payload.detect_pin;
    uint32_t timeout = req->timeout_ms > 0 ? req->timeout_ms : DETECT_PIN_DEFAULT_MS;
    if (timeout > DETECT_PIN_MAX_MS) {
        timeout = DETECT_PIN_MAX_MS;
    }
    uint32_t id = keypad_detect_pin_start(timeout, req->exclude_gpio);
    if (id == 0) {
        protocol_send_detect_pin_resp(msg->sequence_number, req->key_id, 0, false);
        return;
    }
    s_detect.id = id;
    s_detect.seq = msg->sequence_number;
    s_detect.key_id = req->key_id;
}

// Its pin setup runs on the keypad task: never during a map or its cooldown
// (a map starting cancels a running one)
void host_refuse_detect_pin(const opad_HostToDevice *msg)
{
    protocol_send_detect_pin_resp(msg->sequence_number, msg->payload.detect_pin.key_id, 0, false);
}

// HOST_IDLE_ONLY
void host_on_run_board_test(const opad_HostToDevice *msg)
{
    if (msg->payload.run_board_test) {
        // The pin scan holds GPIO2/4/6 as pulled-up inputs, which the test reconfigures
        protocol_send_board_test(msg->sequence_number,
                                 s_detect.id != 0 ? "pin detection is running" : NULL);
    }
}

// The answer protocol_send_board_test gives outside IDLE, after the same
// pin-scan check it always made first
void host_refuse_run_board_test(const opad_HostToDevice *msg)
{
    if (msg->payload.run_board_test) {
        protocol_send_board_test(msg->sequence_number, s_detect.id != 0 ? "pin detection is running"
                                                                        : "not while a map is played");
    }
}

void host_on_play_animation(const opad_HostToDevice *msg)
{
    // The host sends it on the results screen; a map that has started since wins
    const opad_PlayAnimation *pa = &msg->payload.play_animation;
    if (pa->animation == UI_ANIM_EASTER_EGG) {
        ui_trigger_easter_egg();  // IDLE only, checked there
    } else if (runtime_get_state() != OPAD_STATE_PLAYING) {
        ui_play_animation(pa->animation <= UINT8_MAX ? (uint8_t)pa->animation : UI_ANIM_POP,
                          pa->grade);
    }
}

void host_on_restart(const opad_HostToDevice *msg)
{
    if (msg->payload.restart) {
        runtime_request_restart();  // once idle, counters saved first
    }
}

void host_on_start_he_calibration(const opad_HostToDevice *msg)
{
    if (msg->payload.start_he_calibration) {
        he_cal_engine_start_calibration(true);
    }
}

void host_on_cancel_he_calibration(const opad_HostToDevice *msg)
{
    if (msg->payload.cancel_he_calibration) {
        he_cal_engine_cancel_calibration();
    }
}

void host_on_he_live_view(const opad_HostToDevice *msg)
{
    // Same task as protocol_poll_he_live, so no lock
    s_live_until_us = msg->payload.he_live_view && he_backend_running()
                          ? esp_timer_get_time() + HE_LIVE_KEEPALIVE_US
                          : 0;
}

void host_on_ota_begin(const opad_HostToDevice *msg)
{
    const opad_OtaBegin *b = &msg->payload.ota_begin;
    protocol_send_ota_status(ota_usb_begin(b->image_size, b->sha256.bytes, b->sha256.size));
}

void host_on_ota_chunk(const opad_HostToDevice *msg)
{
    const opad_OtaChunk *c = &msg->payload.ota_chunk;
    protocol_send_ota_status(ota_usb_chunk(c->offset, c->data.bytes, c->data.size));
}

void host_on_ota_end(const opad_HostToDevice *msg)
{
    (void)msg;
    protocol_send_ota_status(ota_usb_end());
}

void host_on_ota_abort(const opad_HostToDevice *msg)
{
    if (msg->payload.ota_abort) {
        ota_usb_abort();
    }
}

void protocol_handle_host_message(const opad_HostToDevice *msg)
{
    if (host_dispatch(msg, runtime_get_state() == OPAD_STATE_IDLE) == HOST_DISPATCH_UNKNOWN) {
        diag_record(DIAG_EVENT_UNKNOWN_HOST_MSG, 0 /* DEBUG */, msg->which_payload, 0);
        ESP_LOGD(TAG, "Unhandled host message payload tag: %d", msg->which_payload);
    }
}

void protocol_handlers_on_disconnect(void)
{
    he_cal_engine_on_host_disconnect();
    s_live_until_us = 0;
}

void protocol_poll_ota(void)
{
    ota_usb_reply_t r;
    if (ota_usb_poll(&r)) {
        protocol_send_ota_status(r);
    }
}

void protocol_poll_detect_pin(void)
{
    int pin;
    if (s_detect.id == 0 || !keypad_detect_pin_result(s_detect.id, &pin)) {
        return;
    }
    bool ok = pin > 0;
    protocol_send_detect_pin_resp(s_detect.seq, s_detect.key_id, ok ? (uint32_t)pin : 0, ok);
    s_detect.id = 0;
}

bool protocol_he_live_active(void)
{
    return s_live_until_us != 0;
}

void protocol_poll_he_live(void)
{
#ifdef OPAD_HE_INPUT
    if (s_live_until_us == 0) {
        return;
    }
    int64_t now = esp_timer_get_time();
    if (now >= s_live_until_us) {
        s_live_until_us = 0;  // the host stopped asking
        return;
    }
    // Never during a map or its cooldown; resumes after if the host still asks
    if (runtime_get_state() != OPAD_STATE_IDLE || now - s_live_sent_us < HE_LIVE_PERIOD_US) {
        return;
    }
    s_live_sent_us = now;
    he_backend_stats_t st;
    he_backend_get_stats(&st);
    opad_DeviceToHost msg = opad_DeviceToHost_init_zero;
    msg.sequence_number = protocol_next_sequence();
    msg.which_payload = opad_DeviceToHost_he_live_sample_tag;
    msg.payload.he_live_sample.key1_raw = st.raw[0] > 0 ? (uint32_t)st.raw[0] : 0;
    msg.payload.he_live_sample.key2_raw = st.raw[1] > 0 ? (uint32_t)st.raw[1] : 0;
    msg.payload.he_live_sample.key1_down = key_event_is_down(KEY_ID_1);
    msg.payload.he_live_sample.key2_down = key_event_is_down(KEY_ID_2);
    msg.payload.he_live_sample.key3_raw = st.raw[2] > 0 ? (uint32_t)st.raw[2] : 0;
    msg.payload.he_live_sample.key3_down = key_event_is_down(KEY_ID_3);
    (void)protocol_send_envelope(&msg);  // a lost sample is replaced by the next one
#endif
}
