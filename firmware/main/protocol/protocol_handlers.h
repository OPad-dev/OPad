// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

/*
 * One function per HostToDevice message (protocol_handlers.c), named in
 * host_dispatch.c's table. host_dispatch calls them on the CDC protocol
 * task; they never press a key (AGENTS.md rule 6).
 *
 * host_refuse_* answer a message the dispatcher refuses because of the
 * pad's state (HOST_IDLE_ONLY): the message's own reply saying no.
 */

#include "protocol/opad.pb.h"

#ifdef __cplusplus
extern "C" {
#endif

void host_on_hello(const opad_HostToDevice *msg);
void host_on_set_config(const opad_HostToDevice *msg);
void host_on_time_sync(const opad_HostToDevice *msg);
void host_on_counter_sync(const opad_HostToDevice *msg);
void host_on_request_status(const opad_HostToDevice *msg);
void host_on_host_status(const opad_HostToDevice *msg);
void host_on_reset_latency_stats(const opad_HostToDevice *msg);
void host_on_data_update(const opad_HostToDevice *msg);
void host_on_set_layout(const opad_HostToDevice *msg);
void host_on_reset_layout(const opad_HostToDevice *msg);
void host_on_request_logs(const opad_HostToDevice *msg);
void host_on_claim_ownership(const opad_HostToDevice *msg);
void host_on_detect_pin(const opad_HostToDevice *msg);
void host_refuse_detect_pin(const opad_HostToDevice *msg);
void host_on_run_board_test(const opad_HostToDevice *msg);
void host_refuse_run_board_test(const opad_HostToDevice *msg);
void host_on_play_animation(const opad_HostToDevice *msg);
void host_on_restart(const opad_HostToDevice *msg);
void host_on_start_he_calibration(const opad_HostToDevice *msg);
void host_on_cancel_he_calibration(const opad_HostToDevice *msg);
void host_on_he_live_view(const opad_HostToDevice *msg);
void host_on_ota_begin(const opad_HostToDevice *msg);
void host_on_ota_chunk(const opad_HostToDevice *msg);
void host_on_ota_end(const opad_HostToDevice *msg);
void host_on_ota_abort(const opad_HostToDevice *msg);

#ifdef __cplusplus
}
#endif
