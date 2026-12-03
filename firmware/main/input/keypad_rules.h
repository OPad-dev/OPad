#pragma once

/*
 * The keypad task's rule for staged changes (keycodes, pins, key 3's usage),
 * pure so test_keypad_staged.c tests the same code the task runs: a change
 * waits until its key is up everywhere, so it never lands under a held key.
 */

#include <stdbool.h>

/**
 * True when a key is up for every reader: its debounced switch state, the
 * state last reported, and key_event's view (which a Hall Effect key feeds).
 */
static inline bool keypad_key_released(bool switch_down, bool reported_down, bool event_down)
{
    return !switch_down && !reported_down && !event_down;
}
