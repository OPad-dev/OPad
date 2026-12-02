// SetConfig's merge into the stored settings (config/config_from_proto.c)
#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "config/config_from_proto.h"

static config_set_t current(void)
{
    config_set_t s;
    memset(&s, 0, sizeof(s));
    device_config_set_defaults(&s.cfg);
    s.ext.version = DEVICE_CONFIG_EXT_VERSION;
    s.ext.key3_usage = DEVICE_CONFIG_DEFAULT_KEY3;
    s.ext.game_keys = DEVICE_CONFIG_DEFAULT_GAME_KEYS;
    he_key_settings_t pair[2];
    he_config_default_settings(pair);
    for (int k = 0; k < HE_KEYS_MAX; k++) s.he[k] = pair[0];
    return s;
}

// What a host sends to change nothing but brightness and sleep
static opad_ConfigPayload keep_all(void)
{
    opad_ConfigPayload c = opad_ConfigPayload_init_zero;
    c.brightness = DEVICE_CONFIG_DEFAULT_BRIGHTNESS;
    c.display_sleep_seconds = DEVICE_CONFIG_DEFAULT_SLEEP_S;
    return c;
}

static bool merge(const opad_ConfigPayload *c, config_set_t *io, char *err)
{
    return config_merge_set_config(c, CONFIG_REVISION_CURRENT, io, err, 64);
}

static void test_zero_keeps_current(void)
{
    config_set_t before = current(), io = before;
    opad_ConfigPayload c = keep_all();
    char err[64] = "";
    assert(merge(&c, &io, err));
    assert(memcmp(&io, &before, sizeof(io)) == 0);
    printf("✓ zero and absent fields keep the current settings\n");
}

static void test_values_apply(void)
{
    config_set_t io = current();
    opad_ConfigPayload c = keep_all();
    c.key1_hid_usage = 0x04;
    c.brightness = 40;
    c.swipe_up_action = opad_SwipeAction_SWIPE_ACTION_KEY;
    c.swipe_up_key = 0x12;
    c.swipe_up_modifiers = 0x01;
    c.has_key3_hid_usage = true;
    c.key3_hid_usage = 0;  // key 3 sends nothing: a value, not "keep"
    c.has_key2_he = true;
    c.key2_he.actuation = 600;
    c.key2_he.rt_mode = opad_HeRtMode_HE_RT_MODE_CONTINUOUS;
    char err[64] = "";
    assert(merge(&c, &io, err));
    assert(io.cfg.key1_usage == 0x04 && io.cfg.brightness == 40);
    assert(io.cfg.swipe_up_action == SWIPE_ACTION_KEY && io.cfg.swipe_up_key == 0x12);
    assert(io.cfg.swipe_mods[0] == 0x01);
    assert(io.ext.key3_usage == 0);
    assert(io.he[1].actuation == 600 && io.he[1].rapid_trigger && io.he[1].continuous);
    assert(io.he[0].actuation == current().he[0].actuation);
    printf("✓ sent fields apply\n");
}

static void test_he_value_is_not_truncated(void)
{
    // 0x10005 truncated to 16 bits is 5, a valid actuation (F5-07)
    config_set_t io = current();
    opad_ConfigPayload c = keep_all();
    c.has_key1_he = true;
    c.key1_he.actuation = 0x10005;
    char err[64] = "";
    assert(!merge(&c, &io, err));
    assert(strstr(err, "actuation"));
    io = current();
    c = keep_all();
    c.has_key3_he = true;
    c.key3_he.has_bottom_dead_zone = true;
    c.key3_he.bottom_dead_zone = 0x10000;  // 0 when truncated
    assert(!merge(&c, &io, err));
    printf("✓ an HE value wider than 16 bits is rejected, not truncated\n");
}

static void test_wide_modifiers_rejected(void)
{
    // 0x100 truncated to 8 bits is 0, no modifiers (F5-07)
    config_set_t io = current();
    opad_ConfigPayload c = keep_all();
    c.swipe_left_modifiers = 0x100;
    char err[64] = "";
    assert(!merge(&c, &io, err));
    assert(strstr(err, "modifiers"));
    printf("✓ swipe modifiers wider than 8 bits are rejected\n");
}

static void test_wide_key3_and_game_keys_rejected(void)
{
    config_set_t io = current();
    opad_ConfigPayload c = keep_all();
    c.has_key3_hid_usage = true;
    c.key3_hid_usage = 256;  // 0, "sends nothing", when truncated
    char err[64] = "";
    assert(!merge(&c, &io, err));

    io = current();
    c = keep_all();
    c.has_game_keys = true;
    c.game_keys = 0x101;  // 0x01 when truncated
    assert(!merge(&c, &io, err));

    io = current();
    c = keep_all();
    c.has_game_keys = true;
    c.game_keys = 0;  // present 0 is a value, and an invalid one
    assert(!merge(&c, &io, err));

    io = current();
    c = keep_all();  // absent keeps
    assert(merge(&c, &io, err) && io.ext.game_keys == DEVICE_CONFIG_DEFAULT_GAME_KEYS);
    printf("✓ key 3 usage and game keys: wide or zero rejected, absent kept\n");
}

static void test_unknown_rt_mode_kept(void)
{
    config_set_t io = current();
    io.he[0].rapid_trigger = true;
    io.he[0].continuous = true;
    opad_ConfigPayload c = keep_all();
    c.has_key1_he = true;
    c.key1_he.rt_mode = (opad_HeRtMode)9;  // a newer host's mode
    char err[64] = "";
    assert(merge(&c, &io, err));
    assert(io.he[0].rapid_trigger && io.he[0].continuous);
    printf("✓ an unknown rapid trigger mode keeps the current one\n");
}

static void test_wide_swipe_values_rejected(void)
{
    config_set_t io = current();
    opad_ConfigPayload c = keep_all();
    c.swipe_down_action = (opad_SwipeAction)0x107;  // 7 (volume up) when truncated
    char err[64] = "";
    assert(!merge(&c, &io, err));
    printf("✓ a swipe action wider than 8 bits is rejected\n");
}

int main(void)
{
    test_zero_keeps_current();
    test_values_apply();
    test_he_value_is_not_truncated();
    test_wide_modifiers_rejected();
    test_wide_key3_and_game_keys_rejected();
    test_unknown_rt_mode_kept();
    test_wide_swipe_values_rejected();
    printf("All config merge tests passed!\n");
    return 0;
}
