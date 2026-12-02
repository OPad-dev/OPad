// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#include <assert.h>
#include <stdio.h>
#include "input/he_cal_policy.h"

/* The calibration lock and start policy (input/he_cal_policy.h, D7). */

// Two-key (V1) view of the 3-key API (HE_KEYS_MAX)
static inline bool locked2(bool running, bool v1, bool v2)
{
    he_calibration_t cal[HE_KEYS_MAX] = {{.valid = v1}, {.valid = v2}, {.valid = false}};
    return he_cal_is_locked_decision(running, cal, 2);
}

static void test_lock_decision(void)
{
    // Never locked on MX (he_running == false)
    assert(!locked2(false, false, false));
    assert(!locked2(false, true, false));
    assert(!locked2(false, false, true));
    assert(!locked2(false, true, true));

    // Locked when HE running and either key uncalibrated
    assert(locked2(true, false, false));
    assert(locked2(true, true, false));
    assert(locked2(true, false, true));

    // Unlocked when both keys are calibrated
    assert(!locked2(true, true, true));

    printf("✓ test_lock_decision passed\n");
}

static void test_three_key_lock(void)
{
    // A key 3 without calibration keeps a three-key pad locked; with two keys it is never looked at
    he_calibration_t cal[HE_KEYS_MAX] = {{.valid = true}, {.valid = true}, {.valid = false}};
    assert(he_cal_is_locked_decision(true, cal, 3));
    assert(!he_cal_is_locked_decision(true, cal, 2));
    // No calibration array at all: not locked (nothing to judge)
    assert(!he_cal_is_locked_decision(true, NULL, 3));
    printf("✓ test_three_key_lock passed\n");
}

static void test_lock_screen_mode(void)
{
    const int64_t wait_us = 5000000;

    // 1. Capable host connected -> USE_APP regardless of boot time
    assert(he_cal_lock_screen_mode(true, false, 0, wait_us) == HE_LOCK_SCREEN_USE_APP);
    assert(he_cal_lock_screen_mode(true, false, 6000000, wait_us) == HE_LOCK_SCREEN_USE_APP);

    // 2. No capable host (or old host with capability false) within 5 s window -> WAIT_FOR_APP
    assert(he_cal_lock_screen_mode(false, false, 0, wait_us) == HE_LOCK_SCREEN_WAIT_FOR_APP);
    assert(he_cal_lock_screen_mode(false, false, 4999999, wait_us) == HE_LOCK_SCREEN_WAIT_FOR_APP);

    // 3. Past 5 s window with no capable host -> NO_APP_BUTTON
    assert(he_cal_lock_screen_mode(false, false, 5000000, wait_us) == HE_LOCK_SCREEN_NO_APP_BUTTON);
    assert(he_cal_lock_screen_mode(false, false, 8000000, wait_us) == HE_LOCK_SCREEN_NO_APP_BUTTON);

    // 4. Capable host disconnects (even within 5 s window) -> NO_APP_BUTTON immediately
    assert(he_cal_lock_screen_mode(false, true, 1000000, wait_us) == HE_LOCK_SCREEN_NO_APP_BUTTON);

    printf("✓ test_lock_screen_mode passed\n");
}

static void test_start_refusals(void)
{
    const char *reason = NULL;

    // Refused on MX (he_running == false)
    assert(he_cal_can_start(false, true, false, &reason) == HE_CAL_START_REFUSED_NOT_HE);
    assert(reason != NULL);

    // Refused in PLAYING/COOLDOWN (is_idle == false)
    assert(he_cal_can_start(true, false, false, &reason) == HE_CAL_START_REFUSED_NOT_IDLE);
    assert(reason != NULL);

    // Refused while already calibrating
    assert(he_cal_can_start(true, true, true, &reason) == HE_CAL_START_REFUSED_BUSY);
    assert(reason != NULL);

    // Allowed when HE running, IDLE, and not already calibrating
    assert(he_cal_can_start(true, true, false, &reason) == HE_CAL_START_OK);
    assert(reason == NULL);

    printf("✓ test_start_refusals passed\n");
}

int main(void)
{
    printf("=== Running Hall Effect calibration policy host tests ===\n");
    test_lock_decision();
    test_three_key_lock();
    test_lock_screen_mode();
    test_start_refusals();
    printf("All Hall Effect calibration policy tests passed successfully!\n");
    return 0;
}
