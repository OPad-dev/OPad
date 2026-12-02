#pragma once
#include "FreeRTOS.h"
typedef pthread_mutex_t StaticSemaphore_t;
typedef pthread_mutex_t *SemaphoreHandle_t;
static inline SemaphoreHandle_t xSemaphoreCreateRecursiveMutexStatic(StaticSemaphore_t *buf)
{
    pthread_mutexattr_t attr;
    pthread_mutexattr_init(&attr);
    pthread_mutexattr_settype(&attr, PTHREAD_MUTEX_RECURSIVE);
    pthread_mutex_init(buf, &attr);
    return buf;
}
static inline BaseType_t xSemaphoreTakeRecursive(SemaphoreHandle_t m, TickType_t ticks)
{
    return ticks == 0 ? pthread_mutex_trylock(m) == 0 : pthread_mutex_lock(m) == 0;
}
static inline BaseType_t xSemaphoreGiveRecursive(SemaphoreHandle_t m)
{
    return pthread_mutex_unlock(m) == 0;
}
