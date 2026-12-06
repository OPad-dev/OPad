#pragma once

/*
 * Hall Effect key input: the module's ADS7028 over SPI (he_spi_source.h), the
 * decision engine (he_rt.h) run per frame in the sampler task, which hands
 * key changes to key_event_report. Started only when the HE module is fitted;
 * with MX nothing here runs.
 */

#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>
#include "esp_err.h"
#include "sdkconfig.h"
#include "input/he_rt.h"
#include "input/he_params.h"
#include "input/he_cal_samples.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
    uint64_t frames;          // frames handled
    uint32_t late_frames;     // a frame more than two frame periods after the previous
    uint32_t long_gaps;       // of those, more than HE_STALL_US after the previous
    uint32_t max_gap_us;      // longest time between two frames
    uint32_t foreign_words;   // conversions from a channel that is not a key's
    uint32_t railed_samples;  // key conversions at 0 or full scale
    uint32_t key_faults;      // a key without a valid reading for the stall time
    uint32_t stalls;          // no frames for the stall time (source restarted)
    uint32_t restarts;        // source restarts that succeeded
    uint32_t frame_max_cycles;  // longest frame's work after its read (CPU cycles, 240 per us)
    uint32_t crc_errors;      // conversions dropped for a CRC mismatch on the SPI link
    uint32_t spi_errors;      // transfers the SPI driver failed
    uint32_t max_read_us;     // longest frame read
    int32_t raw[HE_KEYS_MAX]; // newest reading per key as the engine sees it, -1 = none yet
    uint8_t faulted;          // bit k: key k+1 has no valid readings now
    uint8_t mirrored;         // bit k: key k+1's magnet faces the other way (he_params.h)
} he_backend_stats_t;

// Built with Hall Effect input: every firmware build. Not the host tests (no
// ESP_PLATFORM): they build the pure parts without the backend.
#if defined(ESP_PLATFORM)
#define OPAD_HE_INPUT 1
#endif

#ifdef OPAD_HE_INPUT

/**
 * @brief Start HE input: creates the core-0 task, which sets up and starts
 * the source. Call once, with the key pins detached (board_keys_set_detached):
 * they are the module's SPI lines.
 */
esp_err_t he_backend_start(void);

/**
 * @brief Release every key, stop the source, run fn, start it again. The keys
 * must be seen up before they press again. For the module probe and the board
 * test (which needs SPI3). Protocol or monitor task; a second caller while
 * one is paused gets ESP_ERR_INVALID_STATE.
 */
esp_err_t he_backend_run_paused(void (*fn)(void *arg), void *arg);

/** @brief True once he_backend_start has run: SPI3 then belongs to it. */
bool he_backend_running(void);

/**
 * @brief Apply new per-key HE settings (from device_config).
 * Safe from any task; applies thresholds as he_rt_set_params describes.
 */
void he_backend_apply_settings(const he_key_settings_t s[HE_KEYS_MAX]);

/** @brief Keys the running module has: 3, or 0 when not running. */
uint8_t he_backend_key_count(void);

/**
 * @brief Rebuild thresholds using active calibration and current settings.
 * Safe from any task; applies thresholds as he_rt_set_params describes.
 */
void he_backend_reload_params(void);

void he_backend_get_stats(he_backend_stats_t *out);

#ifdef CONFIG_OPAD_HE_DEBUG
/** @brief The thresholds a key runs with now (debug log only). */
void he_backend_debug_params(uint8_t key_index, he_rt_params_t *out);
#endif

/**
 * @brief True when no key has had a valid reading for a while: no HE module
 * on the connector any more (nothing, or an MX module).
 */
bool he_backend_keys_absent(void);

/**
 * @brief Read the module ID (board_read_module_id) with the source paused for
 * the ~8 ms it takes. For the module monitor, only while
 * he_backend_keys_absent(): the keys get no readings meanwhile.
 */
esp_err_t he_backend_probe_module(int *out_open_mv, int *out_loaded_mv);

/**
 * @brief True if the backend is running and any key has no valid saved calibration.
 * When locked, keypresses to the PC are suppressed (thresholds set to HE_PARAMS_NEVER).
 */
bool he_backend_is_locked(void);

/**
 * @brief True if interactive calibration is currently running.
 */
bool he_backend_is_calibrating(void);

/**
 * @brief True while key and touch output must not reach the PC: the pad is
 * locked (uncalibrated) or calibrating (D7).
 */
bool he_backend_input_suppressed(void);

/**
 * @brief The noise floors thresholds are built with (he_limits_t), in raw
 * counts, for the app to show where a key really presses.
 */
he_limits_t he_backend_noise_floors(void);

/**
 * @brief How many raw counts a hard press on another key can move a key's
 * readings: no floor, the app warns about movement settings below it.
 */
int32_t he_backend_neighbour_shake(void);

/**
 * @brief Start interactive calibration. Temporarily suppresses PC keypresses
 * and enables sample tapping in the sampler task.
 * Waits for the reporting task and USB callbacks before capture starts.
 * Failure restores thresholds without starting capture. Caller serializes the
 * UI lifecycle and reserves touch; never call from the HE or TinyUSB task.
 */
esp_err_t he_backend_start_calibration(void);

/**
 * @brief Cancel interactive calibration, restoring normal thresholds.
 */
void he_backend_cancel_calibration(void);

/**
 * @brief Finish calibration: saves the new calibration in NVS and updates thresholds.
 */
esp_err_t he_backend_finish_calibration(const he_calibration_t results[HE_KEYS_MAX]);

/**
 * @brief Swap out the ordered samples and extrema accumulated since the last read.
 * Single reader (the calibration task, ui/he_cal_engine.c). The returned buffer
 * belongs to it until its next call.
 * The empty replacement is prepared outside s_lock; the swap holds it briefly.
 */
const he_cal_samples_t *he_backend_take_cal_samples(void);

#else  // host tests

static inline bool he_backend_running(void) { return false; }
static inline void he_backend_apply_settings(const he_key_settings_t s[HE_KEYS_MAX]) { (void)s; }
static inline void he_backend_reload_params(void) {}

#endif

#ifdef __cplusplus
}
#endif
