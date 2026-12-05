#pragma once

/**
 * @brief CONFIG_OPAD_GIF_TEST builds only: loop the first GIF of the "user"
 * asset pack on the panel with AnimatedGIF and report how long its frames
 * take (see gif_test.c). Call once the UI is up. Does nothing in other builds.
 */
void gif_test_start(void);
