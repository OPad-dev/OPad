// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

/*
 * The key engine: the decisions between a module's readings and the keys the
 * host sees. Pure C, no ESP-IDF, linked into IRAM (linker.lf, key_engine
 * noflash) and run on the host by firmware/test/host/test_key_engine.c, so
 * the tests exercise the code the pad runs.
 *
 * It returns results instead of producing side effects: the caller (the
 * adapter: he_backend.c, keypad.c) counts the presses it hands back, reports
 * the changes and takes its own lock around every call, exactly as before the
 * move. The engine is reentrant per instance.
 *
 * Today it holds (ARCHITECTURE C2 steps 1-2):
 *   - the Hall Effect per-frame step: health gate, then he_rt_step, then the
 *     key's logical state and edge time, then the presses to count;
 *   - a Hall Effect key's fault release (seen up again before any press);
 *   - the rule for staged key changes (keycodes, pins, key 3's usage and the
 *     game keys): a change waits until its keys are up for every reader;
 *   - how long until the next MX debounce lockout ends (keypad_task's wait).
 */

#include <stdbool.h>
#include <stdint.h>
#include "input/debounce.h"
#include "input/he_health.h"
#include "input/he_rt.h"

#ifdef __cplusplus
extern "C" {
#endif

#define KEY_ENGINE_MAX_KEYS HE_KEYS_MAX

// What one input did, bit k = key k
typedef struct {
    uint8_t changed;  // the key's logical state changed: the adapter must report it
    uint8_t pressed;  // an accepted key-down: the adapter counts it (key_event_press_accepted)
} key_step_t;

// Hall Effect keys. `rt` holds each key's thresholds; the adapter sets them
// with he_rt_init / he_rt_set_params under the same lock as every call here.
typedef struct {
    he_rt_key_t rt[KEY_ENGINE_MAX_KEYS];
    bool down[KEY_ENGINE_MAX_KEYS];        // logical state the host should see
    int64_t edge_us[KEY_ENGINE_MAX_KEYS];  // frame time of the last change
} key_engine_he_t;

/**
 * One frame's readings through each of the first `nkeys` keys. `raw` holds
 * them as the engine sees them (the adapter mirrors a reversed magnet's
 * first). A key with no valid reading (raw < 0) is skipped; a valid one is
 * recorded in `health` (he_health_record_frame must already have run for
 * this frame), and a key health has faulted is not stepped. `out` is
 * overwritten.
 */
void key_engine_he_frame(key_engine_he_t *e, he_health_t *health, const int32_t raw[KEY_ENGINE_MAX_KEYS],
                         uint8_t nkeys, int64_t now, key_step_t *out);

/**
 * Release key k because its readings stopped (he_rt_fault: it must be seen up
 * before it can press again). True when that released a key that was down.
 */
bool key_engine_he_fault(key_engine_he_t *e, uint8_t k, int64_t now);

/**
 * MX: time until the soonest debounce lockout still waiting for its resample
 * ends, over `count` keys. -1 when none is pending, 0 when one has already
 * ended.
 */
int64_t key_engine_mx_lockout_remaining_us(const debounce_state_t *keys, int count, int64_t now_us);

/**
 * The staged-change rule: true when every key in `keys` is up for every
 * reader: its debounced switch (`switch_down`), the state its backend last
 * reported (`reported_down`) and key_event's view (`event_down`, which a Hall
 * Effect key feeds). All masks are bit k = key k. Inline (always): the keypad
 * task runs it from IRAM inside its spinlock.
 */
static inline __attribute__((always_inline)) bool key_engine_staged_may_apply(uint8_t keys, uint8_t switch_down,
                                                                              uint8_t reported_down,
                                                                              uint8_t event_down)
{
    return (keys & (switch_down | reported_down | event_down)) == 0;
}

#ifdef __cplusplus
}
#endif
