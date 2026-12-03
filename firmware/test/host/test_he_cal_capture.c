#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "input/he_cal_capture.h"

// Batch helper: rest samples, then press samples, then the verdict. The pad
// feeds one sample at a time (he_cal_runner.c); this drives the same calls.
static he_cal_error_t he_cal_capture_process(const he_cal_capture_cfg_t *cfg,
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

// Deterministic LCG for reproducible noise
static uint32_t s_prng = 123456789;
static int32_t prng_noise_sd5(void)
{
    // Sum of 6 uniform random numbers in [0, 7] - 21 -> mean 0, sd ~ 5.6 counts
    int32_t sum = 0;
    for (int i = 0; i < 6; i++) {
        s_prng = s_prng * 1664525u + 1013904223u;
        sum += (int32_t)((s_prng >> 24) & 0x07);
    }
    return sum - 21;
}

// Generate rest stream
static void make_rest(int32_t *buf, size_t n, int32_t rest_center)
{
    for (size_t i = 0; i < n; i++) {
        buf[i] = rest_center + prng_noise_sd5();
    }
}

// Generate a smooth stroke from rest up to peak and back down to rest
static size_t make_stroke(int32_t *buf, size_t max_len, int32_t rest, int32_t peak)
{
    size_t idx = 0;
    // Rise: 10 steps
    for (int step = 1; step <= 10 && idx < max_len; step++) {
        int32_t target = rest + (peak - rest) * step / 10;
        buf[idx++] = target + prng_noise_sd5();
    }
    // Peak hold: 10 steps (2.5 ms at 4 kHz; a real press is held longer, and
    // a stroke must stay armed for press_arm_samples to count)
    for (int step = 0; step < 10 && idx < max_len; step++) {
        buf[idx++] = peak + prng_noise_sd5();
    }
    // Fall: 10 steps
    for (int step = 9; step >= 0 && idx < max_len; step--) {
        int32_t target = rest + (peak - rest) * step / 10;
        buf[idx++] = target + prng_noise_sd5();
    }
    // Settle at rest: 5 steps
    for (int step = 0; step < 5 && idx < max_len; step++) {
        buf[idx++] = rest + prng_noise_sd5();
    }
    return idx;
}

static void test_normal_presses_and_median_peak(void)
{
    // Bench numbers: rest ~2086, normal press +450, hard presses up to +540
    int32_t rest_samples[100];
    make_rest(rest_samples, 100, 2086);

    // 5 strokes: 3 normal (+440, +450, +460) and 2 hard bottoming-out (+520, +540)
    int32_t peak_deltas[5] = {440, 450, 460, 520, 540};
    int32_t press_samples[500];
    size_t press_len = 0;
    for (int i = 0; i < 5; i++) {
        press_len += make_stroke(press_samples + press_len, sizeof(press_samples)/sizeof(press_samples[0]) - press_len,
                                 2086, 2086 + peak_deltas[i]);
    }

    he_cal_capture_cfg_t cfg;
    he_cal_capture_default_cfg(&cfg);
    cfg.max_peak_diff = 120; // 540 - 460 = 80 <= 120, acceptable variation

    he_calibration_t cal;
    he_cal_error_t err = he_cal_capture_process(&cfg, rest_samples, 100, press_samples, press_len, &cal);

    assert(err == HE_CAL_ERR_NONE);
    assert(cal.valid);
    // Rest should be within a few counts of 2086
    assert(abs(cal.rest - 2086) <= 5);
    // Median peak delta is 460 (sorted: 440, 450, 460, 520, 540 -> index 2 is 460)
    // The hardest press was 2086 + 540 = 2626, but the median is ~2546!
    assert(abs(cal.full - (2086 + 460)) <= 10);
    assert(cal.full < 2086 + 520); // NOT the hardest press!

    printf("✓ test_normal_presses_and_median_peak passed (rest=%ld, full=%ld, median selected over hardest)\n",
           (long)cal.rest, (long)cal.full);
}

static void test_reject_inconsistent_peaks(void)
{
    int32_t rest_samples[100];
    make_rest(rest_samples, 100, 2086);

    // Wildly inconsistent peaks: +200, +250, +450, +650, +800
    int32_t peak_deltas[5] = {200, 250, 450, 650, 800};
    int32_t press_samples[500];
    size_t press_len = 0;
    for (int i = 0; i < 5; i++) {
        press_len += make_stroke(press_samples + press_len, sizeof(press_samples)/sizeof(press_samples[0]) - press_len,
                                 2086, 2086 + peak_deltas[i]);
    }

    he_cal_capture_cfg_t cfg;
    he_cal_capture_default_cfg(&cfg);
    cfg.max_peak_diff = 100;

    he_calibration_t cal;
    he_cal_error_t err = he_cal_capture_process(&cfg, rest_samples, 100, press_samples, press_len, &cal);
    assert(err == HE_CAL_ERR_PEAKS_INCONSISTENT);

    printf("✓ test_reject_inconsistent_peaks passed (error %d)\n", (int)err);
}

static void test_reject_too_few_peaks(void)
{
    int32_t rest_samples[100];
    make_rest(rest_samples, 100, 2086);

    // Only 3 strokes instead of 5
    int32_t peak_deltas[3] = {450, 450, 450};
    int32_t press_samples[500];
    size_t press_len = 0;
    for (int i = 0; i < 3; i++) {
        press_len += make_stroke(press_samples + press_len, sizeof(press_samples)/sizeof(press_samples[0]) - press_len,
                                 2086, 2086 + peak_deltas[i]);
    }

    he_cal_capture_cfg_t cfg;
    he_cal_capture_default_cfg(&cfg);

    he_calibration_t cal;
    he_cal_error_t err = he_cal_capture_process(&cfg, rest_samples, 100, press_samples, press_len, &cal);
    assert(err == HE_CAL_ERR_TOO_FEW_PEAKS);

    printf("✓ test_reject_too_few_peaks passed (error %d)\n", (int)err);
}

static void test_reject_span_too_small(void)
{
    int32_t rest_samples[100];
    make_rest(rest_samples, 100, 2086);

    // 5 very shallow taps (+130 counts; arms at 120, but span 130 < min_span 250)
    int32_t peak_deltas[5] = {130, 135, 130, 132, 130};
    int32_t press_samples[500];
    size_t press_len = 0;
    for (int i = 0; i < 5; i++) {
        press_len += make_stroke(press_samples + press_len, sizeof(press_samples)/sizeof(press_samples[0]) - press_len,
                                 2086, 2086 + peak_deltas[i]);
    }

    he_cal_capture_cfg_t cfg;
    he_cal_capture_default_cfg(&cfg);
    cfg.min_span = 250;

    he_calibration_t cal;
    he_cal_error_t err = he_cal_capture_process(&cfg, rest_samples, 100, press_samples, press_len, &cal);
    assert(err == HE_CAL_ERR_SPAN_TOO_SMALL);

    printf("✓ test_reject_span_too_small passed (error %d)\n", (int)err);
}

// A switch whose magnet faces the sensor with its other pole reads lower as
// it goes down: it calibrates like any other, with full below rest
static void test_reversed_magnet_calibrates(void)
{
    int32_t rest_samples[100];
    make_rest(rest_samples, 100, 2010);

    int32_t peak_deltas[5] = {440, 450, 460, 520, 540};
    int32_t press_samples[500];
    size_t press_len = 0;
    for (int i = 0; i < 5; i++) {
        press_len += make_stroke(press_samples + press_len,
                                 sizeof(press_samples) / sizeof(press_samples[0]) - press_len,
                                 2010, 2010 - peak_deltas[i]);
    }

    he_cal_capture_cfg_t cfg;
    he_cal_capture_default_cfg(&cfg);
    he_calibration_t cal = {0};
    he_cal_error_t err = he_cal_capture_process(&cfg, rest_samples, 100, press_samples, press_len, &cal);
    assert(err == HE_CAL_ERR_NONE);
    assert(cal.valid && he_cal_falls(&cal));
    assert(abs(cal.rest - 2010) <= 4);
    // The median press (-460), a little deeper for the noise riding on the peak
    assert(cal.full <= 2010 - 455 && cal.full >= 2010 - 485);

    // What the engine and the host get: the same span, rising
    he_calibration_t up = he_cal_rising(&cal);
    assert(up.valid && !he_cal_falls(&up));
    assert(up.rest == HE_RAW_MAX - cal.rest && up.full == HE_RAW_MAX - cal.full);
    assert(up.full - up.rest == cal.rest - cal.full);

    printf("✓ test_reversed_magnet_calibrates passed (rest %d, full %d)\n", (int)cal.rest, (int)cal.full);
}

// The same with the reversed switch held ~200 counts down during rest
static void test_reversed_magnet_rest_taken_while_held(void)
{
    int32_t rest_samples[100];
    make_rest(rest_samples, 100, 2010 - 200);

    int32_t press_samples[500];
    size_t press_len = 0;
    for (int i = 0; i < 5; i++) {
        press_len += make_stroke(press_samples + press_len,
                                 sizeof(press_samples) / sizeof(press_samples[0]) - press_len,
                                 2010, 2010 - 760);
    }

    he_cal_capture_cfg_t cfg;
    he_cal_capture_default_cfg(&cfg);
    he_calibration_t cal = {0};
    he_cal_error_t err = he_cal_capture_process(&cfg, rest_samples, 100, press_samples, press_len, &cal);
    assert(err == HE_CAL_ERR_REST_PRESSED);
    assert(!cal.valid);
    printf("✓ test_reversed_magnet_rest_taken_while_held passed\n");
}

// A key held deep during rest looks like a reversed switch when it is let
// go (the reading drops by more than a press arms on). Its real presses then
// go the other way, far past rest: never accepted as a calibration
static void test_deep_hold_during_rest_is_not_a_reversed_magnet(void)
{
    for (int held = 130; held <= 400; held += 30) {
        int32_t rest_samples[100];
        make_rest(rest_samples, 100, 2086 + held);

        int32_t press_samples[600];
        size_t press_len = 0;
        for (int i = 0; i < 6; i++) {
            press_len += make_stroke(press_samples + press_len,
                                     sizeof(press_samples) / sizeof(press_samples[0]) - press_len,
                                     2086, 2086 + 760);
        }

        he_cal_capture_cfg_t cfg;
        he_cal_capture_default_cfg(&cfg);
        he_calibration_t cal = {0};
        he_cal_error_t err = he_cal_capture_process(&cfg, rest_samples, 100, press_samples, press_len, &cal);
        assert(err == HE_CAL_ERR_REST_PRESSED);
        assert(!cal.valid);
    }
    printf("✓ test_deep_hold_during_rest_is_not_a_reversed_magnet passed\n");
}

static void test_reject_rest_not_still(void)
{
    int32_t rest_samples[100];
    // User moves finger while taking rest: spread is 80 counts (> rest_max_spread 36)
    for (int i = 0; i < 100; i++) {
        rest_samples[i] = 2086 + (i % 2 == 0 ? 40 : -40);
    }

    he_cal_capture_cfg_t cfg;
    he_cal_capture_default_cfg(&cfg);

    he_calibration_t cal;
    he_cal_error_t err = he_cal_capture_process(&cfg, rest_samples, 100, NULL, 0, &cal);
    assert(err == HE_CAL_ERR_REST_NOT_STILL);

    printf("✓ test_reject_rest_not_still passed (error %d)\n", (int)err);
}

static void test_reject_rest_out_of_range(void)
{
    int32_t rest_samples[100];
    // User started calibration with key already pressed down (reads 2800 > rest_max_raw 2500)
    make_rest(rest_samples, 100, 2800);

    he_cal_capture_cfg_t cfg;
    he_cal_capture_default_cfg(&cfg);

    he_calibration_t cal;
    he_cal_error_t err = he_cal_capture_process(&cfg, rest_samples, 100, NULL, 0, &cal);
    assert(err == HE_CAL_ERR_REST_OUT_OF_RANGE);

    printf("✓ test_reject_rest_out_of_range passed (error %d)\n", (int)err);
}

// Rest taken with the key held ~200 counts down: rest itself passes, but the
// key then comes fully up between presses, far below that "rest"
static void test_reject_rest_taken_while_held(void)
{
    int32_t rest_samples[100];
    make_rest(rest_samples, 100, 2086 + 200);

    int32_t press_samples[500];
    size_t press_len = 0;
    for (int i = 0; i < 5; i++) {
        press_len += make_stroke(press_samples + press_len,
                                 sizeof(press_samples) / sizeof(press_samples[0]) - press_len,
                                 2086, 2086 + 760);
    }

    he_cal_capture_cfg_t cfg;
    he_cal_capture_default_cfg(&cfg);
    he_calibration_t cal = {0};
    he_cal_error_t err = he_cal_capture_process(&cfg, rest_samples, 100, press_samples, press_len, &cal);
    assert(err == HE_CAL_ERR_REST_PRESSED);
    assert(!cal.valid);
    printf("✓ test_reject_rest_taken_while_held passed\n");
}

// A released key's noise over a long session (4 kHz, ~1 s between presses)
// never reaches the margin, and a key held less than the margin is accepted
static void test_rest_pressed_no_false_alarm(void)
{
    static int32_t press_samples[5 * (4000 + 40)];
    int32_t rest_samples[100];
    const int32_t offsets[2] = {0, 40};
    for (int o = 0; o < 2; o++) {
        make_rest(rest_samples, 100, 2086 + offsets[o]);
        size_t press_len = 0;
        for (int i = 0; i < 5; i++) {
            make_rest(press_samples + press_len, 4000, 2086);
            press_len += 4000;
            press_len += make_stroke(press_samples + press_len,
                                     sizeof(press_samples) / sizeof(press_samples[0]) - press_len,
                                     2086, 2086 + 450);
        }
        he_cal_capture_cfg_t cfg;
        he_cal_capture_default_cfg(&cfg);
        he_calibration_t cal = {0};
        he_cal_error_t err = he_cal_capture_process(&cfg, rest_samples, 100, press_samples, press_len, &cal);
        assert(err == HE_CAL_ERR_NONE);
        assert(cal.valid);
    }
    printf("✓ test_rest_pressed_no_false_alarm passed\n");
}

// A capture past rest (key 1 rest from rest_raw), for the stroke cases below
static void capture_at_rest(he_cal_capture_t *cap, int32_t rest_raw)
{
    he_cal_capture_cfg_t cfg;
    he_cal_capture_default_cfg(&cfg);
    he_cal_capture_init(cap, &cfg);
    for (int i = 0; i < 64; i++) {
        he_cal_capture_feed_rest(cap, rest_raw);
    }
    assert(cap->stage == HE_CAL_STAGE_PRESSES);
}

// One press at a human pace (4 kHz): 5 ms down, 10 ms held at `peak`, 5 ms
// up to `low`, then 10 ms there. Stops early once the capture leaves PRESSES.
static void feed_slow_stroke(he_cal_capture_t *cap, int32_t from, int32_t peak, int32_t low)
{
    int32_t trace[100];
    int n = 0;
    for (int i = 1; i <= 20; i++) trace[n++] = from + (peak - from) * i / 20;
    for (int i = 0; i < 40; i++) trace[n++] = peak;
    for (int i = 1; i <= 20; i++) trace[n++] = peak + (low - peak) * i / 20;
    for (int i = 0; i < 20; i++) trace[n++] = low;
    for (int i = 0; i < n && cap->stage == HE_CAL_STAGE_PRESSES; i++) {
        he_cal_capture_feed_press(cap, trace[i]);
    }
}

// P1: rest taken with the key held deep (2450; really 2086 up, 2536 down).
// Letting it go reads like a magnet that faces the other way. The first real
// press then goes past that "rest" the wrong way and fails at that reading:
// it does not wait for five strokes.
static void test_deep_hold_at_rest_fails_on_the_first_press(void)
{
    he_cal_capture_t cap;
    capture_at_rest(&cap, 2450);
    for (int i = 0; i < 400 && cap.stage == HE_CAL_STAGE_PRESSES; i++) {
        he_cal_capture_feed_press(&cap, 2450 + (2086 - 2450) * (i < 20 ? i : 20) / 20);
    }
    assert(cap.stage == HE_CAL_STAGE_PRESSES);
    feed_slow_stroke(&cap, 2086, 2536, 2086);
    assert(cap.stage == HE_CAL_STAGE_FAILED);
    assert(cap.error == HE_CAL_ERR_REST_PRESSED);
    printf("✓ test_deep_hold_at_rest_fails_on_the_first_press passed\n");
}

// P2: a weak key (+110, never reaching the +120 arm level) fails after a
// bounded number of strokes instead of waiting forever
static void test_weak_key_fails_after_bounded_strokes(void)
{
    he_cal_capture_t cap;
    capture_at_rest(&cap, 2086);
    int strokes = 0;
    while (cap.stage == HE_CAL_STAGE_PRESSES && strokes < 50) {
        feed_slow_stroke(&cap, 2086, 2086 + 110, 2086);
        strokes++;
    }
    assert(cap.stage == HE_CAL_STAGE_FAILED);
    assert(cap.error == HE_CAL_ERR_SPAN_TOO_SMALL);
    assert(strokes <= cap.cfg.max_missed_strokes);
    printf("✓ test_weak_key_fails_after_bounded_strokes passed (%d strokes)\n", strokes);
}

// P3: full presses, but the key is never let up below rest + 60 between them
// (here it comes back to +80, or to +150, above the arm level): no stroke
// ends, so none counts, and it fails after a bounded number of them
static void test_never_released_fails_after_bounded_strokes(void)
{
    const int32_t lows[2] = {2086 + 80, 2086 + 150};
    for (int l = 0; l < 2; l++) {
        he_cal_capture_t cap;
        capture_at_rest(&cap, 2086);
        int strokes = 0;
        int32_t from = 2086;
        while (cap.stage == HE_CAL_STAGE_PRESSES && strokes < 50) {
            feed_slow_stroke(&cap, from, 2086 + 450, lows[l]);
            from = lows[l];
            strokes++;
        }
        assert(cap.stage == HE_CAL_STAGE_FAILED);
        assert(cap.error == HE_CAL_ERR_TOO_FEW_PEAKS);
        assert(cap.peak_count == 0);
        assert(strokes <= cap.cfg.max_missed_strokes + 1);
    }
    printf("✓ test_never_released_fails_after_bounded_strokes passed\n");
}

// P4: one-sample blips of +314 with nothing pressed are not presses
static void test_one_sample_blips_are_not_presses(void)
{
    he_cal_capture_t cap;
    capture_at_rest(&cap, 2086);
    for (int b = 0; b < 5; b++) {
        he_cal_capture_feed_press(&cap, 2086 + 314);
        for (int i = 0; i < 40; i++) {
            he_cal_capture_feed_press(&cap, 2086);
        }
    }
    assert(cap.stage == HE_CAL_STAGE_PRESSES);
    assert(cap.peak_count == 0);
    // Real presses after them still complete the key
    for (int p = 0; p < 5; p++) {
        feed_slow_stroke(&cap, 2086, 2086 + 450, 2086);
    }
    assert(cap.stage == HE_CAL_STAGE_COMPLETE);
    assert(cap.result.full == 2086 + 450);
    printf("✓ test_one_sample_blips_are_not_presses passed\n");
}

int main(void)
{
    printf("=== Running Hall Effect Calibration Capture Host Tests ===\n");
    test_normal_presses_and_median_peak();
    test_reject_inconsistent_peaks();
    test_reject_too_few_peaks();
    test_reject_span_too_small();
    test_reversed_magnet_calibrates();
    test_reversed_magnet_rest_taken_while_held();
    test_deep_hold_during_rest_is_not_a_reversed_magnet();
    test_reject_rest_not_still();
    test_reject_rest_out_of_range();
    test_reject_rest_taken_while_held();
    test_rest_pressed_no_false_alarm();
    test_deep_hold_at_rest_fails_on_the_first_press();
    test_weak_key_fails_after_bounded_strokes();
    test_never_released_fails_after_bounded_strokes();
    test_one_sample_blips_are_not_presses();
    printf("All Hall Effect calibration capture tests passed successfully!\n");
    return 0;
}
