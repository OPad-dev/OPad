// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "input/key_engine.h"

/*
 * The key engine (input/key_engine.c), the code the pad runs between a
 * module's readings and the keys it reports.
 */

// Plain mode: press at 600, release at 500
static const he_rt_params_t PLAIN = {
    .actuation = 600, .release = 500, .top_reset = 400,
    .rt_press = 50, .rt_release = 50, .peak_cap = INT32_MAX,
};
// What an uncalibrated (locked) pad runs: never presses (he_backend.c)
static const he_rt_params_t NEVER = {
    .actuation = INT32_MAX, .release = -1, .top_reset = -1,
    .rt_press = 1, .rt_release = 1, .peak_cap = INT32_MAX,
};

typedef struct {
    key_engine_he_t e;
    he_health_t h;
    int64_t now;
} rig_t;

static void rig_init(rig_t *r, const he_rt_params_t *p, uint8_t nkeys)
{
    memset(r, 0, sizeof(*r));
    r->now = 1000;
    he_health_init(&r->h, r->now);
    he_health_set_keys(&r->h, nkeys);
    for (int k = 0; k < KEY_ENGINE_MAX_KEYS; k++) {
        he_rt_init(&r->e.rt[k], p);
    }
}

// One frame with these readings (-1 = no valid reading), 50 us after the last
static key_step_t frame(rig_t *r, uint8_t nkeys, int32_t k1, int32_t k2, int32_t k3)
{
    const int32_t raw[KEY_ENGINE_MAX_KEYS] = {k1, k2, k3};
    r->now += 50;
    he_health_record_frame(&r->h, r->now);
    key_step_t s = {.changed = 0xFF, .pressed = 0xFF};
    key_engine_he_frame(&r->e, &r->h, raw, nkeys, r->now, &s);
    return s;
}

static void test_press_and_release_report_edges(void)
{
    rig_t r;
    rig_init(&r, &PLAIN, 2);
    // Seen up first (he_rt_init: no press before a reading at or below release)
    key_step_t s = frame(&r, 2, 300, 300, -1);
    assert(s.changed == 0 && s.pressed == 0);

    s = frame(&r, 2, 700, 300, -1);
    assert(s.changed == 0x1 && s.pressed == 0x1);
    assert(r.e.down[0] && !r.e.down[1]);
    assert(r.e.edge_us[0] == r.now);
    int64_t press_at = r.now;

    // Held: no change, no count, the edge time stays the press's
    s = frame(&r, 2, 720, 300, -1);
    assert(s.changed == 0 && s.pressed == 0);
    assert(r.e.edge_us[0] == press_at);

    // Release: a change, never a count
    s = frame(&r, 2, 450, 300, -1);
    assert(s.changed == 0x1 && s.pressed == 0);
    assert(!r.e.down[0]);
    assert(r.e.edge_us[0] == r.now);
    printf("ok press and release\n");
}

static void test_both_keys_in_one_frame(void)
{
    rig_t r;
    rig_init(&r, &PLAIN, 3);
    frame(&r, 3, 300, 300, 300);
    key_step_t s = frame(&r, 3, 700, 300, 700);
    assert(s.changed == 0x5 && s.pressed == 0x5);
    s = frame(&r, 3, 450, 700, 700);
    assert(s.changed == 0x3 && s.pressed == 0x2);
    printf("ok several keys in one frame\n");
}

static void test_only_nkeys_are_stepped(void)
{
    rig_t r;
    rig_init(&r, &PLAIN, 2);
    frame(&r, 2, 300, 300, 300);
    // Key 3 reads pressed, but a V1 module has two keys
    key_step_t s = frame(&r, 2, 300, 300, 700);
    assert(s.changed == 0 && !r.e.down[2]);
    printf("ok only the module's keys\n");
}

static void test_invalid_reading_is_skipped(void)
{
    rig_t r;
    rig_init(&r, &PLAIN, 2);
    frame(&r, 2, 300, 300, -1);
    frame(&r, 2, 700, 300, -1);
    // No valid reading: the key keeps its state, and health is not told it is fine
    int64_t last_valid = r.h.last_valid_us[0];
    key_step_t s = frame(&r, 2, -1, 300, -1);
    assert(s.changed == 0 && r.e.down[0]);
    assert(r.h.last_valid_us[0] == last_valid);
    assert(r.h.last_valid_us[1] == r.now);
    printf("ok invalid reading skipped\n");
}

static void test_faulted_key_is_not_stepped(void)
{
    rig_t r;
    rig_init(&r, &PLAIN, 2);
    frame(&r, 2, 300, 300, -1);
    r.h.key_faulted[0] = true;
    key_step_t s = frame(&r, 2, 700, 300, -1);
    assert(s.changed == 0 && s.pressed == 0 && !r.e.down[0]);
    // The valid reading still counts for health, so the fault can clear
    assert(r.h.last_valid_us[0] == r.now);
    printf("ok faulted key not stepped\n");
}

static void test_fault_releases_and_needs_seen_up(void)
{
    rig_t r;
    rig_init(&r, &PLAIN, 2);
    frame(&r, 2, 300, 300, -1);
    frame(&r, 2, 700, 300, -1);
    assert(r.e.down[0]);

    r.now += 10;
    assert(key_engine_he_fault(&r.e, 0, r.now));
    assert(!r.e.down[0] && r.e.edge_us[0] == r.now);
    // A key that was up: nothing to release
    assert(!key_engine_he_fault(&r.e, 1, r.now));

    // Readings back with the key still held: recovery never presses it
    key_step_t s = frame(&r, 2, 700, 300, -1);
    assert(s.pressed == 0 && !r.e.down[0]);
    // Seen up, then pressed: a real press
    frame(&r, 2, 300, 300, -1);
    s = frame(&r, 2, 700, 300, -1);
    assert(s.pressed == 0x1 && r.e.down[0]);
    printf("ok fault releases, recovery never presses\n");
}

static void test_locked_pad_never_presses(void)
{
    rig_t r;
    rig_init(&r, &NEVER, 3);
    for (int32_t v = 0; v <= 4095; v += 15) {
        key_step_t s = frame(&r, 3, v, 4095 - v, v);
        assert(s.changed == 0 && s.pressed == 0);
    }
    printf("ok locked pad never presses\n");
}

// keypad.c's masks: keys 1 and 2 together, key 3 on its own
#define K1 0x1
#define K2 0x2
#define K3 0x4
#define K12 (K1 | K2)

static void test_staged_change_waits_for_every_reader(void)
{
    // Every key up everywhere: applies
    assert(key_engine_staged_may_apply(K12, 0, 0, 0));
    assert(key_engine_staged_may_apply(K3, 0, 0, 0));

    // Key 1 or 2 down for any one reader (MX switch, last report, key_event,
    // which an HE key feeds) holds a keys 1+2 change
    for (uint8_t k = K1; k <= K2; k <<= 1) {
        assert(!key_engine_staged_may_apply(K12, k, 0, 0));
        assert(!key_engine_staged_may_apply(K12, 0, k, 0));
        assert(!key_engine_staged_may_apply(K12, 0, 0, k));
    }
    // ... but not a key 3 change (F1-01: key 3 waits for key 3 alone)
    assert(key_engine_staged_may_apply(K3, K12, K12, K12));

    // Key 3 held, for each reader: its usage and game keys wait
    assert(!key_engine_staged_may_apply(K3, K3, 0, 0));
    assert(!key_engine_staged_may_apply(K3, 0, K3, 0));
    assert(!key_engine_staged_may_apply(K3, 0, 0, K3));
    // ... and a keys 1+2 change does not
    assert(key_engine_staged_may_apply(K12, K3, K3, K3));
    printf("ok staged changes wait for their keys, key 3 included\n");
}

static void test_mx_lockout_remaining(void)
{
    debounce_state_t k[3];
    for (int i = 0; i < 3; i++) {
        debounce_init(&k[i], false);
    }
    // No lockout: sleep until notified
    assert(key_engine_mx_lockout_remaining_us(k, 3, 1000) == -1);

    // A press on key 2 at t=1000 with a 5 ms lockout
    assert(debounce_step(&k[1], 1000, true, DEBOUNCE_SOURCE_EDGE, 5000) == DEBOUNCE_ACTION_PRESS);
    assert(key_engine_mx_lockout_remaining_us(k, 3, 1000) == 5000);
    assert(key_engine_mx_lockout_remaining_us(k, 3, 4000) == 2000);
    // The soonest of two
    assert(debounce_step(&k[2], 3000, true, DEBOUNCE_SOURCE_EDGE, 1000) == DEBOUNCE_ACTION_PRESS);
    assert(key_engine_mx_lockout_remaining_us(k, 3, 3500) == 500);
    // One already over: resample now
    assert(key_engine_mx_lockout_remaining_us(k, 3, 4000) == 0);
    // Only the first `count` keys
    assert(key_engine_mx_lockout_remaining_us(k, 2, 4000) == 2000);
    // Resampled: no longer waited for
    assert(debounce_step(&k[2], 4000, true, DEBOUNCE_SOURCE_RESAMPLE, 1000) == DEBOUNCE_ACTION_NONE);
    assert(key_engine_mx_lockout_remaining_us(k, 3, 4000) == 2000);
    printf("ok MX lockout wait\n");
}

int main(void)
{
    printf("=== Key engine host tests ===\n");
    test_press_and_release_report_edges();
    test_both_keys_in_one_frame();
    test_only_nkeys_are_stepped();
    test_invalid_reading_is_skipped();
    test_faulted_key_is_not_stepped();
    test_fault_releases_and_needs_seen_up();
    test_locked_pad_never_presses();
    test_staged_change_waits_for_every_reader();
    test_mx_lockout_remaining();
    printf("All key engine tests passed\n");
    return 0;
}
