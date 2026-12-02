#pragma once

/*
 * The trial boot: when a new image is confirmed (app_main.c), and when it is
 * given up so the bootloader goes back to the previous one.
 *
 * Every new image must be configured by a host that starts talking to it
 * (OTA_TRIAL_MOUNT_US). An image the app installed over this
 * connection (ota_usb_end) must also answer the app's Hello, so a release
 * that enumerates but cannot speak the protocol (and so could never be
 * replaced from the app) rolls back too (review F7-05, DEC-5). Images flashed
 * through the ROM bootloader, and boots with no app, keep the mount-only rule.
 */

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// From the host's first request to USB configured
#define OTA_TRIAL_MOUNT_US  (20 * 1000 * 1000)
// From USB configured (and not suspended) to the app's Hello: the daemon
// reconnects within seconds of the restart, so this is generous
#define OTA_TRIAL_HELLO_US  (120 * 1000 * 1000)

typedef enum {
    OTA_TRIAL_WAIT = 0,
    OTA_TRIAL_CONFIRM,
    OTA_TRIAL_ROLLBACK,
} ota_trial_action_t;

typedef struct {
    bool expect_hello;      // the app installed this image (ota_trial_take_expect_hello)
    bool hello;             // a Hello was answered since boot
    int64_t talking_us;     // how long the host has been talking without configuring, 0 = not
    int64_t mounted_us;     // how long USB has been configured and awake, 0 = not
} ota_trial_input_t;

// Pure: one look at the trial, every 100 ms (host-tested, test_ota_trial.c)
static inline ota_trial_action_t ota_trial_step(const ota_trial_input_t *in)
{
    if (in->mounted_us > 0) {
        if (!in->expect_hello || in->hello) return OTA_TRIAL_CONFIRM;
        return in->mounted_us > OTA_TRIAL_HELLO_US ? OTA_TRIAL_ROLLBACK : OTA_TRIAL_WAIT;
    }
    return in->talking_us > OTA_TRIAL_MOUNT_US ? OTA_TRIAL_ROLLBACK : OTA_TRIAL_WAIT;
}

/** ota_usb_end, before its restart: the next boot must also hear the app's Hello. */
void ota_trial_expect_hello(void);

/**
 * Whether this boot is the one ota_trial_expect_hello asked for (a software
 * restart with the mark set). Clears the mark: asked once, at boot.
 */
bool ota_trial_take_expect_hello(void);

#ifdef __cplusplus
}
#endif
