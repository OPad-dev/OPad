#include "he_params.h"

#include <stddef.h>

static uint16_t clamp_pct(uint16_t v, uint32_t *result)
{
    if (v > HE_PCT_FULL) {
        *result |= HE_PARAMS_SETTING_CLAMPED;
        return HE_PCT_FULL;
    }
    return v;
}

// A share of the span in counts, rounded to nearest
static int32_t pct_to_counts(int32_t span, uint16_t pct)
{
    return (span * (int32_t)pct + HE_PCT_FULL / 2) / HE_PCT_FULL;
}

// A movement in counts, at least `floor`; `flag` set if it had to be raised
static int32_t movement(int32_t span, uint16_t pct, int32_t floor, uint32_t flag, uint32_t *result)
{
    int32_t c = pct_to_counts(span, pct);
    if (c < floor) {
        *result |= flag;
        return floor;
    }
    return c;
}

uint32_t he_params_build(const he_key_settings_t *s, const he_calibration_t *cal,
                         const he_limits_t *lim, he_rt_params_t *out)
{
    if (s == NULL || cal == NULL || lim == NULL || out == NULL) {
        return HE_PARAMS_BAD_LIMITS;
    }
    if (lim->min_movement < 1 || lim->min_top_reset < 1) {
        return HE_PARAMS_BAD_LIMITS;
    }
    if (cal->rest < 0 || cal->full > HE_RAW_MAX || cal->full <= cal->rest) {
        return HE_PARAMS_BAD_CALIBRATION;
    }

    uint32_t result = HE_PARAMS_OK;
    int32_t span = cal->full - cal->rest;

    he_rt_params_t p = {
        .rapid_trigger = s->rapid_trigger,
        .continuous = s->rapid_trigger && s->continuous,
    };
    if (p.rapid_trigger && !cal->valid) {
        result |= HE_PARAMS_RT_NEEDS_CALIBRATION;
        p.rapid_trigger = false;
        p.continuous = false;
    }

    // Below these the sensor's own noise could press a key or hold it down.
    // no_floor (the owner's per-key choice) uses the settings as they are.
    int32_t rest_floor = s->no_floor ? 1 : lim->min_top_reset;
    int32_t move_floor = s->no_floor ? 1 : lim->min_movement;

    int32_t top = pct_to_counts(span, clamp_pct(s->top_reset, &result));
    if (top < rest_floor) {
        result |= HE_PARAMS_TOP_RESET_RAISED;
        top = rest_floor;
    }

    int32_t hyst = movement(span, clamp_pct(s->release_hyst, &result), move_floor,
                            HE_PARAMS_HYST_RAISED, &result);
    // The press point is the owner's. It gives way only to the noise: the
    // release point must clear the noise at rest, and the key needs a
    // movement the noise cannot make between its two points. A release
    // distance or a top reset that does not fit under it is what gets shorter.
    int32_t act = pct_to_counts(span, clamp_pct(s->actuation, &result));
    if (act < rest_floor + move_floor) {
        result |= HE_PARAMS_ACTUATION_RAISED;
        act = rest_floor + move_floor;
    }
    int32_t rel = act - hyst;
    if (p.continuous) {
        // Continuous rapid trigger leaves at top_reset; release only re-arms
        // the key there, so it just stays at or above it
        if (top > act - move_floor) {
            result |= HE_PARAMS_TOP_RESET_LOWERED;
            top = act - move_floor;
        }
        if (rel < top) {
            rel = top;
        }
    } else {
        if (rel < rest_floor) {
            result |= HE_PARAMS_RELEASE_SHORTENED;
            rel = rest_floor;
        }
        if (top > rel) {
            top = rel;  // unused outside continuous; keeps the ordering
        }
    }
    p.actuation = cal->rest + act;
    p.release = cal->rest + rel;
    p.top_reset = cal->rest + top;

    p.rt_press = movement(span, clamp_pct(s->rt_press, &result), move_floor,
                          HE_PARAMS_RT_PRESS_RAISED, &result);
    p.rt_release = movement(span, clamp_pct(s->rt_release, &result), move_floor,
                            HE_PARAMS_RT_RELEASE_RAISED, &result);
    if (!p.rapid_trigger) {
        // Unused in plain mode: report only what applies
        result &= ~(HE_PARAMS_RT_PRESS_RAISED | HE_PARAMS_RT_RELEASE_RAISED);
    }

    uint16_t bdz = clamp_pct(s->bottom_dz, &result);
    p.peak_cap = INT32_MAX;
    if (bdz > 0) {
        p.peak_cap = cal->full - pct_to_counts(span, bdz);
        if (p.peak_cap < p.actuation) {
            result |= HE_PARAMS_BOTTOM_DZ_REDUCED;
            p.peak_cap = p.actuation;
        }
    }

    *out = p;
    return result;
}
