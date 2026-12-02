#pragma once

#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>
#include "config/owner.h"
#include "config/he_config_record.h"
#include "input/he_params.h"

#ifdef ESP_PLATFORM
#include "esp_err.h"
#else
typedef int esp_err_t;
#define ESP_OK 0
#define ESP_FAIL -1
#endif

#ifdef __cplusplus
extern "C" {
#endif

#define DEVICE_CONFIG_VERSION               7
#define DEVICE_CONFIG_DEFAULT_KEY1          0x1D // 'Z'
#define DEVICE_CONFIG_DEFAULT_KEY2          0x1B // 'X'
#define DEVICE_CONFIG_DEFAULT_KEY3          0x06 // 'C' (Hall Effect V3's third key)
// Keys whose presses count toward the total, tap rate and map stats: bit k =
// key k+1. Every key keeps its own lifetime counter regardless.
#define DEVICE_CONFIG_DEFAULT_GAME_KEYS     0x03 // keys 1 and 2
#define DEVICE_CONFIG_DEFAULT_DEBOUNCE_US   5000
#define DEVICE_CONFIG_DEFAULT_BRIGHTNESS    100
#define DEVICE_CONFIG_DEFAULT_SLEEP_S       600
#define DEVICE_CONFIG_DEFAULT_GAMEPLAY_DISPLAY_HZ 10
#define DEVICE_CONFIG_DEFAULT_KEY1_GPIO     14   // Header P2, pin 11
#define DEVICE_CONFIG_DEFAULT_KEY2_GPIO     9    // Header P2, pin 12

// Factory defaults for HE keys: the middle of each slider (he_config_record.h)
#define DEVICE_CONFIG_DEFAULT_HE_ACTUATION     HE_CONFIG_DEFAULT_ACTUATION
#define DEVICE_CONFIG_DEFAULT_HE_HYSTERESIS    HE_CONFIG_DEFAULT_HYSTERESIS
#define DEVICE_CONFIG_DEFAULT_HE_TOP_RESET     HE_CONFIG_DEFAULT_TOP_RESET
#define DEVICE_CONFIG_DEFAULT_HE_RT_PRESS      HE_CONFIG_DEFAULT_RT_PRESS
#define DEVICE_CONFIG_DEFAULT_HE_RT_RELEASE    HE_CONFIG_DEFAULT_RT_RELEASE
#define DEVICE_CONFIG_DEFAULT_HE_BOTTOM_DZ     HE_CONFIG_DEFAULT_BOTTOM_DZ
#define DEVICE_CONFIG_DEFAULT_HE_RAPID_TRIGGER HE_CONFIG_DEFAULT_RAPID_TRIGGER
#define DEVICE_CONFIG_DEFAULT_HE_CONTINUOUS    HE_CONFIG_DEFAULT_CONTINUOUS

// What a swipe does. Values are opad.proto's SwipeAction; 0 (keep current)
// is wire only and never stored.
typedef enum {
    SWIPE_ACTION_NONE = 1,
    SWIPE_ACTION_PREV_TRACK = 2,
    SWIPE_ACTION_NEXT_TRACK = 3,
    SWIPE_ACTION_PLAY_PAUSE = 4,
    SWIPE_ACTION_MUTE = 5,
    SWIPE_ACTION_KEY = 6,   // swipe_*_key, a keyboard key
    SWIPE_ACTION_VOLUME_UP = 7,
    SWIPE_ACTION_VOLUME_DOWN = 8,
} swipe_action_t;

// Which hosts know which setting values (opad.proto Hello.config_revision).
// The app and the pad update independently, so an app can be older than a
// value the pad stores. Such an app shows its own default in its place and
// sends that default back with the next SetConfig, as if it had been chosen.
// The pad does not let it: a setting whose stored value is newer than the
// host is kept, whatever the host sent for it
// (device_config_keep_newer_than_host). A host that names no revision
// predates the field and knows revision 1, which is every value below.
//
// Adding a value to a stored enum: give it the next revision in
// swipe_action_revision() (or a function like it), raise
// CONFIG_REVISION_CURRENT, and raise CONFIG_REVISION in the desktop's
// opad-protocol in the app release that knows the value
// (docs/develop/protocol-changes.md).
#define CONFIG_REVISION_BASE    1
#define CONFIG_REVISION_CURRENT 1

// The revision a swipe action came in with; 0 for a value that is no action
uint8_t swipe_action_revision(uint8_t action);

#define DEVICE_CONFIG_DEFAULT_SWIPE_LEFT    SWIPE_ACTION_PREV_TRACK
#define DEVICE_CONFIG_DEFAULT_SWIPE_RIGHT   SWIPE_ACTION_NEXT_TRACK
#define DEVICE_CONFIG_DEFAULT_SWIPE_UP      SWIPE_ACTION_VOLUME_UP
#define DEVICE_CONFIG_DEFAULT_SWIPE_DOWN    SWIPE_ACTION_VOLUME_DOWN

typedef struct __attribute__((packed)) {
    uint32_t version;
    uint32_t key1_usage;
    uint32_t key2_usage;
    uint32_t debounce_us;
    uint32_t brightness;
    uint32_t sleep_s;
    uint32_t gameplay_display_hz;
    // v2
    uint32_t key1_gpio;
    uint32_t key2_gpio;
    // v3: which host install owns this pad (§W3-1, §W3-2). All zero =
    // unclaimed, which is what every pad flashed before v3 reads as.
    uint8_t owner_id[OWNER_ID_LEN];
    // v4: left/right swipe actions (swipe_action_t) and their keyboard keys
    // (HID usage, 0 = none), used when the action is SWIPE_ACTION_KEY
    uint8_t swipe_left_action;
    uint8_t swipe_right_action;
    uint8_t swipe_left_key;
    uint8_t swipe_right_key;
    // v6: up/down swipe actions and keys. v5 had a single "up/down inverted"
    // byte where swipe_up_action now is; it loads as swapped volume actions.
    uint8_t swipe_up_action;
    uint8_t swipe_down_action;
    uint8_t swipe_up_key;
    uint8_t swipe_down_key;
    // v7: modifiers held with each swipe's key (HID modifier bits), in
    // gesture order: up, down, left, right
    uint8_t swipe_mods[4];
} device_config_data_t;

// Settings added after v7, in an NVS record of their own ("cfg_ext"): the v7
// blob above must never grow, or firmware rolled back to cannot read it.
typedef struct __attribute__((packed)) {
    uint8_t version;     // DEVICE_CONFIG_EXT_VERSION
    uint8_t key3_usage;  // key 3 (Hall Effect V3) HID usage, 0 = sends nothing
    uint8_t game_keys;   // DEVICE_CONFIG_DEFAULT_GAME_KEYS; never 0
    uint8_t reserved;
} device_config_ext_t;

#define DEVICE_CONFIG_EXT_VERSION 1

/**
 * @brief Initialize device configuration from NVS (or set defaults).
 * Non-fatal: falls back to safe defaults on any NVS or validation failure.
 */
esp_err_t device_config_init(void);

/**
 * @brief Validate configuration parameters.
 */
bool device_config_validate(const device_config_data_t *cfg, char *err_msg, size_t err_msg_len);

// Puts back, in `incoming`, every setting whose stored value a host of
// `host_revision` cannot know: for a swipe, its action, key and modifiers
// together. Returns how many settings were kept. `revision_of` is
// swipe_action_revision; a parameter so the rule is tested with values newer
// than any that exist yet.
int device_config_keep_newer_than_host(device_config_data_t *incoming,
                                       const device_config_data_t *stored,
                                       uint32_t host_revision,
                                       uint8_t (*revision_of)(uint8_t action));

/**
 * @brief True if an NVS blob of `len` bytes claiming `version` is a layout
 * this firmware reads (the current one or an older, shorter one).
 */
bool device_config_blob_layout_ok(size_t len, uint32_t version);

/** @brief Every field to its default: unclaimed, default keys, pins and swipes. */
void device_config_set_defaults(device_config_data_t *cfg);

// device_config_sanitize_loaded()'s result: the fields it put back to default
#define DEVICE_CONFIG_FIELD_KEY1_USAGE  (1u << 0)
#define DEVICE_CONFIG_FIELD_KEY2_USAGE  (1u << 1)
#define DEVICE_CONFIG_FIELD_DEBOUNCE    (1u << 2)
#define DEVICE_CONFIG_FIELD_BRIGHTNESS  (1u << 3)
#define DEVICE_CONFIG_FIELD_SLEEP       (1u << 4)
#define DEVICE_CONFIG_FIELD_DISPLAY_HZ  (1u << 5)
#define DEVICE_CONFIG_FIELD_KEY1_GPIO   (1u << 6)
#define DEVICE_CONFIG_FIELD_KEY2_GPIO   (1u << 7)
#define DEVICE_CONFIG_FIELD_SWIPE_UP    (1u << 8)
#define DEVICE_CONFIG_FIELD_SWIPE_DOWN  (1u << 9)
#define DEVICE_CONFIG_FIELD_SWIPE_LEFT  (1u << 10)
#define DEVICE_CONFIG_FIELD_SWIPE_RIGHT (1u << 11)

/**
 * @brief Make a stored config valid by putting back to its default only each
 * field device_config_validate() would refuse: a key pin, a range, or a
 * swipe (its action, key and modifiers together). The owner is never
 * touched. A stored value can be one this firmware does not accept although
 * the firmware that stored it did (an allow-list change, a swipe action
 * from newer firmware after a rollback), and one such field must not cost
 * every other setting and the owner. Returns DEVICE_CONFIG_FIELD_* bits.
 */
uint32_t device_config_sanitize_loaded(device_config_data_t *cfg);

/**
 * @brief Turn the "cfg" blob read from NVS into the config to run with.
 * @p cfg holds the @p len bytes read over device_config_set_defaults(), so
 * an older, shorter blob keeps the defaults past its end. Migrates older
 * layouts to the current version and sanitizes the fields
 * (device_config_sanitize_loaded; the reset bits go to @p reset_fields).
 * Returns false for a layout this firmware does not read.
 */
bool device_config_load_blob(device_config_data_t *cfg, size_t len, uint32_t *reset_fields);

/**
 * @brief Validate Hall Effect key configuration parameters.
 */
bool device_config_validate_he(const he_key_settings_t in[2], char *err_msg, size_t err_msg_len);
// HE settings are kept for HE_KEYS_MAX keys; validate_he checks two at a time

/**
 * @brief Header GPIOs a key switch can be wired to. The bench debug GPIO may be
 * among them; check device_config_key_gpio_supported() before using one.
 */
extern const uint8_t KEY_GPIO_ALLOWED[];
extern const size_t KEY_GPIO_ALLOWED_COUNT;

/**
 * @brief True if a key switch can be wired to this GPIO on the board's headers.
 */
bool device_config_key_gpio_supported(uint32_t gpio);

/**
 * @brief Get current configuration snapshot.
 */
void device_config_get(device_config_data_t *out_cfg);

/**
 * @brief Apply configuration to hardware and subsystems in RAM.
 */
void device_config_apply(const device_config_data_t *cfg);

/**
 * @brief Set and save new configuration.
 * Applies to RAM immediately; if state is IDLE, commits to NVS immediately.
 * If active (PLAYING or COOLDOWN), marks dirty and defers NVS write until IDLE.
 */
esp_err_t device_config_set(const device_config_data_t *cfg);

/**
 * @brief Flush dirty configuration to NVS if in IDLE state.
 */
esp_err_t device_config_flush(void);

/** @brief True if the ext settings are values the pad accepts. */
bool device_config_validate_ext(const device_config_ext_t *ext, char *err_msg, size_t err_msg_len);

/** @brief The settings that live outside the v7 blob. */
void device_config_get_ext(device_config_ext_t *out);

/**
 * @brief Set, apply and save them (deferred to IDLE like the rest).
 * No write when unchanged.
 */
esp_err_t device_config_set_ext(const device_config_ext_t *ext);

/**
 * @brief Get current Hall Effect key configuration snapshot.
 */
void device_config_get_he(he_key_settings_t out[HE_KEYS_MAX]);

/**
 * @brief Apply Hall Effect configuration to hardware and subsystems in RAM.
 */
void device_config_apply_he(const he_key_settings_t in[HE_KEYS_MAX]);

/**
 * @brief Set and save new Hall Effect key configuration.
 * Applies to RAM immediately; if state is IDLE, commits to NVS immediately.
 * If active (PLAYING or COOLDOWN), marks dirty and defers NVS write until IDLE.
 */
esp_err_t device_config_set_he(const he_key_settings_t in[HE_KEYS_MAX]);

/**
 * @brief Copies the current owner id out. All zero when unclaimed.
 */
void device_config_get_owner(uint8_t out_owner[OWNER_ID_LEN]);

/**
 * @brief Records a new owner (§W3-2).
 *
 * An NVS write, so it is honoured only in IDLE (P1-3). Re-claiming by the
 * current owner is a no-op rather than a write. Returns ESP_OK when the pad
 * ends up owned by @p owner, ESP_ERR_INVALID_STATE while a map is running, and
 * ESP_ERR_INVALID_ARG for a missing or all-zero id.
 */
esp_err_t device_config_claim_owner(const uint8_t owner[OWNER_ID_LEN]);

#ifdef __cplusplus
}
#endif
