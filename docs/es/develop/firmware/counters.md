---
title: Subsistema de contadores del firmware
description: Referencia de implementación de los contadores de pulsaciones monótonos, las reglas de validación de la sincronización, el rebase atómico por diferencias y los checkpoints perezosos en NVS.
sidebar:
  order: 7
---

El subsistema de contadores guarda en NVS (`NVS_NS_COUNTERS` / `"opad"`) los recuentos de pulsaciones de por vida de 64 bits de la Key 1, la Key 2 y la Key 3, mientras mantiene en RAM, sin bloqueos y en el núcleo 0, todos los incrementos en vivo ([/firmware/main/counters/counters.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/counters/counters.c), [/firmware/main/counters/counter_sync_rules.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/counters/counter_sync_rules.c)).

## Almacenamiento y estado en RAM (`counters.c`)

- Los totales de pulsaciones en vivo están en contadores de 64 bits que la ISR de teclas incrementa sin bloqueo (`count64_t`, [/firmware/main/input/key_counts.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/key_counts.h)) dentro de [/firmware/main/input/key_event.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/key_event.c) (`s_lifetime_presses[KEY_ID_COUNT]`).
- `counters.c` lleva `s_generation`, `s_last_saved_key1`, `s_last_saved_key2`, `s_last_saved_key3` y `s_nvs_writes`, que se guardan en las claves NVS `"generation"`, `"key1_cnt"`, `"key2_cnt"` y `"key3_cnt"` (esta última solo se escribe si la Key 3 no es cero o ya se había guardado antes).
- Un mutex/semáforo de FreeRTOS, `s_lock`, serializa los checkpoints en NVS y las sincronizaciones con el host en el núcleo 1; las ISR y las tareas de teclas del núcleo 0 nunca toman `s_lock`.

## Validación de la sincronización (`counter_sync_rules.c`)

Los valores de un `CounterSyncRequest` entrante se comprueban con `counters_validate_sync_acceptance` en [/firmware/main/counters/counter_sync_rules.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/counters/counter_sync_rules.c):

```c
bool counters_validate_sync_acceptance(
    uint32_t current_gen, uint64_t current_k1, uint64_t current_k2, uint64_t current_k3,
    uint32_t host_gen, uint64_t host_k1, uint64_t host_k2, const uint64_t *host_k3,
    bool force, char *err_msg, size_t err_msg_len);
```

Salvo que `force` sea verdadero:
1. `host_gen < current_gen` -> rechazada (`"stale generation"`).
2. `host_gen == current_gen` y (`host_k1 < current_k1`, `host_k2 < current_k2`, o un `host_k3` dado con `*host_k3 < current_k3`) -> rechazada (`"non-monotonic"`). `host_k3` es `NULL` cuando la sincronización no toca el recuento de la tecla 3.
3. `host_gen > current_gen` -> aceptada sin condiciones (permite los reinicios autorizados y las restauraciones de copias de seguridad).

`counters_sync_from_host` también rechaza las sincronizaciones cuando `runtime_get_state() != OPAD_STATE_IDLE` (`"not idle"`) o cuando la NVS no se pudo inicializar (`"nvs unavailable"`).

## Rebase atómico por diferencias

Para conservar los toques hechos mientras un mensaje de sincronización está en camino, `counters_sync_from_host` en [/firmware/main/counters/counters.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/counters/counters.c) toma una instantánea antes de validar y aplica solo la diferencia mediante `rebase_lifetime_presses` (y `key_event_add_lifetime_key3(*k3 - current.lifetime_key3)` módulo `2^64`):

```text
delta = target - snapshot
RAM_counter += delta
```

Cualquier pulsación aceptada entre `counters_get(&current)` y `rebase_lifetime_presses` sigue contada.

## Checkpoints perezosos en reposo

`checkpoint_locked` rechaza las escrituras siempre que `runtime_get_state() != OPAD_STATE_IDLE` y no escribe si la generación y los recuentos en RAM coinciden con `s_last_saved_generation` y `s_last_saved_key*` (salvo con `force`). Se comprueba cada `nvs_set_*` y el `nvs_commit`: ante un error los valores `s_last_saved_*` no cambian, así que los contadores siguen pendientes, y se devuelve el error. La tarea de ejecución espera entonces al siguiente periodo sin pulsaciones para reintentarlo (`s_checkpoint_failed_us` en [/firmware/main/runtime/runtime.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/runtime/runtime.c)). En `IDLE`, `runtime_supervisor_task` guarda un checkpoint cuando:

- `counters_checkpoint_due()` ([/firmware/main/counters/counter_sync_rules.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/counters/counter_sync_rules.c)) lo indica: ninguna pulsación en ninguna tecla, Key 3 incluida, durante `COUNTERS_CHECKPOINT_QUIET_US` (30 s) (`counters_keys_quiet()`). No hay checkpoint por tiempo mientras se usan las teclas;
- lo ha pedido una suspensión USB (`counters_request_checkpoint()` desde `usb_event_handler` en [/firmware/main/app_main.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/app_main.c));
- está a punto de ejecutarse un reinicio pedido por el host.

Una sincronización correcta con el host escribe al momento con `checkpoint_locked(true)`; un reinicio desde el host es una sincronización con una generación mayor y `force_restore`. Una sincronización cuya escritura falla responde `success = false` con `"nvs write failed"`. Sin NVS disponible (`CONFIG_OPAD_TEST_FAIL_NVS` lo demuestra), los contadores siguen funcionando solo en RAM.

Cómo decide el escritorio qué recuentos ganan está en [Contadores y propiedad](../../explanation/counters-and-ownership.md).
