#include "he_cal_capture.h"
#include <stdlib.h>
#include <string.h>

void he_cal_capture_default_cfg(he_cal_capture_cfg_t *cfg)
{
    if (!cfg) {
        return;
    }
    cfg->rest_window_samples = 64;
    cfg->rest_max_spread = 36;
    cfg->rest_min_raw = 1500;
    cfg->rest_max_raw = 2500;
    cfg->target_peaks = 5;
    cfg->min_span = 250;
    cfg->press_arm_span = 120;
    cfg->release_arm_span = 60;
    cfg->max_peak_diff = 120;
    // Twice the allowed rest spread: a released key's noise (sd ~5.6) stays
    // well inside it, a key held about 1/6 of a 450-count stroke does not.
    // On a pad an untouched key stayed within 16 counts of its calibrated
    // rest (2026-11-30, scripts/he_noise.py).
    cfg->rest_pressed_margin = 72;
    // A real press stays down 20 ms or more; median-filtered noise lasts a
    // frame or two (250 us each)
    cfg->press_arm_samples = 8;
    // Twice the presses asked for: room for a few soft ones, then an answer
    cfg->max_missed_strokes = 10;
}

void he_cal_capture_init(he_cal_capture_t *cap, const he_cal_capture_cfg_t *cfg)
{
    if (!cap) {
        return;
    }
    memset(cap, 0, sizeof(*cap));
    if (cfg) {
        cap->cfg = *cfg;
    } else {
        he_cal_capture_default_cfg(&cap->cfg);
    }
    cap->stage = HE_CAL_STAGE_REST;
    cap->rest_min = INT32_MAX;
    cap->rest_max = INT32_MIN;
    cap->press_min = INT32_MAX;
    cap->press_max = INT32_MIN;
}

bool he_cal_capture_feed_rest(he_cal_capture_t *cap, int32_t raw)
{
    if (!cap || cap->stage != HE_CAL_STAGE_REST) {
        return false;
    }

    if (raw < cap->rest_min) {
        cap->rest_min = raw;
    }
    if (raw > cap->rest_max) {
        cap->rest_max = raw;
    }
    cap->rest_sum += raw;
    cap->rest_count++;

    if (cap->rest_count < cap->cfg.rest_window_samples) {
        return false;
    }

    int32_t mean = (int32_t)((cap->rest_sum + cap->rest_count / 2) / cap->rest_count);
    int32_t spread = cap->rest_max - cap->rest_min;

    if (mean < cap->cfg.rest_min_raw || mean > cap->cfg.rest_max_raw) {
        cap->stage = HE_CAL_STAGE_FAILED;
        cap->error = HE_CAL_ERR_REST_OUT_OF_RANGE;
        return false;
    }

    if (spread > cap->cfg.rest_max_spread) {
        cap->stage = HE_CAL_STAGE_FAILED;
        cap->error = HE_CAL_ERR_REST_NOT_STILL;
        return false;
    }

    cap->calculated_rest = mean;
    cap->stage = HE_CAL_STAGE_PRESSES;
    return true;
}

static void sort_peaks(int32_t *p, uint8_t n)
{
    for (uint8_t i = 1; i < n; i++) {
        int32_t key = p[i];
        int j = (int)i - 1;
        while (j >= 0 && p[j] > key) {
            p[j + 1] = p[j];
            j--;
        }
        p[j + 1] = key;
    }
}

// A reading as one that rises with the press: mirrored about rest for a
// magnet that faces the other way
static int32_t rising(const he_cal_capture_t *cap, int32_t raw)
{
    return cap->falling ? 2 * cap->calculated_rest - raw : raw;
}

static bool finish_press_evaluation(he_cal_capture_t *cap)
{
    // Between strokes the key comes fully up. Coming up well past the
    // measured rest means rest was taken with the key partly held, so every
    // threshold built from it would be off: fail before judging the peaks.
    // (A key held deep enough during rest first looks like a switch of the
    // other polarity when it is let go; its presses then land here too.)
    int32_t up_most = rising(cap, cap->falling ? cap->press_max : cap->press_min);
    if (up_most < cap->calculated_rest - cap->cfg.rest_pressed_margin) {
        cap->stage = HE_CAL_STAGE_FAILED;
        cap->error = HE_CAL_ERR_REST_PRESSED;
        return false;
    }

    if (cap->peak_count < cap->cfg.target_peaks) {
        cap->stage = HE_CAL_STAGE_FAILED;
        cap->error = HE_CAL_ERR_TOO_FEW_PEAKS;
        return false;
    }

    int32_t sorted[HE_CAL_MAX_PEAKS];
    for (uint8_t i = 0; i < cap->peak_count; i++) {
        sorted[i] = cap->peaks[i];
    }
    sort_peaks(sorted, cap->peak_count);

    int32_t median = sorted[cap->peak_count / 2];

    if (median <= cap->calculated_rest || sorted[0] <= cap->calculated_rest) {
        cap->stage = HE_CAL_STAGE_FAILED;
        cap->error = HE_CAL_ERR_SIGNAL_NOT_RISING;
        return false;
    }

    int32_t span = median - cap->calculated_rest;
    if (span < cap->cfg.min_span) {
        cap->stage = HE_CAL_STAGE_FAILED;
        cap->error = HE_CAL_ERR_SPAN_TOO_SMALL;
        return false;
    }

    for (uint8_t i = 0; i < cap->peak_count; i++) {
        int32_t diff = abs(cap->peaks[i] - median);
        if (diff > cap->cfg.max_peak_diff) {
            cap->stage = HE_CAL_STAGE_FAILED;
            cap->error = HE_CAL_ERR_PEAKS_INCONSISTENT;
            return false;
        }
    }

    cap->result.rest = cap->calculated_rest;
    cap->result.full = rising(cap, median);  // back to what the ADC reads
    cap->result.valid = true;
    cap->stage = HE_CAL_STAGE_COMPLETE;
    cap->error = HE_CAL_ERR_NONE;
    return true;
}

static bool fail_press(he_cal_capture_t *cap, he_cal_error_t err)
{
    cap->stage = HE_CAL_STAGE_FAILED;
    cap->error = err;
    return false;
}

bool he_cal_capture_feed_press(he_cal_capture_t *cap, int32_t raw)
{
    if (!cap || cap->stage != HE_CAL_STAGE_PRESSES) {
        return false;
    }

    int32_t press_threshold = cap->calculated_rest + cap->cfg.press_arm_span;
    int32_t release_threshold = cap->calculated_rest + cap->cfg.release_arm_span;
    int32_t swing = cap->cfg.min_span / 2;

    if (raw < cap->press_min) {
        cap->press_min = raw;
    }
    if (raw > cap->press_max) {
        cap->press_max = raw;
    }
    if (!cap->direction_known) {
        int32_t away = raw - cap->calculated_rest;
        if (away >= cap->cfg.press_arm_span) {
            cap->direction_known = true;
        } else if (away <= -cap->cfg.press_arm_span) {
            cap->direction_known = true;
            cap->falling = true;
        } else {
            // Neither way yet. A movement that never gets this far is counted
            // all the same, or a key too weak to arm would wait for ever
            if (abs(away) > cap->cfg.release_arm_span) {
                cap->moving = true;
            } else if (cap->moving) {
                cap->moving = false;
                if (++cap->missed_strokes >= cap->cfg.max_missed_strokes) {
                    return fail_press(cap, HE_CAL_ERR_SPAN_TOO_SMALL);
                }
            }
            return false;
        }
        // This movement is the first stroke: it starts over below, as one
        // that rises
        cap->moving = false;
    }
    raw = rising(cap, raw);

    // Well past rest on the side away from its presses: rest was taken with
    // the key held. Fail now, not after 5 peaks: a press of a key held deep
    // then never reaches the arm level.
    if (raw < cap->calculated_rest - cap->cfg.rest_pressed_margin) {
        return fail_press(cap, HE_CAL_ERR_REST_PRESSED);
    }

    if (!cap->moving) {
        if (raw <= release_threshold) {
            return false;
        }
        cap->moving = true;
        cap->in_stroke = false;
        cap->above_arm = 0;
        cap->current_stroke_peak = raw;
    }

    if (raw > cap->current_stroke_peak) {
        cap->current_stroke_peak = raw;
    }
    // Counted over the whole movement, not in a row: a press peaking just
    // past the arm level dips under it on noise
    if (raw >= press_threshold && cap->above_arm < UINT8_MAX) {
        cap->above_arm++;
    }
    if (!cap->in_stroke && cap->above_arm >= cap->cfg.press_arm_samples) {
        cap->in_stroke = true;
        cap->swing_down = false;
        cap->swing_high = raw;
    }

    if (raw <= release_threshold) {
        // Stroke finished
        cap->moving = false;
        if (!cap->in_stroke) {
            // Moved, but never held at the arm level: too weak, or a blip
            if (++cap->missed_strokes >= cap->cfg.max_missed_strokes) {
                return fail_press(cap, HE_CAL_ERR_SPAN_TOO_SMALL);
            }
            return false;
        }
        cap->in_stroke = false;
        if (cap->peak_count < HE_CAL_MAX_PEAKS) {
            cap->peaks[cap->peak_count++] = cap->current_stroke_peak;
        }
        if (cap->peak_count == cap->cfg.target_peaks) {
            return finish_press_evaluation(cap);
        }
        return false;
    }

    if (cap->in_stroke) {
        // Down and up again by half the minimum span without coming back to
        // the release level: a re-press inside one stroke that never ends,
        // so none of these presses would ever count
        if (!cap->swing_down) {
            if (raw > cap->swing_high) {
                cap->swing_high = raw;
            } else if (raw <= cap->swing_high - swing) {
                cap->swing_down = true;
                cap->swing_low = raw;
            }
        } else if (raw < cap->swing_low) {
            cap->swing_low = raw;
        } else if (raw >= cap->swing_low + swing) {
            cap->swing_down = false;
            cap->swing_high = raw;
            if (++cap->unreleased_strokes >= cap->cfg.max_missed_strokes) {
                return fail_press(cap, HE_CAL_ERR_TOO_FEW_PEAKS);
            }
        }
    }

    return false;
}

he_cal_error_t he_cal_capture_process(const he_cal_capture_cfg_t *cfg,
                                      const int32_t *rest_samples, size_t rest_len,
                                      const int32_t *press_samples, size_t press_len,
                                      he_calibration_t *out_cal)
{
    he_cal_capture_t cap;
    he_cal_capture_init(&cap, cfg);

    for (size_t i = 0; i < rest_len; i++) {
        if (he_cal_capture_feed_rest(&cap, rest_samples[i])) {
            break;
        }
        if (cap.stage == HE_CAL_STAGE_FAILED) {
            return cap.error;
        }
    }

    if (cap.stage != HE_CAL_STAGE_PRESSES) {
        return cap.error ? cap.error : HE_CAL_ERR_REST_NOT_STILL;
    }

    for (size_t i = 0; i < press_len; i++) {
        if (he_cal_capture_feed_press(&cap, press_samples[i])) {
            break;
        }
        if (cap.stage == HE_CAL_STAGE_FAILED) {
            return cap.error;
        }
    }

    if (cap.stage == HE_CAL_STAGE_PRESSES && cap.peak_count < cap.cfg.target_peaks) {
        return HE_CAL_ERR_TOO_FEW_PEAKS;
    }

    if (cap.stage == HE_CAL_STAGE_COMPLETE) {
        if (out_cal) {
            *out_cal = cap.result;
        }
        return HE_CAL_ERR_NONE;
    }

    return cap.error;
}

const char *he_cal_error_to_name(he_cal_error_t err)
{
    switch (err) {
    case HE_CAL_ERR_NONE:
        return "None";
    case HE_CAL_ERR_REST_NOT_STILL:
        return "Rest not still";
    case HE_CAL_ERR_REST_OUT_OF_RANGE:
        return "Rest out of range";
    case HE_CAL_ERR_REST_PRESSED:
        return "Rest taken while pressed";
    case HE_CAL_ERR_SIGNAL_NOT_RISING:
        return "Signal not rising on press";
    case HE_CAL_ERR_SPAN_TOO_SMALL:
        return "Travel span too small";
    case HE_CAL_ERR_PEAKS_INCONSISTENT:
        return "Press peaks inconsistent";
    case HE_CAL_ERR_TOO_FEW_PEAKS:
        return "Too few presses detected";
    case HE_CAL_ERR_TOO_MANY_PEAKS:
        return "Too many presses detected";
    default:
        return "Unknown error";
    }
}
