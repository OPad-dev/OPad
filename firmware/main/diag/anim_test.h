#pragma once

/**
 * @brief CONFIG_OPAD_ANIM_TEST builds only: loop the GIF and OPAN animations
 * of the "user" asset pack on the panel and report how long their frames
 * take (see anim_test.c). Call once the UI is up. Does nothing in other
 * builds.
 */
void anim_test_start(void);
