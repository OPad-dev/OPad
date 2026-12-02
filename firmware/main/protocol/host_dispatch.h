// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

/*
 * Host message intake: which HostToDevice messages the pad knows, and the
 * policy that applies to each before its handler runs, in one table
 * (host_dispatch.c). Pure C over the nanopb structs: firmware/test/host/
 * test_host_dispatch.c checks the real table.
 *
 * The table is the one place to audit two rules:
 *   - which messages only run while the pad is IDLE (no map, no cooldown):
 *     the dispatcher refuses them otherwise, with the message's own refusal;
 *   - no host message makes the pad press a key (AGENTS.md rule 6): every
 *     handler is listed here.
 */

#include <stdbool.h>
#include "protocol/opad.pb.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef void (*host_handler_fn)(const opad_HostToDevice *msg);

// Policy flags
#define HOST_IDLE_ONLY (1u << 0)  // only in IDLE; otherwise `refuse` runs instead

typedef struct {
    pb_size_t tag;           // opad_HostToDevice_*_tag
    host_handler_fn handle;  // the message's work
    host_handler_fn refuse;  // HOST_IDLE_ONLY outside IDLE: its refusal (NULL: ignored)
    uint8_t flags;
} host_handler_t;

typedef enum {
    HOST_DISPATCH_HANDLED = 0,
    HOST_DISPATCH_REFUSED = 1,  // the policy said no (refuse ran, if it has one)
    HOST_DISPATCH_UNKNOWN = 2,  // no entry: not a message this firmware knows
} host_dispatch_result_t;

/** The table's entry for a payload tag, or NULL. */
const host_handler_t *host_dispatch_find(pb_size_t tag);

/**
 * A tag the pad knows. Only a known message is evidence of the host's
 * framing (protocol_link.c); nanopb decodes most garbage to no payload.
 */
bool host_dispatch_known(pb_size_t tag);

/** Enforce the message's policy, then run its handler. `idle`: the pad is IDLE. */
host_dispatch_result_t host_dispatch(const opad_HostToDevice *msg, bool idle);

/** The table itself, for tests: `*count` entries. */
const host_handler_t *host_dispatch_table(size_t *count);

#ifdef __cplusplus
}
#endif
