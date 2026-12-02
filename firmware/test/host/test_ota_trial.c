// The trial boot's decision (ota/ota_trial.h): an image the app installed
// must also answer the app's Hello before it is kept (review F7-05, DEC-5)
#include <assert.h>
#include <stdio.h>
#include "ota/ota_trial.h"

static ota_trial_action_t step(bool expect, bool hello, int64_t talking_us, int64_t mounted_us)
{
    const ota_trial_input_t in = {.expect_hello = expect, .hello = hello,
                                  .talking_us = talking_us, .mounted_us = mounted_us};
    return ota_trial_step(&in);
}

int main(void)
{
    // No host at all (a charger): nothing to decide
    assert(step(false, false, 0, 0) == OTA_TRIAL_WAIT);
    assert(step(true, false, 0, 0) == OTA_TRIAL_WAIT);
    // A host that talks but never configures USB, either kind of update
    assert(step(false, false, OTA_TRIAL_MOUNT_US, 0) == OTA_TRIAL_WAIT);
    assert(step(false, false, OTA_TRIAL_MOUNT_US + 1, 0) == OTA_TRIAL_ROLLBACK);
    assert(step(true, false, OTA_TRIAL_MOUNT_US + 1, 0) == OTA_TRIAL_ROLLBACK);
    printf("✓ USB that is never configured rolls back\n");

    // Flashed through the ROM bootloader, or no app: configured is enough
    assert(step(false, false, 0, 1) == OTA_TRIAL_CONFIRM);
    // Installed by the app: configured is not enough
    assert(step(true, false, 0, 1) == OTA_TRIAL_WAIT);
    assert(step(true, true, 0, 1) == OTA_TRIAL_CONFIRM);
    assert(step(true, false, 0, OTA_TRIAL_HELLO_US) == OTA_TRIAL_WAIT);
    assert(step(true, false, 0, OTA_TRIAL_HELLO_US + 1) == OTA_TRIAL_ROLLBACK);
    assert(step(true, true, 0, OTA_TRIAL_HELLO_US + 1) == OTA_TRIAL_CONFIRM);
    printf("✓ an app-installed image needs the app's Hello, within a generous window\n");
    printf("All trial boot tests passed!\n");
    return 0;
}
