#pragma once

/*
 * Pure-C Hall Effect health monitoring and back-off state machine.
 * docs/specs/v2-hall-effect-decisions.md D1, OPEN G.
 *
 * Decisions:
 * 1. Key fault: a key without a valid conversion for HE_STALL_US is faulted
 *    and released. Once readings return, it must be seen up (he_rt_fault)
 *    before it can press again.
 * 2. ADC stall: no DMA frames for HE_STALL_US faults both keys and triggers
 *    an ADC restart with exponential back-off (10 ms -> 1 s).
 * 3. Module probe pause: pausing the ADC to read module ID is not counted
 *    as an ADC stall.
 * 4. Module absence: both keys faulted for HE_ABSENT_US indicates module removed.
 * 5. Back-off reset: 1 second of continuous healthy ADC operation resets back-off.
 * 6. A late check: time a check comes later than HE_CHECK_US after the last
 *    is time he_task did not run, and then the sampler may not have either
 *    (a flash write stops the whole chip). That time is taken out of every
 *    reading's age, so only silence he_task was awake for makes a stall or a
 *    key fault.
 *
 * Pure C, no ESP-IDF/FreeRTOS, fully host-tested.
 */

#include <stdbool.h>
#include <stdint.h>
#include "input/he_params.h"

#ifdef __cplusplus
extern "C" {
#endif

// A flash write stops the sampler and he_task alike for up to 65 ms. Which
// of the two runs first after it is not fixed (same core, same priority), and
// when he_task did, it took the pause for a stall: 2 of 40 on a pad,
// 2026-12-02, scripts/he_stall_test.py. Hence decision 6 above. Not yet
// stressed with display and USB load (OPEN G).
#define HE_STALL_US               5000
// he_task checks this often (he_backend.c)
#define HE_CHECK_US               2000
#define HE_RESTART_BACKOFF_MIN_US 10000
#define HE_RESTART_BACKOFF_MAX_US 1000000
#define HE_ABSENT_US              100000
#define HE_HEALTHY_RESET_US       1000000
// Frames in a row that must each carry a valid reading before a faulted key
// is trusted again: 1 ms on V3 (50 us frames). A floating MISO passes the
// CRC-8 now and then, never this many times in a row (F2-01).
#define HE_CLEAR_FRAMES           20

typedef struct {
    int64_t last_check_us;           // the previous he_health_check
    int64_t last_frame_us;
    uint8_t keys;                    // keys watched: 2 after he_health_init, 3 on the pad
    int64_t last_valid_us[HE_KEYS_MAX];
    bool    key_faulted[HE_KEYS_MAX];
    int64_t fault_since_us[HE_KEYS_MAX];
    // Frames seen, and per key the frame of its last valid reading and how
    // many frames in a row up to it carried one (saturates)
    uint32_t frames;
    uint32_t valid_frame[HE_KEYS_MAX];
    uint16_t valid_run[HE_KEYS_MAX];

    bool    adc_ok;
    int64_t backoff_us;
    int64_t retry_at_us;
    int64_t healthy_since_us;
} he_health_t;

typedef struct {
    bool adc_stalled;
    bool key_fault_started[HE_KEYS_MAX];
    bool key_fault_cleared[HE_KEYS_MAX];
} he_health_check_result_t;

/**
 * Initialize health state machine.
 */
void he_health_init(he_health_t *h, int64_t now);
/** Watch this many keys (2 or 3; after he_health_init, which sets 2). */
void he_health_set_keys(he_health_t *h, uint8_t keys);

/**
 * Resync health: marks all readings fresh from now on.
 */
void he_health_resync(he_health_t *h, int64_t now);

/**
 * Inlined ISR hooks to update timestamps without function call overhead.
 */
static inline void he_health_record_frame(he_health_t *h, int64_t now)
{
    h->last_frame_us = now;
    h->frames++;
}

/** A valid reading for key k in the frame just recorded (he_health_record_frame first) */
static inline void he_health_record_valid(he_health_t *h, int k, int64_t now)
{
    h->last_valid_us[k] = now;
    if (h->valid_frame[k] + 1 == h->frames) {
        if (h->valid_run[k] < UINT16_MAX) {
            h->valid_run[k]++;
        }
    } else if (h->valid_frame[k] != h->frames) {
        h->valid_run[k] = 1;
    }
    h->valid_frame[k] = h->frames;
}

static inline bool he_health_is_key_faulted(const he_health_t *h, int k)
{
    return h->key_faulted[k];
}

/**
 * Periodic health check (runs in he_task).
 */
he_health_check_result_t he_health_check(he_health_t *h, int64_t now);

/**
 * Check if both keys have been absent/faulted long enough to count as unplugged.
 */
bool he_health_keys_absent(const he_health_t *h, int64_t now);

/**
 * Handle ADC stall detected: schedules restart retry.
 */
void he_health_on_adc_stalled(he_health_t *h, int64_t now);

/**
 * Check if an ADC restart should be attempted.
 */
bool he_health_should_retry_adc(const he_health_t *h, int64_t now);

/**
 * Record result of an ADC restart attempt.
 */
void he_health_on_adc_restart_result(he_health_t *h, int64_t now, bool success);

/**
 * Periodic back-off step: resets back-off after 1s of healthy operation.
 */
void he_health_step_backoff(he_health_t *h, int64_t now);

/**
 * Module probe handshake done: updates frame timestamp so pause is not a stall.
 */
void he_health_on_probe_done(he_health_t *h, int64_t now);

#ifdef __cplusplus
}
#endif
