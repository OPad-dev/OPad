// SPDX-FileCopyrightText: 2026 GFerreiroS <info@gferreiro.com>
// SPDX-License-Identifier: GPL-3.0-or-later
#include "key_engine.h"

// IRAM through linker.lf (key_engine noflash): called from the sampler task
// every frame

void key_engine_he_frame(key_engine_he_t *e, he_health_t *health, const int32_t raw[KEY_ENGINE_MAX_KEYS],
                         uint8_t nkeys, int64_t now, key_step_t *out)
{
    out->changed = 0;
    out->pressed = 0;
    for (int k = 0; k < nkeys; k++) {
        if (raw[k] < 0) {
            continue;
        }
        he_health_record_valid(health, k, now);
        if (he_health_is_key_faulted(health, k)) {
            continue;
        }
        he_rt_event_t ev = he_rt_step(&e->rt[k], raw[k]);
        if (ev != HE_RT_NONE) {
            e->down[k] = ev == HE_RT_DOWN;
            e->edge_us[k] = now;
            out->changed |= (uint8_t)(1u << k);
            if (ev == HE_RT_DOWN) {
                out->pressed |= (uint8_t)(1u << k);
            }
        }
    }
}

bool key_engine_he_fault(key_engine_he_t *e, uint8_t k, int64_t now)
{
    if (he_rt_fault(&e->rt[k]) == HE_RT_UP) {
        e->down[k] = false;
        e->edge_us[k] = now;
        return true;
    }
    return false;
}

int64_t key_engine_mx_lockout_remaining_us(const debounce_state_t *keys, int count, int64_t now_us)
{
    int64_t min_rem_us = -1;
    for (int i = 0; i < count; i++) {
        if (!keys[i].resampled && keys[i].lockout_end_us > 0) {
            int64_t rem = keys[i].lockout_end_us - now_us;
            if (rem <= 0) {
                return 0;
            }
            if (min_rem_us < 0 || rem < min_rem_us) {
                min_rem_us = rem;
            }
        }
    }
    return min_rem_us;
}
