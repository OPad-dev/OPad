#pragma once
#include <stdbool.h>
#include <stdint.h>
bool flash_anim_start(void);
void flash_anim_run(void);
void flash_anim_stop(bool for_restart);
