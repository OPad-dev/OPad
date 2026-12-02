#include <stdio.h>
#include <assert.h>
#include <string.h>
#include "config/device_config.h"

static void test_null_config_rejected(void)
{
    char err[64] = {0};
    bool ok = device_config_validate(NULL, err, sizeof(err));
    assert(!ok);
    assert(strcmp(err, "null config") == 0);
    printf("✓ test_null_config_rejected passed\n");
}

static void test_valid_config_accepted(void)
{
    device_config_data_t cfg = {
        .version = DEVICE_CONFIG_VERSION,
        .key1_usage = 0x1D, // 'Z'
        .key2_usage = 0x1B, // 'X'
        .key1_gpio = DEVICE_CONFIG_DEFAULT_KEY1_GPIO,
        .key2_gpio = DEVICE_CONFIG_DEFAULT_KEY2_GPIO,
        .debounce_us = 5000,
        .brightness = 80,
        .sleep_s = 600,
        .swipe_left_action = SWIPE_ACTION_PREV_TRACK,
        .swipe_right_action = SWIPE_ACTION_NEXT_TRACK,
        .swipe_up_action = SWIPE_ACTION_VOLUME_UP,
        .swipe_down_action = SWIPE_ACTION_VOLUME_DOWN,
    };
    char err[64] = {0};
    bool ok = device_config_validate(&cfg, err, sizeof(err));
    assert(ok);
    assert(err[0] == '\0');
    printf("✓ test_valid_config_accepted passed\n");
}

static void test_invalid_key_usages_rejected(void)
{
    device_config_data_t cfg = {
        .version = DEVICE_CONFIG_VERSION,
        .key1_usage = 0x03, // Below 0x04
        .key2_usage = 0x1B,
        .key1_gpio = DEVICE_CONFIG_DEFAULT_KEY1_GPIO,
        .key2_gpio = DEVICE_CONFIG_DEFAULT_KEY2_GPIO,
        .debounce_us = 5000,
        .brightness = 80,
        .sleep_s = 600,
        .swipe_left_action = SWIPE_ACTION_PREV_TRACK,
        .swipe_right_action = SWIPE_ACTION_NEXT_TRACK,
        .swipe_up_action = SWIPE_ACTION_VOLUME_UP,
        .swipe_down_action = SWIPE_ACTION_VOLUME_DOWN,
    };
    char err[64] = {0};
    bool ok = device_config_validate(&cfg, err, sizeof(err));
    assert(!ok);
    assert(strstr(err, "invalid key1 usage") != NULL);

    cfg.key1_usage = 0x1D;
    cfg.key2_usage = 0xE8; // Above 0xE7
    memset(err, 0, sizeof(err));
    ok = device_config_validate(&cfg, err, sizeof(err));
    assert(!ok);
    assert(strstr(err, "invalid key2 usage") != NULL);
    printf("✓ test_invalid_key_usages_rejected passed\n");
}

static void test_debounce_bounds(void)
{
    device_config_data_t cfg = {
        .version = DEVICE_CONFIG_VERSION,
        .key1_usage = 0x1D,
        .key2_usage = 0x1B,
        .key1_gpio = DEVICE_CONFIG_DEFAULT_KEY1_GPIO,
        .key2_gpio = DEVICE_CONFIG_DEFAULT_KEY2_GPIO,
        .debounce_us = 499, // Below 500
        .brightness = 80,
        .sleep_s = 600,
        .swipe_left_action = SWIPE_ACTION_PREV_TRACK,
        .swipe_right_action = SWIPE_ACTION_NEXT_TRACK,
        .swipe_up_action = SWIPE_ACTION_VOLUME_UP,
        .swipe_down_action = SWIPE_ACTION_VOLUME_DOWN,
    };
    char err[64] = {0};
    bool ok = device_config_validate(&cfg, err, sizeof(err));
    assert(!ok);
    assert(strstr(err, "debounce") != NULL);

    cfg.debounce_us = 20001; // Above 20000
    memset(err, 0, sizeof(err));
    ok = device_config_validate(&cfg, err, sizeof(err));
    assert(!ok);
    assert(strstr(err, "debounce") != NULL);

    cfg.debounce_us = 500; // Exact min
    ok = device_config_validate(&cfg, err, sizeof(err));
    assert(ok);

    cfg.debounce_us = 20000; // Exact max
    ok = device_config_validate(&cfg, err, sizeof(err));
    assert(ok);
    printf("✓ test_debounce_bounds passed\n");
}

static void test_brightness_and_sleep_bounds(void)
{
    device_config_data_t cfg = {
        .version = DEVICE_CONFIG_VERSION,
        .key1_usage = 0x1D,
        .key2_usage = 0x1B,
        .key1_gpio = DEVICE_CONFIG_DEFAULT_KEY1_GPIO,
        .key2_gpio = DEVICE_CONFIG_DEFAULT_KEY2_GPIO,
        .debounce_us = 5000,
        .brightness = 101, // Above 100
        .sleep_s = 600,
        .swipe_left_action = SWIPE_ACTION_PREV_TRACK,
        .swipe_right_action = SWIPE_ACTION_NEXT_TRACK,
        .swipe_up_action = SWIPE_ACTION_VOLUME_UP,
        .swipe_down_action = SWIPE_ACTION_VOLUME_DOWN,
    };
    char err[64] = {0};
    bool ok = device_config_validate(&cfg, err, sizeof(err));
    assert(!ok);
    assert(strstr(err, "brightness") != NULL);

    cfg.brightness = 100;
    cfg.sleep_s = 5; // Below 10
    memset(err, 0, sizeof(err));
    ok = device_config_validate(&cfg, err, sizeof(err));
    assert(!ok);
    assert(strstr(err, "sleep") != NULL);

    cfg.sleep_s = 86401; // Above 86400
    memset(err, 0, sizeof(err));
    ok = device_config_validate(&cfg, err, sizeof(err));
    assert(!ok);
    assert(strstr(err, "sleep") != NULL);

    cfg.sleep_s = 0; // Disabled is allowed
    ok = device_config_validate(&cfg, err, sizeof(err));
    assert(ok);
    printf("✓ test_brightness_and_sleep_bounds passed\n");
}

static void test_gameplay_display_hz_bounds(void)
{
    device_config_data_t cfg = {
        .version = DEVICE_CONFIG_VERSION,
        .key1_usage = 0x1D,
        .key2_usage = 0x1B,
        .key1_gpio = DEVICE_CONFIG_DEFAULT_KEY1_GPIO,
        .key2_gpio = DEVICE_CONFIG_DEFAULT_KEY2_GPIO,
        .debounce_us = 5000,
        .brightness = 100,
        .sleep_s = 600,
        .swipe_left_action = SWIPE_ACTION_PREV_TRACK,
        .swipe_right_action = SWIPE_ACTION_NEXT_TRACK,
        .swipe_up_action = SWIPE_ACTION_VOLUME_UP,
        .swipe_down_action = SWIPE_ACTION_VOLUME_DOWN,
        .gameplay_display_hz = 61, // Above 60
    };
    char err[64] = {0};
    bool ok = device_config_validate(&cfg, err, sizeof(err));
    assert(!ok);
    assert(strstr(err, "gameplay display hz") != NULL);

    cfg.gameplay_display_hz = 60; // Max allowed
    ok = device_config_validate(&cfg, err, sizeof(err));
    assert(ok);

    cfg.gameplay_display_hz = 1; // Min allowed
    ok = device_config_validate(&cfg, err, sizeof(err));
    assert(ok);

    cfg.gameplay_display_hz = 0; // 0 = default (allowed)
    ok = device_config_validate(&cfg, err, sizeof(err));
    assert(ok);
    printf("✓ test_gameplay_display_hz_bounds passed\n");
}

static void test_key_gpio_allow_list(void)
{
    device_config_data_t cfg = {
        .version = DEVICE_CONFIG_VERSION,
        .key1_usage = 0x1D,
        .key2_usage = 0x1B,
        .debounce_us = 5000,
        .brightness = 100,
        .sleep_s = 600,
        .swipe_left_action = SWIPE_ACTION_PREV_TRACK,
        .swipe_right_action = SWIPE_ACTION_NEXT_TRACK,
        .swipe_up_action = SWIPE_ACTION_VOLUME_UP,
        .swipe_down_action = SWIPE_ACTION_VOLUME_DOWN,
        .key1_gpio = 14,
        .key2_gpio = 9,
    };
    char err[64] = {0};
    assert(device_config_validate(&cfg, err, sizeof(err)));

    // Every header pin free on the Waveshare board, and the shared list is exactly those
    const uint32_t allowed[] = {2, 4, 6, 7, 9, 10, 11, 12, 13, 14, 15, 16, 18, 21};
    assert(KEY_GPIO_ALLOWED_COUNT == sizeof(allowed) / sizeof(allowed[0]));
    for (size_t i = 0; i < sizeof(allowed) / sizeof(allowed[0]); i++) {
        assert(KEY_GPIO_ALLOWED[i] == allowed[i]);
#if defined(CONFIG_OPAD_BENCH_DEBUG_GPIO)
        if (allowed[i] == CONFIG_OPAD_BENCH_DEBUG_GPIO_NUM) {
            continue;
        }
#endif
        assert(device_config_key_gpio_supported(allowed[i]));
    }
#if defined(CONFIG_OPAD_BENCH_DEBUG_GPIO)
    // The bench debug output is driven by the firmware, never a key
    assert(!device_config_key_gpio_supported(CONFIG_OPAD_BENCH_DEBUG_GPIO_NUM));
    cfg.key1_gpio = CONFIG_OPAD_BENCH_DEBUG_GPIO_NUM;
    memset(err, 0, sizeof(err));
    assert(!device_config_validate(&cfg, err, sizeof(err)));
    assert(strstr(err, "key1 gpio") != NULL);
    cfg.key1_gpio = 14;
#endif
    // Unset, USB, module-ID ADC, UART0 console, I2C, CAM_PWDN pull-down, LCD, strapping,
    // out of range
    const uint32_t rejected[] = {0, 1, 3, 5, 8, 17, 19, 20, 38, 39, 43, 44, 45, 46, 47, 48, 49, 255};
    for (size_t i = 0; i < sizeof(rejected) / sizeof(rejected[0]); i++) {
        assert(!device_config_key_gpio_supported(rejected[i]));
    }

    cfg.key1_gpio = 19;
    memset(err, 0, sizeof(err));
    assert(!device_config_validate(&cfg, err, sizeof(err)));
    assert(strstr(err, "key1 gpio") != NULL);

    cfg.key1_gpio = 14;
    cfg.key2_gpio = 43;
    memset(err, 0, sizeof(err));
    assert(!device_config_validate(&cfg, err, sizeof(err)));
    assert(strstr(err, "key2 gpio") != NULL);

    cfg.key2_gpio = 14; // Same pin for both keys
    memset(err, 0, sizeof(err));
    assert(!device_config_validate(&cfg, err, sizeof(err)));
    assert(strstr(err, "share gpio") != NULL);

    cfg.key1_gpio = 8; // Module-ID divider holds it LOW: would read as a held key
    cfg.key2_gpio = 9;
    memset(err, 0, sizeof(err));
    assert(!device_config_validate(&cfg, err, sizeof(err)));
    assert(strstr(err, "key1 gpio") != NULL);

    cfg.key1_gpio = 2;
    cfg.key2_gpio = 21;
    assert(device_config_validate(&cfg, err, sizeof(err)));
    printf("✓ test_key_gpio_allow_list passed\n");
}

static void test_swipe_actions(void)
{
    device_config_data_t cfg = {
        .version = DEVICE_CONFIG_VERSION,
        .key1_usage = 0x1D,
        .key2_usage = 0x1B,
        .key1_gpio = DEVICE_CONFIG_DEFAULT_KEY1_GPIO,
        .key2_gpio = DEVICE_CONFIG_DEFAULT_KEY2_GPIO,
        .debounce_us = 5000,
        .brightness = 80,
        .sleep_s = 600,
        .swipe_left_action = SWIPE_ACTION_NONE,
        .swipe_right_action = SWIPE_ACTION_MUTE,
        .swipe_up_action = SWIPE_ACTION_VOLUME_UP,
        .swipe_down_action = SWIPE_ACTION_VOLUME_DOWN,
    };
    char err[64] = {0};
    assert(device_config_validate(&cfg, err, sizeof(err)));

    // 0 is "keep current" on the wire, never a stored action
    cfg.swipe_left_action = 0;
    assert(!device_config_validate(&cfg, err, sizeof(err)));
    assert(strstr(err, "left swipe") != NULL);
    cfg.swipe_left_action = SWIPE_ACTION_VOLUME_DOWN + 1;
    assert(!device_config_validate(&cfg, err, sizeof(err)));

    // A key action needs a key
    cfg.swipe_left_action = SWIPE_ACTION_NONE;
    cfg.swipe_right_action = SWIPE_ACTION_KEY;
    assert(!device_config_validate(&cfg, err, sizeof(err)));
    assert(strstr(err, "right swipe") != NULL);
    cfg.swipe_right_key = 0x3B; // F2
    assert(device_config_validate(&cfg, err, sizeof(err)));
    cfg.swipe_right_key = 0x03;
    assert(!device_config_validate(&cfg, err, sizeof(err)));

    // A key kept from an earlier KEY action is fine under another action
    cfg.swipe_right_action = SWIPE_ACTION_NEXT_TRACK;
    cfg.swipe_right_key = 0x3B;
    assert(device_config_validate(&cfg, err, sizeof(err)));
    // Up/down take any action, volume included on left/right too
    cfg.swipe_up_action = SWIPE_ACTION_VOLUME_DOWN;
    cfg.swipe_down_action = SWIPE_ACTION_KEY;
    cfg.swipe_down_key = 0x29; // Esc
    cfg.swipe_left_action = SWIPE_ACTION_VOLUME_UP;
    assert(device_config_validate(&cfg, err, sizeof(err)));
    cfg.swipe_down_key = 0;
    assert(!device_config_validate(&cfg, err, sizeof(err)));
    assert(strstr(err, "down swipe") != NULL);
    cfg.swipe_down_action = SWIPE_ACTION_NEXT_TRACK;
    cfg.swipe_up_action = SWIPE_ACTION_VOLUME_DOWN + 1;
    assert(!device_config_validate(&cfg, err, sizeof(err)));
    assert(strstr(err, "up swipe") != NULL);
    printf("✓ test_swipe_actions passed\n");
}

// A swipe action table from a later firmware: 9 came in with revision 2
static uint8_t later_revision_of(uint8_t action)
{
    return action == 9 ? 2 : swipe_action_revision(action);
}

static void test_host_cannot_overwrite_what_it_does_not_know(void)
{
    // Every action that exists is revision 1, and nothing else is an action
    for (uint8_t a = SWIPE_ACTION_NONE; a <= SWIPE_ACTION_VOLUME_DOWN; a++) {
        assert(swipe_action_revision(a) == CONFIG_REVISION_BASE);
    }
    assert(swipe_action_revision(0) == 0);
    assert(swipe_action_revision(SWIPE_ACTION_VOLUME_DOWN + 1) == 0);
    assert(CONFIG_REVISION_CURRENT == CONFIG_REVISION_BASE);

    // The pad stores an action from revision 2 on swipe down, with its key
    // and modifiers; an app from before it shows "Volume down" there and
    // sends that back with every save
    device_config_data_t stored = {
        .swipe_up_action = SWIPE_ACTION_VOLUME_UP,
        .swipe_down_action = 9,
        .swipe_down_key = 0x3A,
        .swipe_left_action = SWIPE_ACTION_PREV_TRACK,
        .swipe_right_action = SWIPE_ACTION_NEXT_TRACK,
        .swipe_mods = {0, 0x01, 0, 0},
        .brightness = 80,
    };
    device_config_data_t from_host = stored;
    from_host.swipe_down_action = SWIPE_ACTION_VOLUME_DOWN;
    from_host.swipe_down_key = 0;
    from_host.swipe_mods[1] = 0;
    from_host.swipe_left_action = SWIPE_ACTION_MUTE; // a real choice
    from_host.brightness = 40;                       // and another

    // No revision in its Hello (0), or revision 1: swipe down is kept whole,
    // everything it does know goes through
    for (uint32_t host = 0; host <= 1; host++) {
        device_config_data_t incoming = from_host;
        assert(device_config_keep_newer_than_host(&incoming, &stored, host, later_revision_of) == 1);
        assert(incoming.swipe_down_action == 9);
        assert(incoming.swipe_down_key == 0x3A);
        assert(incoming.swipe_mods[1] == 0x01);
        assert(incoming.swipe_left_action == SWIPE_ACTION_MUTE);
        assert(incoming.brightness == 40);
    }

    // An app that knows revision 2 chose what it sent
    device_config_data_t incoming = from_host;
    assert(device_config_keep_newer_than_host(&incoming, &stored, 2, later_revision_of) == 0);
    assert(incoming.swipe_down_action == SWIPE_ACTION_VOLUME_DOWN);
    assert(incoming.swipe_mods[1] == 0);

    // With today's actions there is nothing to keep, for any host
    incoming = from_host;
    stored.swipe_down_action = SWIPE_ACTION_MUTE;
    assert(device_config_keep_newer_than_host(&incoming, &stored, 0, swipe_action_revision) == 0);
    assert(incoming.swipe_down_action == SWIPE_ACTION_VOLUME_DOWN);

    printf("✓ test_host_cannot_overwrite_what_it_does_not_know passed\n");
}

static void test_v7_blob_with_no_he_key(void)
{
    // Firmware from before the HE work stores and reads exactly this 64-byte
    // v7 blob. Growing it is what broke rollbacks; HE settings live in he_cfg.
    assert(DEVICE_CONFIG_VERSION == 7);
    assert(sizeof(device_config_data_t) == 64);

    // The loader (device_config_init) takes the 64-byte v7 blob and older,
    // shorter layouts, and nothing else
    assert(device_config_blob_layout_ok(64, 7));
    assert(device_config_blob_layout_ok(offsetof(device_config_data_t, swipe_mods), 6));
    assert(device_config_blob_layout_ok(offsetof(device_config_data_t, key1_gpio), 1));
    assert(!device_config_blob_layout_ok(64, 6));
    assert(!device_config_blob_layout_ok(64 + 2 * sizeof(he_key_settings_t), 8));
    assert(!device_config_blob_layout_ok(63, 7));

    // No he_cfg key: device_config_init fails nvs_get_blob and keeps the
    // defaults the unpack leaves behind
    he_key_settings_t he_keys[2];
    memset(he_keys, 0xAB, sizeof(he_keys));
    assert(!he_config_record_unpack(NULL, 0, he_keys));
    char err[64] = {0};
    assert(device_config_validate_he(he_keys, err, sizeof(err)));
    for (int k = 0; k < 2; k++) {
        assert(he_keys[k].actuation == HE_CONFIG_DEFAULT_ACTUATION);
        assert(he_keys[k].release_hyst == HE_CONFIG_DEFAULT_HYSTERESIS);
        assert(he_keys[k].top_reset == HE_CONFIG_DEFAULT_TOP_RESET);
        assert(he_keys[k].rt_press == HE_CONFIG_DEFAULT_RT_PRESS);
        assert(he_keys[k].rt_release == HE_CONFIG_DEFAULT_RT_RELEASE);
        assert(he_keys[k].bottom_dz == HE_CONFIG_DEFAULT_BOTTOM_DZ);
        assert(!he_keys[k].rapid_trigger);
        assert(!he_keys[k].continuous);
    }

    printf("✓ test_v7_blob_with_no_he_key passed\n");
}

// A full v7 blob as some firmware stored it: owned, every field off its default
static void stored_v7(device_config_data_t *cfg)
{
    device_config_set_defaults(cfg);
    cfg->key1_usage = 0x07;
    cfg->key2_usage = 0x09;
    cfg->debounce_us = 2000;
    cfg->brightness = 40;
    cfg->sleep_s = 120;
    cfg->gameplay_display_hz = 30;
    cfg->key1_gpio = 6;
    cfg->key2_gpio = 2;
    memset(cfg->owner_id, 0x5A, OWNER_ID_LEN);
    cfg->swipe_left_action = SWIPE_ACTION_KEY;
    cfg->swipe_left_key = 0x2C;
    cfg->swipe_mods[2] = 0x01;
    cfg->swipe_right_action = SWIPE_ACTION_MUTE;
    cfg->swipe_up_action = SWIPE_ACTION_NONE;
    cfg->swipe_down_action = SWIPE_ACTION_PLAY_PAUSE;
}

static void test_stored_blob_resets_only_the_bad_field(void)
{
    const size_t len = sizeof(device_config_data_t);
    device_config_data_t cfg, want;
    uint32_t reset = 0;

    // A clean blob loads as stored
    stored_v7(&cfg);
    want = cfg;
    assert(device_config_load_blob(&cfg, len, &reset));
    assert(reset == 0 && memcmp(&cfg, &want, len) == 0);

    // Key 1 on GPIO8, allowed before the 2026-09-24 allow-list change: only
    // that pin goes back to its default; the owner and the rest stay
    stored_v7(&cfg);
    cfg.key1_gpio = 8;
    want = cfg;
    want.key1_gpio = DEVICE_CONFIG_DEFAULT_KEY1_GPIO;
    assert(device_config_load_blob(&cfg, len, &reset));
    assert(reset == DEVICE_CONFIG_FIELD_KEY1_GPIO);
    assert(memcmp(&cfg, &want, len) == 0);
    assert(device_config_validate(&cfg, NULL, 0));

    // A swipe action from newer firmware (rolled back from): that swipe's
    // action, key and modifiers go back to the default together
    stored_v7(&cfg);
    cfg.swipe_left_action = 9;
    want = cfg;
    want.swipe_left_action = DEVICE_CONFIG_DEFAULT_SWIPE_LEFT;
    want.swipe_left_key = 0;
    want.swipe_mods[2] = 0;
    assert(device_config_load_blob(&cfg, len, &reset));
    assert(reset == DEVICE_CONFIG_FIELD_SWIPE_LEFT);
    assert(memcmp(&cfg, &want, len) == 0);

    // Several bad ranges at once
    stored_v7(&cfg);
    cfg.key2_usage = 0x01;
    cfg.debounce_us = 1;
    cfg.brightness = 101;
    cfg.sleep_s = 5;
    cfg.gameplay_display_hz = 61;
    cfg.swipe_up_action = SWIPE_ACTION_KEY;  // with no key
    want = cfg;
    want.key2_usage = DEVICE_CONFIG_DEFAULT_KEY2;
    want.debounce_us = DEVICE_CONFIG_DEFAULT_DEBOUNCE_US;
    want.brightness = DEVICE_CONFIG_DEFAULT_BRIGHTNESS;
    want.sleep_s = DEVICE_CONFIG_DEFAULT_SLEEP_S;
    want.gameplay_display_hz = DEVICE_CONFIG_DEFAULT_GAMEPLAY_DISPLAY_HZ;
    want.swipe_up_action = DEVICE_CONFIG_DEFAULT_SWIPE_UP;
    assert(device_config_load_blob(&cfg, len, &reset));
    assert(reset == (DEVICE_CONFIG_FIELD_KEY2_USAGE | DEVICE_CONFIG_FIELD_DEBOUNCE |
                     DEVICE_CONFIG_FIELD_BRIGHTNESS | DEVICE_CONFIG_FIELD_SLEEP |
                     DEVICE_CONFIG_FIELD_DISPLAY_HZ | DEVICE_CONFIG_FIELD_SWIPE_UP));
    assert(memcmp(&cfg, &want, len) == 0);

    // A bad Key 1 pin whose default is Key 2's pin: both pins go back to
    // their defaults rather than sharing one
    stored_v7(&cfg);
    cfg.key1_gpio = 8;
    cfg.key2_gpio = DEVICE_CONFIG_DEFAULT_KEY1_GPIO;
    assert(device_config_load_blob(&cfg, len, &reset));
    assert(reset == (DEVICE_CONFIG_FIELD_KEY1_GPIO | DEVICE_CONFIG_FIELD_KEY2_GPIO));
    assert(cfg.key1_gpio == DEVICE_CONFIG_DEFAULT_KEY1_GPIO && cfg.key2_gpio == DEVICE_CONFIG_DEFAULT_KEY2_GPIO);
    assert(cfg.owner_id[0] == 0x5A && cfg.key1_usage == 0x07);

    // An unknown layout is still not read at all
    stored_v7(&cfg);
    assert(!device_config_load_blob(&cfg, len - 1, &reset));

    printf("✓ test_stored_blob_resets_only_the_bad_field passed\n");
}

static void test_older_blobs_load_and_migrate(void)
{
    // A v5 blob: read over the defaults, its one "inverted" byte where
    // swipe_up_action now is
    device_config_data_t cfg;
    device_config_set_defaults(&cfg);
    cfg.version = 5;
    memset(cfg.owner_id, 0x11, OWNER_ID_LEN);
    cfg.swipe_up_action = 1;
    uint32_t reset = 0xFFFFFFFF;
    assert(device_config_load_blob(&cfg, offsetof(device_config_data_t, swipe_up_action) + 1, &reset));
    assert(reset == 0);
    assert(cfg.version == DEVICE_CONFIG_VERSION);
    assert(cfg.swipe_up_action == SWIPE_ACTION_VOLUME_DOWN && cfg.swipe_down_action == SWIPE_ACTION_VOLUME_UP);
    assert(cfg.owner_id[15] == 0x11);

    // A v1 blob with a bad keycode: the fields after it keep the defaults,
    // the keycode alone is reset
    device_config_set_defaults(&cfg);
    cfg.version = 1;
    cfg.key1_usage = 0xFF;
    cfg.brightness = 55;
    assert(device_config_load_blob(&cfg, offsetof(device_config_data_t, key1_gpio), &reset));
    assert(reset == DEVICE_CONFIG_FIELD_KEY1_USAGE);
    assert(cfg.key1_usage == DEVICE_CONFIG_DEFAULT_KEY1 && cfg.brightness == 55);
    assert(cfg.version == DEVICE_CONFIG_VERSION);
    printf("✓ test_older_blobs_load_and_migrate passed\n");
}

static void test_he_settings_equal(void)
{
    he_key_settings_t a[2];
    he_key_settings_t b[2];
    he_config_default_settings(a);
    he_config_default_settings(b);
    assert(he_config_settings_equal(a, b));
    b[1].bottom_dz = 50;
    assert(!he_config_settings_equal(a, b));
    b[1].bottom_dz = a[1].bottom_dz;
    b[0].continuous = !a[0].continuous;
    assert(!he_config_settings_equal(a, b));
    printf("✓ test_he_settings_equal passed\n");
}

static void test_corrupt_or_short_he_record(void)
{
    he_key_settings_t keys[2];
    he_config_record_t rec;

    // Default settings
    he_config_default_settings(keys);
    keys[0].actuation = 450;
    he_config_record_pack(&rec, keys);

    // NULL buffer
    he_key_settings_t out[2];
    assert(!he_config_record_unpack(NULL, sizeof(rec), out));
    assert(out[0].actuation == HE_CONFIG_DEFAULT_ACTUATION);

    // Short buffer
    assert(!he_config_record_unpack(&rec, sizeof(rec) - 1, out));
    assert(out[0].actuation == HE_CONFIG_DEFAULT_ACTUATION);

    // Oversized buffer
    uint8_t long_buf[sizeof(rec) + 4];
    memcpy(long_buf, &rec, sizeof(rec));
    assert(!he_config_record_unpack(long_buf, sizeof(long_buf), out));
    assert(out[0].actuation == HE_CONFIG_DEFAULT_ACTUATION);

    // Corrupted magic
    he_config_record_t bad_magic = rec;
    bad_magic.magic = 0xDEADBEEFu;
    assert(!he_config_record_unpack(&bad_magic, sizeof(bad_magic), out));
    assert(out[0].actuation == HE_CONFIG_DEFAULT_ACTUATION);

    // Corrupted version
    he_config_record_t bad_ver = rec;
    bad_ver.version = 99;
    assert(!he_config_record_unpack(&bad_ver, sizeof(bad_ver), out));
    assert(out[0].actuation == HE_CONFIG_DEFAULT_ACTUATION);

    // Corrupted CRC32
    he_config_record_t bad_crc = rec;
    bad_crc.crc32 ^= 0xFFFFFFFFu;
    assert(!he_config_record_unpack(&bad_crc, sizeof(bad_crc), out));
    assert(out[0].actuation == HE_CONFIG_DEFAULT_ACTUATION);

    // Corrupted field with valid CRC
    he_config_record_t bad_field = rec;
    bad_field.keys[0].actuation = 1001; // out of range
    bad_field.crc32 = he_config_crc32(&bad_field, offsetof(he_config_record_t, crc32));
    assert(!he_config_record_unpack(&bad_field, sizeof(bad_field), out));
    assert(out[0].actuation == HE_CONFIG_DEFAULT_ACTUATION);

    printf("✓ test_corrupt_or_short_he_record passed\n");
}

static void test_he_record_round_trip(void)
{
    he_key_settings_t in[2] = {
        {
            .actuation = 400,
            .release_hyst = 80,
            .top_reset = 50,
            .rt_press = 120,
            .rt_release = 120,
            .bottom_dz = 30,
            .rapid_trigger = true,
            .continuous = true,
        },
        {
            .actuation = 600,
            .release_hyst = 150,
            .top_reset = 100,
            .rt_press = 200,
            .rt_release = 200,
            .bottom_dz = 0,
            .rapid_trigger = true,
            .continuous = false,
            .no_floor = true,
        },
    };

    he_config_record_t rec;
    he_config_record_pack(&rec, in);
    // Only key 2 asked for no floor: bit 1 of the header's flags
    assert(rec.flags == 2u);

    assert(rec.magic == HE_CONFIG_RECORD_MAGIC);
    assert(rec.version == HE_CONFIG_RECORD_VERSION);
    assert(rec.crc32 == he_config_crc32(&rec, offsetof(he_config_record_t, crc32)));

    he_key_settings_t out[2];
    bool ok = he_config_record_unpack(&rec, sizeof(rec), out);
    assert(ok);

    for (int k = 0; k < 2; k++) {
        assert(out[k].actuation == in[k].actuation);
        assert(out[k].release_hyst == in[k].release_hyst);
        assert(out[k].top_reset == in[k].top_reset);
        assert(out[k].rt_press == in[k].rt_press);
        assert(out[k].rt_release == in[k].rt_release);
        assert(out[k].bottom_dz == in[k].bottom_dz);
        assert(out[k].rapid_trigger == in[k].rapid_trigger);
        assert(out[k].continuous == in[k].continuous);
        assert(out[k].no_floor == in[k].no_floor);
    }

    // A record from firmware predating the flag (flags 0) loads with floors
    rec.flags = 0;
    rec.crc32 = he_config_crc32(&rec, offsetof(he_config_record_t, crc32));
    assert(he_config_record_unpack(&rec, sizeof(rec), out));
    assert(!out[0].no_floor && !out[1].no_floor);

    printf("✓ test_he_record_round_trip passed\n");
}

static void test_he_settings_bounds(void)
{
    he_key_settings_t keys[2];
    he_config_default_settings(keys);

    char err[64] = {0};
    assert(device_config_validate_he(keys, err, sizeof(err)));

    // Actuation > 1000
    keys[0].actuation = 1001;
    assert(!device_config_validate_he(keys, err, sizeof(err)));
    assert(strstr(err, "actuation") != NULL);
    keys[0].actuation = 500;

    // Hysteresis > 1000
    keys[1].release_hyst = 1001;
    assert(!device_config_validate_he(keys, err, sizeof(err)));
    assert(strstr(err, "hysteresis") != NULL);
    keys[1].release_hyst = 100;

    // Top reset > 1000
    keys[0].top_reset = 1001;
    assert(!device_config_validate_he(keys, err, sizeof(err)));
    assert(strstr(err, "top_reset") != NULL);
    keys[0].top_reset = 100;

    // rt_press > 1000
    keys[1].rt_press = 1001;
    assert(!device_config_validate_he(keys, err, sizeof(err)));
    assert(strstr(err, "rt_press") != NULL);
    keys[1].rt_press = 150;

    // rt_release > 1000
    keys[0].rt_release = 1001;
    assert(!device_config_validate_he(keys, err, sizeof(err)));
    assert(strstr(err, "rt_release") != NULL);
    keys[0].rt_release = 150;

    // bottom_dz > 1000
    keys[1].bottom_dz = 1001;
    assert(!device_config_validate_he(keys, err, sizeof(err)));
    assert(strstr(err, "bottom_dz") != NULL);
    keys[1].bottom_dz = 0;

    assert(device_config_validate_he(keys, err, sizeof(err)));

    printf("✓ test_he_settings_bounds passed\n");
}

int main(void)
{
    test_null_config_rejected();
    test_valid_config_accepted();
    test_invalid_key_usages_rejected();
    test_debounce_bounds();
    test_brightness_and_sleep_bounds();
    test_gameplay_display_hz_bounds();
    test_key_gpio_allow_list();
    test_swipe_actions();
    test_host_cannot_overwrite_what_it_does_not_know();
    test_v7_blob_with_no_he_key();
    test_stored_blob_resets_only_the_bad_field();
    test_older_blobs_load_and_migrate();
    test_he_settings_equal();
    test_corrupt_or_short_he_record();
    test_he_record_round_trip();
    test_he_settings_bounds();
    printf("All config validation unit tests passed successfully!\n");
    return 0;
}
