#include "counter_sync_rules.h"
#include <stdio.h>

bool counters_validate_sync_acceptance(
    uint32_t current_gen, uint64_t current_k1, uint64_t current_k2, uint64_t current_k3,
    uint32_t host_gen, uint64_t host_k1, uint64_t host_k2, const uint64_t *host_k3,
    bool force, char *err_msg, size_t err_msg_len)
{
    if (!force) {
        if (host_gen < current_gen) {
            if (err_msg && err_msg_len > 0) {
                snprintf(err_msg, err_msg_len, "stale generation");
            }
            return false;
        }
        if (host_gen == current_gen &&
            (host_k1 < current_k1 || host_k2 < current_k2 || (host_k3 && *host_k3 < current_k3))) {
            if (err_msg && err_msg_len > 0) {
                snprintf(err_msg, err_msg_len, "non-monotonic");
            }
            return false;
        }
    }
    return true;
}

bool counters_keys_quiet(int64_t now_us, const int64_t *last_press_us, size_t n_keys)
{
    for (size_t i = 0; i < n_keys; i++) {
        if (last_press_us[i] > 0 && (now_us - last_press_us[i]) < COUNTERS_CHECKPOINT_QUIET_US) {
            return false;
        }
    }
    return true;
}

bool counters_checkpoint_due(bool dirty, int64_t now_us, const int64_t *last_press_us,
                             size_t n_keys)
{
    return dirty && counters_keys_quiet(now_us, last_press_us, n_keys);
}
