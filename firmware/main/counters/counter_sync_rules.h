#pragma once

#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * @brief Pure function to validate counter synchronization acceptance rules (§13, P1-1).
 * Safe to call on host. @p host_k3 is NULL when the sync leaves Key 3's count
 * alone; when set, it may only go down with force, like keys 1 and 2.
 */
bool counters_validate_sync_acceptance(
    uint32_t current_gen, uint64_t current_k1, uint64_t current_k2, uint64_t current_k3,
    uint32_t host_gen, uint64_t host_k1, uint64_t host_k2, const uint64_t *host_k3,
    bool force, char *err_msg, size_t err_msg_len);

/** Quiet time after the last keypress before dirty counters or settings are written */
#define COUNTERS_CHECKPOINT_QUIET_US   (30LL * 1000000)

/**
 * @brief True when no key has been pressed for COUNTERS_CHECKPOINT_QUIET_US.
 * @p last_press_us holds each key's last press time (0: never pressed since
 * boot). A flash write stalls the key core, so nothing is written on a
 * timer while keys are in use (DEC-4). Safe to call on host.
 */
bool counters_keys_quiet(int64_t now_us, const int64_t *last_press_us, size_t n_keys);

/**
 * @brief Pure debounced-checkpoint policy. Safe to call on host.
 * Write when the counters changed and the keys are quiet
 * (counters_keys_quiet). There is no upper bound on the wait: a host
 * suspend, a sync, the end of a cooldown and a restart write at once.
 */
bool counters_checkpoint_due(bool dirty, int64_t now_us, const int64_t *last_press_us,
                             size_t n_keys);

#ifdef __cplusplus
}
#endif
