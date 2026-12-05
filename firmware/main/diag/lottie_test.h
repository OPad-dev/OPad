#pragma once

/**
 * @brief CONFIG_OPAD_LOTTIE_TEST builds only: loop the test animations on the
 * panel with LottieMCU and report how long their frames take (see
 * lottie_test.c). Call after ui_init.
 */
void lottie_test_start(void);
