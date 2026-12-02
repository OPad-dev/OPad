#ifdef ESP_PLATFORM
#include "esp_attr.h"
#else  // the desktop's UI preview builds this file too
#ifndef EXT_RAM_BSS_ATTR
#define EXT_RAM_BSS_ATTR
#endif
#endif
#include "ui_core.h"
#include "ui_internal.h"
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// PSRAM: the screen's data, nothing on the key path reads it
EXT_RAM_BSS_ATTR static lv_subject_t s_subjects[UI_SRC_COUNT];
EXT_RAM_BSS_ATTR static char s_str_buf[UI_SRC_COUNT][UI_STRING_MAX];
EXT_RAM_BSS_ATTR static char s_str_prev[UI_SRC_COUNT][UI_STRING_MAX];
static bool s_initialized;

lv_subject_t *ui_data_subject(uint8_t source)
{
    return ui_source_info(source) ? &s_subjects[source] : NULL;
}

void ui_data_init(void)
{
    if (s_initialized) {
        return;
    }
    for (int i = 0; i < UI_SRC_COUNT; i++) {
        const ui_source_info_t *info = ui_source_info((uint8_t)i);
        if (!info) {
            continue;
        }
        if (info->type == UI_VALUE_STRING) {
            lv_subject_init_string(&s_subjects[i], s_str_buf[i], s_str_prev[i], UI_STRING_MAX, "");
        } else {
            lv_subject_init_int(&s_subjects[i], UI_VALUE_EMPTY);
        }
    }
    s_initialized = true;
}

void ui_data_set_number(uint8_t source, double value)
{
    const ui_source_info_t *info = ui_source_info(source);
    if (!info || info->type != UI_VALUE_NUMBER || isnan(value)) {
        return;
    }
    double scaled = value * info->scale;
    if (scaled > INT32_MAX) scaled = INT32_MAX;
    if (scaled < INT32_MIN + 1) scaled = INT32_MIN + 1;
    lv_subject_set_int(&s_subjects[source], (int32_t)lround(scaled));
}

void ui_data_set_string(uint8_t source, const char *value)
{
    const ui_source_info_t *info = ui_source_info(source);
    if (!info || info->type != UI_VALUE_STRING) {
        return;
    }
    lv_subject_copy_string(&s_subjects[source], value ? value : "");
}

void ui_data_clear(uint8_t source)
{
    const ui_source_info_t *info = ui_source_info(source);
    if (!info) {
        return;
    }
    if (info->type == UI_VALUE_STRING) {
        lv_subject_copy_string(&s_subjects[source], "");
    } else {
        lv_subject_set_int(&s_subjects[source], UI_VALUE_EMPTY);
    }
}

void ui_data_clear_host_sources(void)
{
    // tosu data plus the current attempt's tap rate, which the daemon derives from it
    for (int i = UI_SRC_MAP_TITLE; i <= UI_SRC_PLAY_K2_PPM_PEAK; i++) {
        ui_data_clear((uint8_t)i);
    }
    ui_data_clear(UI_SRC_PLAY_PPM_SONG);
    ui_data_clear(UI_SRC_PLAY_PPM_SONG_PEAK);
}

void ui_data_clear_daemon_sources(void)
{
    ui_data_clear_host_sources();
    for (int i = UI_SRC_HISTORY_PPM_AVG; i <= UI_SRC_HISTORY_K2_PPM_PEAK; i++) {
        ui_data_clear((uint8_t)i);
    }
    ui_data_clear(UI_SRC_HISTORY_PERIOD);
    ui_data_clear(UI_SRC_HISTORY_PPM_SONG);
    ui_data_clear(UI_SRC_HISTORY_PPM_SONG_PEAK);
}

bool ui_data_is_empty(uint8_t source)
{
    const ui_source_info_t *info = ui_source_info(source);
    if (!info || source == UI_SRC_NONE) {
        return false;
    }
    if (info->type == UI_VALUE_STRING) {
        return lv_subject_get_string(&s_subjects[source])[0] == '\0';
    }
    return lv_subject_get_int(&s_subjects[source]) == UI_VALUE_EMPTY;
}

static size_t format_grouped(char *out, size_t len, long long v)
{
    char digits[24];
    int n = snprintf(digits, sizeof(digits), "%lld", v < 0 ? -v : v);
    size_t pos = 0;
    if (v < 0 && pos + 1 < len) out[pos++] = '-';
    for (int i = 0; i < n && pos + 1 < len; i++) {
        if (i > 0 && (n - i) % 3 == 0 && pos + 1 < len) {
            out[pos++] = ',';
        }
        out[pos++] = digits[i];
    }
    out[pos] = '\0';
    return pos;
}

bool ui_source_is_tap_rate(uint8_t source)
{
    return (source >= UI_SRC_PLAY_PPM && source <= UI_SRC_PLAY_K2_PPM_PEAK) ||
           (source >= UI_SRC_HISTORY_PPM_AVG && source <= UI_SRC_HISTORY_K2_PPM_PEAK) ||
           (source >= UI_SRC_PLAY_PPM_SONG && source <= UI_SRC_HISTORY_PPM_SONG_PEAK);
}

void ui_data_format(uint8_t source, uint8_t decimals, uint8_t flags, char *out, size_t len)
{
    const ui_source_info_t *info = ui_source_info(source);
    if (!info || len == 0) {
        if (len) out[0] = '\0';
        return;
    }
    if (info->type == UI_VALUE_STRING) {
        lv_strlcpy(out, lv_subject_get_string(&s_subjects[source]), len);
        return;
    }

    int32_t raw = lv_subject_get_int(&s_subjects[source]);
    if (raw == UI_VALUE_EMPTY) {
        lv_strlcpy(out, "-", len);
        return;
    }
    double real = (double)raw / info->scale;
    if ((flags & UI_FLAG_PER_SECOND) && ui_source_is_tap_rate(source)) {
        // KPM as KPS, one decimal by default: 3.4 and 3.9 are not both "4"
        int dec = decimals == UI_DECIMALS_DEFAULT ? 1 : decimals;
        snprintf(out, len, "%.*f", dec > 4 ? 4 : dec, real / 60.0);
        return;
    }
    int dec = decimals == UI_DECIMALS_DEFAULT ? info->default_decimals : decimals;
    if (dec > 4) dec = 4;

    switch (info->format) {
    case UI_FMT_GROUPED:
        format_grouped(out, len, llround(real));
        break;
    case UI_FMT_FIXED:
        snprintf(out, len, "%.*f", dec, real);
        break;
    case UI_FMT_PERCENT:
        snprintf(out, len, "%.*f", dec, real * 100.0);
        break;
    case UI_FMT_DURATION: {
        long long total_s = llabs(llround(real)) / 1000;
        long long h = total_s / 3600, m = (total_s / 60) % 60, s = total_s % 60;
        if (h > 0) {
            snprintf(out, len, "%s%lld:%02lld:%02lld", raw < 0 ? "-" : "", h, m, s);
        } else {
            snprintf(out, len, "%s%lld:%02lld", raw < 0 ? "-" : "", (long long)(total_s / 60), s);
        }
        break;
    }
    case UI_FMT_INT:
    case UI_FMT_TEXT:
    default:
        snprintf(out, len, "%lld", (long long)llround(real));
        break;
    }
}
