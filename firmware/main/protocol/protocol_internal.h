// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

/*
 * What the protocol's three files share, all on the CDC protocol task:
 *   protocol_link.c      framing, decode/encode, TX, the Hello negotiation
 *   protocol_tx.c        DeviceToHost builders
 *   protocol_handlers.c  HostToDevice handlers (host_dispatch.c's table) and
 *                        the pollers that finish their work
 */

#include <stdbool.h>
#include <stdint.h>
#include "esp_err.h"
#include "protocol/opad.pb.h"
#include "ota/ota_usb.h"

// --- protocol_link.c ---

/** Encode a message in the host's framing and write it to CDC as one frame. */
esp_err_t protocol_send_envelope(const opad_DeviceToHost *msg);
/** The sequence number of the next unsolicited DeviceToHost message. */
uint32_t protocol_next_sequence(void);
/** The host's framing is known (it has sent a message we know). */
bool protocol_host_framing_known(void);
/** A Hello: negotiate checked frames and claim acks, then send the HelloAck. */
void protocol_link_on_hello(const opad_HostToDevice *msg);
/** Checked frames, as the HelloAck being built answers. */
bool protocol_link_crc_answer(void);
/** The host's Hello asked for ClaimOwnership answers. */
bool protocol_link_host_claim_ack(void);

// --- protocol_tx.c ---

void protocol_send_claim_ownership_ack(uint32_t seq, esp_err_t err);
void protocol_send_ota_status(ota_usb_reply_t r);
/** The port closed: drop queued calibration progress. */
void protocol_tx_on_disconnect(void);

// --- protocol_handlers.c ---

/** Run a decoded HostToDevice message through host_dispatch. */
void protocol_handle_host_message(const opad_HostToDevice *msg);
/** The port closed: the live view stops, calibration hears about it. */
void protocol_handlers_on_disconnect(void);
