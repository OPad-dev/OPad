// The UI core's LVGL-free part: the data source table and layout
// validation. The firmware and the desktop's UI preview (both its LVGL build
// and its stub) compile this same file, so none of them keeps a copy.
#include "ui_core.h"
#include <stdio.h>
#include <string.h>

#define S(nm, fmt, scale, dec) { nm, UI_VALUE_STRING, fmt, scale, dec }
#define N(nm, fmt, scale, dec) { nm, UI_VALUE_NUMBER, fmt, scale, dec }

static const ui_source_info_t s_sources[UI_SRC_COUNT] = {
    [UI_SRC_NONE]                = S("none", UI_FMT_TEXT, 1, 0),

    [UI_SRC_MAP_TITLE]           = S("map.title", UI_FMT_TEXT, 1, 0),
    [UI_SRC_MAP_ARTIST]          = S("map.artist", UI_FMT_TEXT, 1, 0),
    [UI_SRC_MAP_MAPPER]          = S("map.mapper", UI_FMT_TEXT, 1, 0),
    [UI_SRC_MAP_DIFFICULTY]      = S("map.difficulty", UI_FMT_TEXT, 1, 0),
    [UI_SRC_MAP_STATUS]          = S("map.status", UI_FMT_TEXT, 1, 0),
    [UI_SRC_MAP_STARS]           = N("map.stars", UI_FMT_FIXED, 100, 2),
    [UI_SRC_MAP_STARS_LIVE]      = N("map.stars_live", UI_FMT_FIXED, 100, 2),
    [UI_SRC_MAP_AR]              = N("map.ar", UI_FMT_FIXED, 100, 1),
    [UI_SRC_MAP_CS]              = N("map.cs", UI_FMT_FIXED, 100, 1),
    [UI_SRC_MAP_OD]              = N("map.od", UI_FMT_FIXED, 100, 1),
    [UI_SRC_MAP_HP]              = N("map.hp", UI_FMT_FIXED, 100, 1),
    [UI_SRC_MAP_BPM]             = N("map.bpm", UI_FMT_INT, 1, 0),
    [UI_SRC_MAP_OBJECTS]         = N("map.objects", UI_FMT_GROUPED, 1, 0),
    [UI_SRC_MAP_MAX_COMBO]       = N("map.max_combo", UI_FMT_GROUPED, 1, 0),
    [UI_SRC_MAP_LENGTH]          = N("map.length", UI_FMT_DURATION, 1, 0),
    [UI_SRC_MAP_TIME_ELAPSED]    = N("map.time_elapsed", UI_FMT_DURATION, 1, 0),
    [UI_SRC_MAP_TIME_REMAINING]  = N("map.time_remaining", UI_FMT_DURATION, 1, 0),
    [UI_SRC_MAP_PROGRESS]        = N("map.progress", UI_FMT_PERCENT, 1000, 0),
    [UI_SRC_MAP_KIAI]            = N("map.kiai", UI_FMT_INT, 1, 0),

    [UI_SRC_PLAY_PP]             = N("play.pp", UI_FMT_FIXED, 100, 0),
    [UI_SRC_PLAY_PP_FC]          = N("play.pp_fc", UI_FMT_FIXED, 100, 0),
    [UI_SRC_PLAY_PP_MAX]         = N("play.pp_max", UI_FMT_FIXED, 100, 0),
    [UI_SRC_PLAY_ACCURACY]       = N("play.accuracy", UI_FMT_FIXED, 100, 2),
    [UI_SRC_PLAY_SCORE]          = N("play.score", UI_FMT_GROUPED, 1, 0),
    [UI_SRC_PLAY_COMBO]          = N("play.combo", UI_FMT_GROUPED, 1, 0),
    [UI_SRC_PLAY_MAX_COMBO]      = N("play.max_combo", UI_FMT_GROUPED, 1, 0),
    [UI_SRC_PLAY_GRADE]          = S("play.grade", UI_FMT_TEXT, 1, 0),
    [UI_SRC_PLAY_HITS_300]       = N("play.hits_300", UI_FMT_GROUPED, 1, 0),
    [UI_SRC_PLAY_HITS_100]       = N("play.hits_100", UI_FMT_GROUPED, 1, 0),
    [UI_SRC_PLAY_HITS_50]        = N("play.hits_50", UI_FMT_GROUPED, 1, 0),
    [UI_SRC_PLAY_HITS_MISS]      = N("play.hits_miss", UI_FMT_GROUPED, 1, 0),
    [UI_SRC_PLAY_SLIDER_BREAKS]  = N("play.slider_breaks", UI_FMT_GROUPED, 1, 0),
    [UI_SRC_PLAY_UR]             = N("play.ur", UI_FMT_FIXED, 100, 1),
    [UI_SRC_PLAY_HEALTH]         = N("play.health", UI_FMT_PERCENT, 1000, 0),
    [UI_SRC_PLAY_MODS]           = S("play.mods", UI_FMT_TEXT, 1, 0),
    [UI_SRC_PLAY_PLAYER]         = S("play.player", UI_FMT_TEXT, 1, 0),
    [UI_SRC_PLAY_FAILED]         = N("play.failed", UI_FMT_INT, 1, 0),

    [UI_SRC_PROFILE_NAME]        = S("profile.name", UI_FMT_TEXT, 1, 0),
    [UI_SRC_PROFILE_RANK]        = N("profile.rank", UI_FMT_GROUPED, 1, 0),
    [UI_SRC_PROFILE_PP]          = N("profile.pp", UI_FMT_FIXED, 100, 0),
    [UI_SRC_PROFILE_ACCURACY]    = N("profile.accuracy", UI_FMT_FIXED, 100, 2),
    [UI_SRC_PROFILE_PLAYCOUNT]   = N("profile.playcount", UI_FMT_GROUPED, 1, 0),
    [UI_SRC_PROFILE_LEVEL]       = N("profile.level", UI_FMT_FIXED, 100, 0),
    [UI_SRC_PROFILE_COUNTRY]     = S("profile.country", UI_FMT_TEXT, 1, 0),
    [UI_SRC_SESSION_PLAYTIME]    = N("session.playtime", UI_FMT_DURATION, 1, 0),
    [UI_SRC_SESSION_PLAYCOUNT]   = N("session.playcount", UI_FMT_GROUPED, 1, 0),
    [UI_SRC_GAME_STATE]          = S("game.state", UI_FMT_TEXT, 1, 0),

    [UI_SRC_PLAY_PPM]            = N("play.ppm", UI_FMT_INT, 1, 0),
    [UI_SRC_PLAY_PPM_AVG]        = N("play.ppm_avg", UI_FMT_INT, 1, 0),
    [UI_SRC_PLAY_PPM_PEAK]       = N("play.ppm_peak", UI_FMT_INT, 1, 0),
    [UI_SRC_PLAY_K1_PPM]         = N("play.k1_ppm", UI_FMT_INT, 1, 0),
    [UI_SRC_PLAY_K1_PPM_AVG]     = N("play.k1_ppm_avg", UI_FMT_INT, 1, 0),
    [UI_SRC_PLAY_K1_PPM_PEAK]    = N("play.k1_ppm_peak", UI_FMT_INT, 1, 0),
    [UI_SRC_PLAY_K2_PPM]         = N("play.k2_ppm", UI_FMT_INT, 1, 0),
    [UI_SRC_PLAY_K2_PPM_AVG]     = N("play.k2_ppm_avg", UI_FMT_INT, 1, 0),
    [UI_SRC_PLAY_K2_PPM_PEAK]    = N("play.k2_ppm_peak", UI_FMT_INT, 1, 0),

    [UI_SRC_PAD_K1_MAP]          = N("pad.k1_map", UI_FMT_GROUPED, 1, 0),
    [UI_SRC_PAD_K2_MAP]          = N("pad.k2_map", UI_FMT_GROUPED, 1, 0),
    [UI_SRC_PAD_TOTAL_MAP]       = N("pad.total_map", UI_FMT_GROUPED, 1, 0),
    [UI_SRC_PAD_K1_LIFETIME]     = N("pad.k1_lifetime", UI_FMT_GROUPED, 1, 0),
    [UI_SRC_PAD_K2_LIFETIME]     = N("pad.k2_lifetime", UI_FMT_GROUPED, 1, 0),
    [UI_SRC_PAD_TOTAL_LIFETIME]  = N("pad.total_lifetime", UI_FMT_GROUPED, 1, 0),
    [UI_SRC_PAD_KPS]             = N("pad.kps", UI_FMT_INT, 1, 0),
    [UI_SRC_PAD_K1_LABEL]        = S("pad.k1_label", UI_FMT_TEXT, 1, 0),
    [UI_SRC_PAD_K2_LABEL]        = S("pad.k2_label", UI_FMT_TEXT, 1, 0),
    [UI_SRC_PAD_CLOCK]           = S("pad.clock", UI_FMT_TEXT, 1, 0),
    [UI_SRC_PAD_DATE]            = S("pad.date", UI_FMT_TEXT, 1, 0),
    [UI_SRC_PAD_UPTIME]          = N("pad.uptime", UI_FMT_DURATION, 1, 0),
    [UI_SRC_PAD_K1_DOWN]         = N("pad.k1_down", UI_FMT_INT, 1, 0),
    [UI_SRC_PAD_K2_DOWN]         = N("pad.k2_down", UI_FMT_INT, 1, 0),

    [UI_SRC_HISTORY_PPM_AVG]     = N("history.ppm_avg", UI_FMT_INT, 1, 0),
    [UI_SRC_HISTORY_PPM_PEAK]    = N("history.ppm_peak", UI_FMT_INT, 1, 0),
    [UI_SRC_HISTORY_K1_PPM_AVG]  = N("history.k1_ppm_avg", UI_FMT_INT, 1, 0),
    [UI_SRC_HISTORY_K1_PPM_PEAK] = N("history.k1_ppm_peak", UI_FMT_INT, 1, 0),
    [UI_SRC_HISTORY_K2_PPM_AVG]  = N("history.k2_ppm_avg", UI_FMT_INT, 1, 0),
    [UI_SRC_HISTORY_K2_PPM_PEAK] = N("history.k2_ppm_peak", UI_FMT_INT, 1, 0),

    [UI_SRC_STATUS_PC]           = N("status.pc", UI_FMT_INT, 1, 0),
    [UI_SRC_STATUS_TOSU]         = N("status.tosu", UI_FMT_INT, 1, 0),
    [UI_SRC_STATUS_OSU]          = N("status.osu", UI_FMT_INT, 1, 0),

    [UI_SRC_HISTORY_PERIOD]      = S("history.period", UI_FMT_TEXT, 1, 0),
    [UI_SRC_PLAY_PPM_SONG]       = N("play.ppm_song", UI_FMT_INT, 1, 0),
    [UI_SRC_HISTORY_PPM_SONG]    = N("history.ppm_song", UI_FMT_INT, 1, 0),
    [UI_SRC_PLAY_PPM_SONG_PEAK]  = N("play.ppm_song_peak", UI_FMT_INT, 1, 0),
    [UI_SRC_HISTORY_PPM_SONG_PEAK] = N("history.ppm_song_peak", UI_FMT_INT, 1, 0),
};

#undef S
#undef N

const ui_source_info_t *ui_source_info(uint8_t source)
{
    if (source >= UI_SRC_COUNT || s_sources[source].name == NULL) {
        return NULL;
    }
    return &s_sources[source];
}

bool ui_layout_validate(const ui_layout_t *layout, char *err, size_t err_len)
{
    #define FAIL(...) do { if (err && err_len) snprintf(err, err_len, __VA_ARGS__); return false; } while (0)
    if (!layout) FAIL("no layout");
    if (layout->count > UI_MAX_WIDGETS) FAIL("too many widgets (%u > %d)", layout->count, UI_MAX_WIDGETS);
    for (int i = 0; i < layout->count; i++) {
        const ui_widget_t *w = &layout->widgets[i];
        if (w->kind >= UI_WIDGET_KIND_COUNT) FAIL("widget %d: unknown kind %u", i, w->kind);
        if (w->font >= UI_FONT_COUNT) FAIL("widget %d: unknown font %u", i, w->font);
        if (w->align > UI_ALIGN_RIGHT) FAIL("widget %d: unknown align %u", i, w->align);
        if (!ui_source_info(w->source)) FAIL("widget %d: unknown source %u", i, w->source);
        if (w->w <= 0 || w->h <= 0 || w->w > 2 * UI_SCREEN_W || w->h > 2 * UI_SCREEN_H) {
            FAIL("widget %d: bad size %dx%d", i, w->w, w->h);
        }
        if (w->x < -UI_SCREEN_W || w->x > 2 * UI_SCREEN_W || w->y < -UI_SCREEN_H || w->y > 2 * UI_SCREEN_H) {
            FAIL("widget %d: position out of range", i);
        }
        if (memchr(w->label, '\0', UI_LABEL_MAX) == NULL || memchr(w->suffix, '\0', UI_SUFFIX_MAX) == NULL) {
            FAIL("widget %d: unterminated text", i);
        }
    }
    return true;
    #undef FAIL
}
