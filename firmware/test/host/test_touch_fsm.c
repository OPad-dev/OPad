// Host tests for the touchscreen key's state machine (input/touch_fsm.c):
// press, hold and release, Quick Retry during a map, swipes, the mode
// changing under a finger, failed reads and calibration (AGENTS.md 1.4)
#include "input/touch_fsm.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>

#define POLL_US 10000 // touch_retry.c reads every 10 ms while a finger is down

static touch_fsm_t f;
static int64_t now;
static touch_mode_t mode;
static bool cal;
// Everything the steps asked for since reset()
static int presses, releases, taps, clears, alt_releases, ends, swipes;
static bool pressed; // Quick Retry as the host sees it

static void reset(touch_mode_t m)
{
    touch_fsm_init(&f);
    now = 1000000;
    mode = m;
    cal = false;
    presses = releases = taps = clears = alt_releases = ends = swipes = 0;
    pressed = false;
}

static touch_actions_t step(touch_read_t read, bool has_pos, int x, int y)
{
    touch_sample_t s = {.read = read, .has_pos = has_pos, .x = (int16_t)x, .y = (int16_t)y};
    touch_actions_t a;
    touch_fsm_step(&f, &s, now, mode, cal, &a);
    now += POLL_US;
    if (a.clear_key) { clears++; pressed = false; }
    if (a.retry_release) { releases++; pressed = false; }
    swipes += a.swipe_count;
    if (a.retry_press) { presses++; pressed = true; }
    if (a.retry_tap) taps++;
    if (a.release_alt) alt_releases++;
    if (a.touch_end) ends++;
    return a;
}

static touch_actions_t at(int x, int y) { return step(TOUCH_READ_DOWN, true, x, y); }
static touch_actions_t up(void) { return step(TOUCH_READ_UP, false, 0, 0); }
static touch_actions_t unknown(void) { return step(TOUCH_READ_UNKNOWN, false, 0, 0); }

static void lift(void)
{
    for (int i = 0; i < TOUCH_RELEASE_READS; i++) {
        up();
    }
    assert(!touch_fsm_is_down(&f));
}

// (f) No host: Quick Retry at touch-down, released after exactly 2 up reads
static void test_retry_mode_press_hold_release(void)
{
    reset(TOUCH_MODE_RETRY);
    at(100, 100);
    assert(presses == 1 && pressed);
    for (int i = 0; i < 50; i++) at(100, 100);
    up();
    assert(pressed && touch_fsm_is_down(&f));
    up();
    assert(!pressed && releases == 1 && ends == 1 && !touch_fsm_is_down(&f));
    printf("✓ test_retry_mode_press_hold_release passed\n");
}

// (d) One up read between down reads does not end a hold
static void test_one_up_read_keeps_the_hold(void)
{
    reset(TOUCH_MODE_RETRY);
    at(100, 100);
    up();
    at(100, 100);
    up();
    at(100, 100);
    assert(pressed && releases == 0);
    lift();
    assert(releases == 1);
    printf("✓ test_one_up_read_keeps_the_hold passed\n");
}

// (c) Failed reads say nothing: down, unknown, unknown, down is no release,
// and a run of them that never ends releases (a dead bus cannot stick '`')
static void test_failed_reads_keep_the_hold(void)
{
    reset(TOUCH_MODE_RETRY);
    at(100, 100);
    unknown();
    unknown();
    at(100, 100);
    unknown();
    up();
    unknown();
    at(100, 100);
    assert(pressed && releases == 0);
    for (int i = 0; i < 1000 && touch_fsm_is_down(&f); i++) unknown();
    assert(!touch_fsm_is_down(&f) && !pressed && releases == 1);
    printf("✓ test_failed_reads_keep_the_hold passed\n");
}

// A resting finger during a map: Quick Retry after 60 ms, held until lift
static void test_play_resting_finger_holds_retry(void)
{
    reset(TOUCH_MODE_PLAY);
    at(160, 120);
    assert(presses == 0);
    for (int i = 0; i < 7 && !pressed; i++) at(162, 121);
    assert(pressed && presses == 1);
    for (int i = 0; i < 100; i++) at(161, 119);
    lift();
    assert(releases == 1 && taps == 0 && swipes == 0);
    printf("✓ test_play_resting_finger_holds_retry passed\n");
}

// A quick tap in a map that lifts before 60 ms is a press and release
static void test_play_quick_tap(void)
{
    reset(TOUCH_MODE_PLAY);
    at(160, 120);
    at(161, 120);
    lift();
    assert(taps == 1 && presses == 0);
    printf("✓ test_play_quick_tap passed\n");
}

// (b) The four paths from the review's simulation, during a map
static void test_play_movement_never_sends_retry(void)
{
    // 45-degree flick, 106 px, lifted after 50 ms: no swipe, and no tap
    reset(TOUCH_MODE_PLAY);
    for (int i = 0; i <= 5; i++) at(100 + 15 * i, 60 + 15 * i);
    lift();
    assert(swipes == 0 && taps == 0 && presses == 0);

    // Short vertical flick, 25 px in 30 ms
    reset(TOUCH_MODE_PLAY);
    at(160, 120);
    at(160, 112);
    at(160, 104);
    at(160, 95);
    lift();
    assert(swipes == 0 && taps == 0 && presses == 0);

    // Slow 45-degree swipe, 116 px each way over 290 ms
    reset(TOUCH_MODE_PLAY);
    for (int i = 0; i <= 29; i++) at(100 + 4 * i, 60 + 4 * i);
    lift();
    assert(swipes == 0 && taps == 0 && presses == 0);

    // Moves 18 px and back within 70 ms, then lifts: it moved, so no tap
    reset(TOUCH_MODE_PLAY);
    at(160, 120);
    at(169, 120);
    at(178, 120);
    at(169, 120);
    at(160, 120);
    lift();
    assert(taps == 0 && presses == 0);

    // A finger that moved, then rests again, still gets its hold
    reset(TOUCH_MODE_PLAY);
    at(160, 120);
    at(175, 120);
    for (int i = 0; i < 10 && !pressed; i++) at(176, 121);
    assert(pressed);
    lift();
    assert(releases == 1 && taps == 0);
    printf("✓ test_play_movement_never_sends_retry passed\n");
}

// A vertical swipe in a map runs its action and never sends '`'
static void test_play_swipe(void)
{
    reset(TOUCH_MODE_PLAY);
    at(160, 150);
    touch_actions_t a = at(160, 150 - GESTURE_SWIPE_PX);
    assert(a.swipe_count == 1 && a.swipes[0].g == GESTURE_UP && !a.swipes[0].repeat);
    assert(a.swipe_mode == TOUCH_MODE_PLAY);
    for (int i = 0; i < 40; i++) at(160, 150 - GESTURE_SWIPE_PX);
    lift();
    assert(presses == 0 && taps == 0 && swipes == 1);
    printf("✓ test_play_swipe passed\n");
}

// (a) A menu touch whose finger stays down as a map starts: Alt (held by a
// menu volume drag) is let go with no F24 tap, and the touch does nothing
// more: no swipe action, no Alt, no Esc mid-map
static void test_menu_touch_into_a_map(void)
{
    reset(TOUCH_MODE_MENU);
    at(160, 150);
    touch_actions_t a = at(160, 150 - GESTURE_SWIPE_PX);
    assert(a.swipe_count == 1 && a.swipe_mode == TOUCH_MODE_MENU);
    f.alt_held = true; // the volume step pressed Alt (touch_retry.c step_volume)

    mode = TOUCH_MODE_PLAY;
    a = at(160, 150 - GESTURE_SWIPE_PX);
    assert(a.clear_key && !a.release_alt);
    assert(!f.alt_held);
    // Further movement does nothing, and neither does resting
    for (int i = 1; i <= 4; i++) {
        a = at(160 - GESTURE_SWIPE_PX * i, 150 - GESTURE_SWIPE_PX * (i + 1));
        assert(a.swipe_count == 0 && !a.retry_press);
    }
    for (int i = 0; i < 40; i++) at(40, 0);
    lift();
    assert(swipes == 1 && presses == 0 && taps == 0 && alt_releases == 0 && clears == 1);
    printf("✓ test_menu_touch_into_a_map passed\n");
}

// A menu touch without a map: Alt is let go the menu way (F24 first)
static void test_menu_touch_releases_alt(void)
{
    reset(TOUCH_MODE_MENU);
    at(160, 150);
    at(160, 150 - GESTURE_SWIPE_PX);
    f.alt_held = true;
    at(160, 150 - 2 * GESTURE_SWIPE_PX);
    lift();
    assert(alt_releases == 1 && clears == 0 && swipes == 2 && taps == 0 && presses == 0);
    printf("✓ test_menu_touch_releases_alt passed\n");
}

// A tap in a menu sends nothing
static void test_menu_tap_sends_nothing(void)
{
    reset(TOUCH_MODE_MENU);
    at(160, 120);
    for (int i = 0; i < 40; i++) at(160, 120);
    lift();
    assert(presses == 0 && taps == 0 && swipes == 0 && alt_releases == 0);
    printf("✓ test_menu_tap_sends_nothing passed\n");
}

// (e) A calibration lock that begins on an up read: the pending tap does not
// escape, and the touch stays the calibration's until it lifts
static void test_calibration_lock_on_release(void)
{
    reset(TOUCH_MODE_PLAY);
    at(160, 120);
    cal = true;
    up();
    up();
    assert(taps == 0 && presses == 0 && ends == 1 && !touch_fsm_is_down(&f));

    // Held Quick Retry when the lock starts: let go at once, no F24
    reset(TOUCH_MODE_RETRY);
    at(160, 120);
    assert(pressed);
    cal = true;
    touch_actions_t a = at(160, 120);
    assert(a.clear_key && !pressed && !a.cal_sample);
    lift();
    assert(releases == 0 && alt_releases == 0 && ends == 1);

    // A touch that starts gated is the calibration screen's button
    reset(TOUCH_MODE_RETRY);
    cal = true;
    a = at(50, 60);
    assert(a.cal_sample && a.cal_down && a.cal_x == 50 && a.cal_y == 60 && !a.retry_press && !a.activity);
    a = at(52, 61);
    assert(a.cal_sample && a.cal_down);
    up();
    a = up();
    assert(a.touch_end && a.cal_sample && !a.cal_down && a.cal_x == 52 && a.cal_y == 61);
    assert(presses == 0);
    printf("✓ test_calibration_lock_on_release passed\n");
}

int main(void)
{
    printf("=== Running touch FSM host tests ===\n");
    test_retry_mode_press_hold_release();
    test_one_up_read_keeps_the_hold();
    test_failed_reads_keep_the_hold();
    test_play_resting_finger_holds_retry();
    test_play_quick_tap();
    test_play_movement_never_sends_retry();
    test_play_swipe();
    test_menu_touch_into_a_map();
    test_menu_touch_releases_alt();
    test_menu_tap_sends_nothing();
    test_calibration_lock_on_release();
    printf("All touch FSM tests passed!\n");
    return 0;
}
