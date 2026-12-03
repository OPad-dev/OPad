#include <assert.h>
#include <stdbool.h>
#include <stdio.h>
#include "input/keypad_rules.h"

/*
 * The keypad task's staging rule (input/keypad_rules.h, the code keypad.c
 * runs): keycode, pin and key 3 changes wait until the key is released for
 * every reader, MX switches and Hall Effect sensors (key_event_is_down) alike.
 */

// Keys 1 and 2 as keypad_task checks a staged config
static bool can_apply(bool mx0, bool mx1, bool rep0, bool rep1, bool he0, bool he1)
{
    return keypad_key_released(mx0, rep0, he0) && keypad_key_released(mx1, rep1, he1);
}

static void test_keypad_staging_rule(void)
{
    // Both MX and HE released: can apply
    assert(can_apply(false, false, false, false, false, false));

    // MX held: blocked
    assert(!can_apply(true, false, false, false, false, false));
    assert(!can_apply(false, true, false, false, false, false));
    assert(!can_apply(false, false, true, false, false, false));
    assert(!can_apply(false, false, false, true, false, false));

    // HE held (on HE pad, MX states are false): blocked (prevents mid-hold phantom keycodes)
    assert(!can_apply(false, false, false, false, true, false));
    assert(!can_apply(false, false, false, false, false, true));
    assert(!can_apply(false, false, false, false, true, true));

    // Both MX and HE held: blocked
    assert(!can_apply(true, false, false, false, true, false));

    // Key 3 (its usage and game keys) waits for key 3 alone
    assert(keypad_key_released(false, false, false));
    assert(!keypad_key_released(true, false, false));
    assert(!keypad_key_released(false, true, false));
    assert(!keypad_key_released(false, false, true));

    printf("✓ test_keypad_staging_rule passed\n");
}

int main(void)
{
    printf("=== Running Keypad Config Staging Host Tests ===\n");
    test_keypad_staging_rule();
    printf("All keypad config staging tests passed successfully!\n");
    return 0;
}
