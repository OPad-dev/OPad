#pragma once

#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * @brief Initialize easter egg resources (allocate PSRAM memory pool for LVGL GIF decoding).
 */
void easter_egg_init(void);

/**
 * @brief Play the "67" easter egg: the GIF in easter_egg_gif.h (scripts/embed_easter_egg.py).
 * Without one it does nothing, and easter_egg_is_active() stays false.
 * Must be called with LVGL lock held (e.g. inside pad_timer_cb or under lvgl_port_lock).
 */
void easter_egg_trigger(void);

/**
 * @brief Remove the easter egg at once if it is playing (a map started).
 * LVGL lock held, like easter_egg_trigger.
 */
void easter_egg_stop(void);

/** Whether the easter egg is on screen right now. */
bool easter_egg_is_active(void);

#ifdef __cplusplus
}
#endif
