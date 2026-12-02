#include "config_from_proto.h"
#include <stdio.h>

// Out-of-range values become ones the validators reject, never a valid
// value they happen to truncate to (actuation 65541 is not 5)
static uint16_t he_field(uint32_t v)
{
    return v > UINT16_MAX ? UINT16_MAX : (uint16_t)v;
}

// The fields the host sent; 0 / absent keeps the current value
static void apply_he_settings(he_key_settings_t *k, const opad_HeKeySettings *c)
{
    if (c->actuation > 0) k->actuation = he_field(c->actuation);
    if (c->release_hyst > 0) k->release_hyst = he_field(c->release_hyst);
    if (c->top_reset > 0) k->top_reset = he_field(c->top_reset);
    if (c->rt_press > 0) k->rt_press = he_field(c->rt_press);
    if (c->rt_release > 0) k->rt_release = he_field(c->rt_release);
    if (c->has_bottom_dead_zone) k->bottom_dz = he_field(c->bottom_dead_zone);
    if (c->has_allow_below_noise_floor) k->no_floor = c->allow_below_noise_floor;
    if (c->rt_mode == opad_HeRtMode_HE_RT_MODE_OFF) {
        k->rapid_trigger = false;
        k->continuous = false;
    } else if (c->rt_mode == opad_HeRtMode_HE_RT_MODE_NORMAL) {
        k->rapid_trigger = true;
        k->continuous = false;
    } else if (c->rt_mode == opad_HeRtMode_HE_RT_MODE_CONTINUOUS) {
        k->rapid_trigger = true;
        k->continuous = true;
    }
}

bool config_merge_set_config(const opad_ConfigPayload *c, uint32_t host_revision,
                             config_set_t *io, char *err, size_t err_len)
{
    device_config_data_t *dcfg = &io->cfg;
    const device_config_data_t stored = *dcfg;

    if (c->key1_hid_usage > 0) dcfg->key1_usage = c->key1_hid_usage;
    if (c->key2_hid_usage > 0) dcfg->key2_usage = c->key2_hid_usage;
    if (c->debounce_us > 0) dcfg->debounce_us = c->debounce_us;
    dcfg->brightness = c->brightness;
    dcfg->sleep_s = c->display_sleep_seconds;
    if (c->gameplay_display_hz > 0) dcfg->gameplay_display_hz = c->gameplay_display_hz;
    if (c->key1_gpio > 0) dcfg->key1_gpio = c->key1_gpio;
    if (c->key2_gpio > 0) dcfg->key2_gpio = c->key2_gpio;
    // Out-of-range values are left for validation to reject, not truncated
    if (c->swipe_left_action > 0) dcfg->swipe_left_action = c->swipe_left_action <= UINT8_MAX ? (uint8_t)c->swipe_left_action : 0;
    if (c->swipe_right_action > 0) dcfg->swipe_right_action = c->swipe_right_action <= UINT8_MAX ? (uint8_t)c->swipe_right_action : 0;
    if (c->swipe_left_key > 0) dcfg->swipe_left_key = c->swipe_left_key <= UINT8_MAX ? (uint8_t)c->swipe_left_key : 1;
    if (c->swipe_right_key > 0) dcfg->swipe_right_key = c->swipe_right_key <= UINT8_MAX ? (uint8_t)c->swipe_right_key : 1;
    if (c->swipe_up_action > 0) dcfg->swipe_up_action = c->swipe_up_action <= UINT8_MAX ? (uint8_t)c->swipe_up_action : 0;
    if (c->swipe_down_action > 0) dcfg->swipe_down_action = c->swipe_down_action <= UINT8_MAX ? (uint8_t)c->swipe_down_action : 0;
    if (c->swipe_up_key > 0) dcfg->swipe_up_key = c->swipe_up_key <= UINT8_MAX ? (uint8_t)c->swipe_up_key : 1;
    if (c->swipe_down_key > 0) dcfg->swipe_down_key = c->swipe_down_key <= UINT8_MAX ? (uint8_t)c->swipe_down_key : 1;
    // No "keep current" for modifiers: none is a value. An old host that does
    // not know them sends 0 along with plain keys only. Every 8-bit value is
    // a valid HID modifier byte, so a wider one is refused here.
    const uint32_t mods[4] = {c->swipe_up_modifiers, c->swipe_down_modifiers,
                              c->swipe_left_modifiers, c->swipe_right_modifiers};
    for (int i = 0; i < 4; i++) {
        if (mods[i] > UINT8_MAX) {
            if (err && err_len) snprintf(err, err_len, "invalid swipe modifiers 0x%lx", (unsigned long)mods[i]);
            return false;
        }
        dcfg->swipe_mods[i] = (uint8_t)mods[i];
    }
    // A host older than a stored value cannot have chosen what it sent in
    // its place (device_config.h, CONFIG_REVISION_*)
    device_config_keep_newer_than_host(dcfg, &stored, host_revision, swipe_action_revision);

    if (c->has_key3_hid_usage) {
        // Out of range is left for validation to reject
        io->ext.key3_usage = c->key3_hid_usage <= UINT8_MAX ? (uint8_t)c->key3_hid_usage : 1;
    }
    if (c->has_game_keys) {
        io->ext.game_keys = c->game_keys <= UINT8_MAX ? (uint8_t)c->game_keys : 0;
    }
    if (c->has_key1_he) apply_he_settings(&io->he[0], &c->key1_he);
    if (c->has_key2_he) apply_he_settings(&io->he[1], &c->key2_he);
    if (c->has_key3_he) apply_he_settings(&io->he[2], &c->key3_he);
    const he_key_settings_t key3_pair[2] = {io->he[2], io->he[2]};

    return device_config_validate(dcfg, err, err_len) &&
           device_config_validate_he(io->he, err, err_len) &&
           device_config_validate_he(key3_pair, err, err_len) &&
           device_config_validate_ext(&io->ext, err, err_len);
}
