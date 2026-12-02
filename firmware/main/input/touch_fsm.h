#pragma once

/*
 * The touchscreen as a key (AGENTS.md 1.4) as a pure state machine: one step
 * per touch controller read, out come the actions for the touch task to run
 * (HID reports, swipe actions, calibration screen samples). No I/O and no
 * clock of its own, so it is host-tested (firmware/test/host/test_touch_fsm.c).
 * touch_retry.c does the reads, the timing and the actions.
 */

#include <stdbool.h>
#include <stdint.h>
#include "input/gesture.h"

#ifdef __cplusplus
extern "C" {
#endif

// Consecutive "up" reads (~20 ms at the 10 ms poll) that count as a release
#define TOUCH_RELEASE_READS     2
// A failed read (I2C error with INT not low) says nothing either way: the
// touch stays as it was. After this long with no read that worked, the
// finger counts as lifted, so a dead bus cannot leave Quick Retry held.
#define TOUCH_UNKNOWN_MAX_US    500000

// During a map Quick Retry waits until the finger has rested (stayed within
// PLAY_RETRY_STILL_PX of one spot) for PLAY_RETRY_STILL_US, so a swipe never
// sends '`'. A finger that moves that far rests anew from where it got to,
// and once it has moved it is never a tap: a short flick or a diagonal that
// never became a swipe sends nothing. osu!'s retry is itself a hold, so the
// wait costs nothing noticeable.
#define PLAY_RETRY_STILL_US     60000
#define PLAY_RETRY_STILL_PX     12

// Swipe steps handed out per read; any further ones come with the next read
#define TOUCH_FSM_MAX_SWIPES    8

typedef enum {
    TOUCH_MODE_RETRY,   // Nothing tells us a map from a menu: Quick Retry only, as always
    TOUCH_MODE_PLAY,    // A map: Quick Retry, plus swipes that use no keyboard report
    TOUCH_MODE_MENU,    // Anything else: swipes, and never Quick Retry
} touch_mode_t;

typedef enum {
    TOUCH_READ_UP = 0,
    TOUCH_READ_DOWN,
    TOUCH_READ_UNKNOWN, // the read failed: says nothing either way
} touch_read_t;

typedef struct {
    touch_read_t read;
    bool has_pos;   // x/y valid (the controller reported a point)
    int16_t x;
    int16_t y;
} touch_sample_t;

typedef struct {
    gesture_t g;
    bool repeat;    // not the touch's first swipe step
} touch_swipe_t;

// What one step asks the touch task to do, in this order
typedef struct {
    bool clear_key;         // touch key and modifiers to none, with no F24 tap
    bool retry_release;     // Quick Retry up
    uint8_t swipe_count;    // run these swipe actions, in swipe_mode
    touch_swipe_t swipes[TOUCH_FSM_MAX_SWIPES];
    touch_mode_t swipe_mode;
    bool retry_press;       // Quick Retry down, held
    bool retry_tap;         // Quick Retry down and up at once
    bool release_alt;       // let go of Alt the menu way (F24 tapped first)
    bool touch_end;         // the contact is over (he_cal_touch_end)
    bool cal_sample;        // hand cal_down/cal_x/cal_y to the calibration screen
    bool cal_down;
    int16_t cal_x;
    int16_t cal_y;
    bool activity;          // a touch began (wakes the screen)
} touch_actions_t;

typedef struct {
    bool down;
    uint8_t release_reads;  // "up" reads in a row
    int64_t known_us;       // last read that was not TOUCH_READ_UNKNOWN
    bool cal_gated;         // calibration owns this touch until its release
    bool cal_button_touch;  // ...from touch-down: the calibration screen's button
    int16_t cal_x;
    int16_t cal_y;
    touch_mode_t mode;      // at touch-down
    bool done;              // a menu touch that outlived its menu: does nothing more
    bool retry_held;
    bool retry_pending;     // a map: Quick Retry once the finger rests
    bool tracking;          // following the finger for a swipe
    bool tracker_started;
    int swipes;             // swipe steps this touch
    // Where the finger rests since when (PLAY_RETRY_STILL_*), and whether it
    // ever moved from a resting spot
    bool anchored;
    int16_t anchor_x;
    int16_t anchor_y;
    int64_t rest_since_us;
    bool moved;
    gesture_tracker_t tracker;
    // Set by the touch task when a menu volume swipe pressed Alt; it stays
    // down for the rest of the touch
    bool alt_held;
} touch_fsm_t;

void touch_fsm_init(touch_fsm_t *f);

/** True from the read that saw the finger land until its release. */
bool touch_fsm_is_down(const touch_fsm_t *f);

/**
 * @brief One read. mode: touch_mode_now() at this read, checked on every
 * read: a menu touch still down when a map starts lets go of Alt with no F24
 * tap and does nothing more. cal_gate: at touch-down, calibration reserved
 * this touch or suppresses input; after that, calibration suppresses input
 * (checked on every read).
 */
void touch_fsm_step(touch_fsm_t *f, const touch_sample_t *s, int64_t now_us,
                    touch_mode_t mode, bool cal_gate, touch_actions_t *out);

#ifdef __cplusplus
}
#endif
