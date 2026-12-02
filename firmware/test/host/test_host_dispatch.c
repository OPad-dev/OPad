// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#include <assert.h>
#include <stdio.h>
#include <string.h>

#include "protocol/host_dispatch.h"
#include "protocol/protocol_handlers.h"

/*
 * The pad's host message table (protocol/host_dispatch.c), with every
 * handler replaced by one that records it ran.
 */

static const char *s_last;
static int s_calls;

#define STUB(fn)                                    \
    void fn(const opad_HostToDevice *msg)           \
    {                                               \
        (void)msg;                                  \
        s_last = #fn;                               \
        s_calls++;                                  \
    }
STUB(host_on_hello)
STUB(host_on_set_config)
STUB(host_on_time_sync)
STUB(host_on_counter_sync)
STUB(host_on_request_status)
STUB(host_on_host_status)
STUB(host_on_reset_latency_stats)
STUB(host_on_data_update)
STUB(host_on_set_layout)
STUB(host_on_reset_layout)
STUB(host_on_request_logs)
STUB(host_on_claim_ownership)
STUB(host_on_detect_pin)
STUB(host_refuse_detect_pin)
STUB(host_on_run_board_test)
STUB(host_refuse_run_board_test)
STUB(host_on_play_animation)
STUB(host_on_restart)
STUB(host_on_start_he_calibration)
STUB(host_on_cancel_he_calibration)
STUB(host_on_he_live_view)
STUB(host_on_ota_begin)
STUB(host_on_ota_chunk)
STUB(host_on_ota_end)
STUB(host_on_ota_abort)

static host_dispatch_result_t send(pb_size_t tag, bool idle)
{
    opad_HostToDevice msg;
    memset(&msg, 0, sizeof(msg));
    msg.which_payload = tag;
    s_last = NULL;
    s_calls = 0;
    return host_dispatch(&msg, idle);
}

// Before the table, a frame latched the host's framing for any payload from
// hello (2) to ota_abort (25); field 5 is reserved. The known set must stay
// exactly that, so an old or new host's framing is decided as before.
static void test_known_set_is_the_old_latch_range(void)
{
    for (pb_size_t tag = 0; tag < 64; tag++) {
        bool was = tag >= opad_HostToDevice_hello_tag && tag <= opad_HostToDevice_ota_abort_tag && tag != 5;
        assert(host_dispatch_known(tag) == was);
    }
    printf("ok known tags = hello..ota_abort without reserved 5\n");
}

static void test_every_entry_has_a_handler_once(void)
{
    size_t n;
    const host_handler_t *t = host_dispatch_table(&n);
    assert(n == 23);
    for (size_t i = 0; i < n; i++) {
        assert(t[i].handle != NULL);
        // A refusal only where the policy can refuse
        assert(t[i].refuse == NULL || (t[i].flags & HOST_IDLE_ONLY));
        for (size_t j = i + 1; j < n; j++) {
            assert(t[i].tag != t[j].tag);
        }
    }
    printf("ok every tag once, with a handler\n");
}

static void test_unknown_runs_nothing(void)
{
    assert(send(0, true) == HOST_DISPATCH_UNKNOWN && s_calls == 0);
    assert(send(5, true) == HOST_DISPATCH_UNKNOWN && s_calls == 0);
    assert(send(26, true) == HOST_DISPATCH_UNKNOWN && s_calls == 0);
    printf("ok unknown messages run nothing\n");
}

static void test_idle_only_messages(void)
{
    // In IDLE they run
    assert(send(opad_HostToDevice_detect_pin_tag, true) == HOST_DISPATCH_HANDLED);
    assert(strcmp(s_last, "host_on_detect_pin") == 0 && s_calls == 1);
    assert(send(opad_HostToDevice_run_board_test_tag, true) == HOST_DISPATCH_HANDLED);
    assert(strcmp(s_last, "host_on_run_board_test") == 0);
    assert(send(opad_HostToDevice_request_logs_tag, true) == HOST_DISPATCH_HANDLED);
    assert(strcmp(s_last, "host_on_request_logs") == 0);

    // Outside it: the message's refusal (its ack saying no), never its work
    assert(send(opad_HostToDevice_detect_pin_tag, false) == HOST_DISPATCH_REFUSED);
    assert(strcmp(s_last, "host_refuse_detect_pin") == 0 && s_calls == 1);
    assert(send(opad_HostToDevice_run_board_test_tag, false) == HOST_DISPATCH_REFUSED);
    assert(strcmp(s_last, "host_refuse_run_board_test") == 0 && s_calls == 1);
    // No reply defined: dropped, as before
    assert(send(opad_HostToDevice_request_logs_tag, false) == HOST_DISPATCH_REFUSED && s_calls == 0);

    // Exactly these three are IDLE-only
    size_t n;
    const host_handler_t *t = host_dispatch_table(&n);
    int idle_only = 0;
    for (size_t i = 0; i < n; i++) {
        idle_only += (t[i].flags & HOST_IDLE_ONLY) != 0;
    }
    assert(idle_only == 3);
    printf("ok IDLE-only messages refused in a map\n");
}

static void test_other_messages_run_in_any_state(void)
{
    size_t n;
    const host_handler_t *t = host_dispatch_table(&n);
    for (size_t i = 0; i < n; i++) {
        if (t[i].flags & HOST_IDLE_ONLY) {
            continue;
        }
        assert(send(t[i].tag, false) == HOST_DISPATCH_HANDLED && s_calls == 1);
        assert(send(t[i].tag, true) == HOST_DISPATCH_HANDLED && s_calls == 1);
    }
    assert(send(opad_HostToDevice_hello_tag, false) == HOST_DISPATCH_HANDLED);
    assert(strcmp(s_last, "host_on_hello") == 0);
    printf("ok the rest run in any state\n");
}

int main(void)
{
    printf("=== Host message dispatch tests ===\n");
    test_known_set_is_the_old_latch_range();
    test_every_entry_has_a_handler_once();
    test_unknown_runs_nothing();
    test_idle_only_messages();
    test_other_messages_run_in_any_state();
    printf("All host dispatch tests passed\n");
    return 0;
}
