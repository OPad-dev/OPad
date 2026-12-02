#include "touch_fsm.h"
#include <string.h>

void touch_fsm_init(touch_fsm_t *f)
{
    memset(f, 0, sizeof(*f));
    f->mode = TOUCH_MODE_RETRY;
    f->cal_x = -1;
    f->cal_y = -1;
}

bool touch_fsm_is_down(const touch_fsm_t *f)
{
    return f->down;
}

static void rest_at(touch_fsm_t *f, const touch_sample_t *s, int64_t now_us)
{
    f->anchored = true;
    f->anchor_x = s->x;
    f->anchor_y = s->y;
    f->rest_since_us = now_us;
}

static int distance(int16_t x0, int16_t y0, int16_t x1, int16_t y1)
{
    int dx = x1 > x0 ? x1 - x0 : x0 - x1;
    int dy = y1 > y0 ? y1 - y0 : y0 - y1;
    return dx > dy ? dx : dy;
}

static void touch_down(touch_fsm_t *f, const touch_sample_t *s, int64_t now_us,
                       touch_mode_t mode, bool cal_gate, touch_actions_t *out)
{
    f->down = true;
    f->release_reads = 0;
    f->known_us = now_us;
    f->cal_gated = cal_gate;
    f->cal_button_touch = cal_gate;
    f->cal_x = s->has_pos ? s->x : -1;
    f->cal_y = s->has_pos ? s->y : -1;
    if (cal_gate) {
        out->cal_sample = true;
        out->cal_down = true;
        out->cal_x = f->cal_x;
        out->cal_y = f->cal_y;
        return;
    }
    f->mode = mode;
    f->done = false;
    f->swipes = 0;
    f->anchored = false;
    f->moved = false;
    f->rest_since_us = now_us;
    if (s->has_pos) {
        rest_at(f, s, now_us);
    }
    // Without a host, every touch is Quick Retry at once, as always
    f->retry_held = (mode == TOUCH_MODE_RETRY);
    f->retry_pending = (mode == TOUCH_MODE_PLAY);
    out->retry_press = f->retry_held;
    f->tracking = (mode != TOUCH_MODE_RETRY);
    f->tracker_started = f->tracking && s->has_pos;
    if (f->tracker_started) {
        gesture_begin(&f->tracker, s->x, s->y);
    }
    out->activity = true;
}

static void touch_up(touch_fsm_t *f, touch_actions_t *out)
{
    f->down = false;
    f->tracking = false;
    out->touch_end = true;
    if (f->cal_gated) {
        f->cal_gated = false;
        // Up reads have no position. Use the last actual contact.
        if (f->cal_button_touch) {
            out->cal_sample = true;
            out->cal_down = false;
            out->cal_x = f->cal_x;
            out->cal_y = f->cal_y;
        }
        f->cal_button_touch = false;
        return;
    }
    if (f->retry_pending) {
        f->retry_pending = false;
        // A finger that moved and lifted was a swipe that did not make it
        out->retry_tap = !f->moved;
    }
    if (f->retry_held) {
        f->retry_held = false;
        out->retry_release = true;
    }
    if (f->alt_held) {
        f->alt_held = false;
        out->release_alt = true;
    }
}

void touch_fsm_step(touch_fsm_t *f, const touch_sample_t *s, int64_t now_us,
                    touch_mode_t mode, bool cal_gate, touch_actions_t *out)
{
    memset(out, 0, sizeof(*out));
    out->swipe_mode = f->mode;
    if (!f->down) {
        if (s->read == TOUCH_READ_DOWN) {
            touch_down(f, s, now_us, mode, cal_gate, out);
        }
        return;
    }

    // Checked on up reads too: a pending tap must not escape a lock that
    // started just as the finger lifted. Latched until the physical release.
    if (!f->cal_gated && cal_gate) {
        f->cal_gated = true;
        f->cal_button_touch = false; // it began on another screen
        f->retry_pending = false;
        f->tracking = false;
        f->retry_held = false;
        // Calibration must never generate release_alt's F24 press
        out->clear_key = true;
        f->alt_held = false;
    }
    // A menu touch whose finger stays down into a map (or past the host):
    // no Alt, Esc or other key from it mid-map. Alt goes without the F24 tap,
    // a lesser evil in a focused game than Alt+F24, and the rest of the touch
    // does nothing (lift and touch again for Quick Retry).
    if (!f->cal_gated && f->mode == TOUCH_MODE_MENU && mode != TOUCH_MODE_MENU && !f->done) {
        f->done = true;
        f->tracking = false;
        if (f->alt_held) {
            f->alt_held = false;
            out->clear_key = true;
        }
    }
    if (s->has_pos) {
        f->cal_x = s->x;
        f->cal_y = s->y;
    }

    if (s->read == TOUCH_READ_UNKNOWN) {
        if (now_us - f->known_us >= TOUCH_UNKNOWN_MAX_US) {
            touch_up(f, out);
        }
        return;
    }
    f->known_us = now_us;
    if (s->read == TOUCH_READ_UP) {
        if (++f->release_reads >= TOUCH_RELEASE_READS) {
            touch_up(f, out);
        }
        return;
    }

    f->release_reads = 0;
    if (f->cal_gated) {
        if (f->cal_button_touch) {
            out->cal_sample = true;
            out->cal_down = true;
            out->cal_x = f->cal_x;
            out->cal_y = f->cal_y;
        }
        return;
    }
    if (f->tracking && s->has_pos) {
        if (!f->tracker_started) {
            gesture_begin(&f->tracker, s->x, s->y);
            f->tracker_started = true;
        } else {
            // Every step the finger covered since the last read, not just
            // one: a fast swipe, or one read late because the previous step
            // was still being sent, keeps its length
            gesture_t g;
            while (out->swipe_count < TOUCH_FSM_MAX_SWIPES &&
                   (g = gesture_feed(&f->tracker, s->x, s->y)) != GESTURE_NONE) {
                f->retry_pending = false; // a swipe never sends '`'
                out->swipes[out->swipe_count].g = g;
                out->swipes[out->swipe_count].repeat = f->swipes > 0;
                out->swipe_count++;
                f->swipes++;
            }
        }
    }
    if (f->retry_pending) {
        if (s->has_pos) {
            if (!f->anchored) {
                rest_at(f, s, now_us);
            } else if (distance(f->anchor_x, f->anchor_y, s->x, s->y) >= PLAY_RETRY_STILL_PX) {
                // Moved: rests anew from here, and is never a tap
                f->moved = true;
                rest_at(f, s, now_us);
            }
        }
        if (now_us - f->rest_since_us >= PLAY_RETRY_STILL_US) {
            f->retry_pending = false;
            f->retry_held = true;
            f->tracking = false; // a held Quick Retry, not a swipe
            out->retry_press = true;
        }
    }
}
