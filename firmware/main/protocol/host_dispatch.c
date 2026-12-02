// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#include "host_dispatch.h"
#include "protocol_handlers.h"

#define T(name) opad_HostToDevice_##name##_tag

/*
 * Every HostToDevice payload this firmware handles. A message missing here
 * is "unknown": logged and ignored, and not evidence of the host's framing.
 * Field 5 (gameplay_state) is reserved in opad.proto, so it decodes to no
 * payload and never reaches this table.
 */
static const host_handler_t HANDLERS[] = {
    {T(hello),                 host_on_hello,                 NULL, 0},
    {T(set_config),            host_on_set_config,            NULL, 0},
    {T(time_sync),             host_on_time_sync,             NULL, 0},
    {T(counter_sync),          host_on_counter_sync,          NULL, 0},
    {T(request_status),        host_on_request_status,        NULL, 0},
    {T(host_status),           host_on_host_status,           NULL, 0},
    {T(reset_latency_stats),   host_on_reset_latency_stats,   NULL, 0},
    {T(data_update),           host_on_data_update,           NULL, 0},
    // Applied in any state; the flash write waits for IDLE (ui_store)
    {T(set_layout),            host_on_set_layout,            NULL, 0},
    {T(reset_layout),          host_on_reset_layout,          NULL, 0},
    // The log batches are only sent in IDLE; a request outside it is dropped
    {T(request_logs),          host_on_request_logs,          NULL, HOST_IDLE_ONLY},
    // device_config_claim_owner refuses it during a map (an NVS write)
    {T(claim_ownership),       host_on_claim_ownership,       NULL, 0},
    // Pin setup runs on the keypad task: never during a map or its cooldown
    {T(detect_pin),            host_on_detect_pin,            host_refuse_detect_pin, HOST_IDLE_ONLY},
    // Reconfigures the key pins and ignores key edges for a moment
    {T(run_board_test),        host_on_run_board_test,        host_refuse_run_board_test, HOST_IDLE_ONLY},
    // Not while PLAYING, except the easter egg, which checks IDLE itself
    {T(play_animation),        host_on_play_animation,        NULL, 0},
    // The runtime restarts once idle (it has a non-host caller too)
    {T(restart),               host_on_restart,               NULL, 0},
    // The calibration engine and OTA keep their own state rules
    {T(start_he_calibration),  host_on_start_he_calibration,  NULL, 0},
    {T(cancel_he_calibration), host_on_cancel_he_calibration, NULL, 0},
    // Streams only in IDLE (protocol_poll_he_live); the request is taken anytime
    {T(he_live_view),          host_on_he_live_view,          NULL, 0},
    {T(ota_begin),             host_on_ota_begin,             NULL, 0},
    {T(ota_chunk),             host_on_ota_chunk,             NULL, 0},
    {T(ota_end),               host_on_ota_end,               NULL, 0},
    {T(ota_abort),             host_on_ota_abort,             NULL, 0},
};

#undef T

const host_handler_t *host_dispatch_find(pb_size_t tag)
{
    for (size_t i = 0; i < sizeof(HANDLERS) / sizeof(HANDLERS[0]); i++) {
        if (HANDLERS[i].tag == tag) {
            return &HANDLERS[i];
        }
    }
    return NULL;
}

bool host_dispatch_known(pb_size_t tag)
{
    return host_dispatch_find(tag) != NULL;
}

host_dispatch_result_t host_dispatch(const opad_HostToDevice *msg, bool idle)
{
    const host_handler_t *h = host_dispatch_find(msg->which_payload);
    if (h == NULL) {
        return HOST_DISPATCH_UNKNOWN;
    }
    if ((h->flags & HOST_IDLE_ONLY) && !idle) {
        if (h->refuse) {
            h->refuse(msg);
        }
        return HOST_DISPATCH_REFUSED;
    }
    h->handle(msg);
    return HOST_DISPATCH_HANDLED;
}

const host_handler_t *host_dispatch_table(size_t *count)
{
    *count = sizeof(HANDLERS) / sizeof(HANDLERS[0]);
    return HANDLERS;
}
