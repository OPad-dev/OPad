---
title: Subsistema de diagnóstico del firmware
description: Referencia de implementación del búfer circular de eventos de diagnóstico y de la autoprueba de la placa portadora y del módulo.
sidebar:
  order: 8
---

El subsistema de diagnóstico ofrece un registro de eventos en búfer circular sin reservas de memoria y pruebas eléctricas de las PCB de la placa portadora y del módulo.

## Búfer circular de diagnóstico (`diag.c`)

Implementado en [/firmware/main/diag/diag.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/diag/diag.c):

- Búfer circular fijo `s_entries[DIAG_RING_SIZE]` (`DIAG_RING_SIZE = 64`) de `diag_entry_t` (`timestamp_ms`, `event_id`, `level`, `arg0`, `arg1`), protegido por un spinlock de FreeRTOS (`taskENTER_CRITICAL(&s_mux)`).
- `diag_record(uint16_t event_id, uint8_t level, uint32_t arg0, uint32_t arg1)` no reserva memoria del heap ni formatea cadenas; cuando está lleno, descarta la entrada más antigua e incrementa `s_dropped`.
- `diag_drain(out_entries, max_entries, out_dropped)` saca las entradas en cola y pone a cero `s_dropped` para que la tarea del protocolo las envíe al host en `LogEventBatch`.
- Los IDs de evento son formato de protocolo (solo se añaden), definidos en [/firmware/main/diag/diag.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/diag/diag.h) y formateados para `opadctl logs` en [/desktop/crates/opad-model/src/diag.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-model/src/diag.rs):

| ID | Evento | ID | Evento |
|---|---|---|---|
| 1 | `BOOT` (arg0 = motivo del reinicio) | 13 | `COUNTER_SYNC_REJECTED` |
| 2 | `HID_MOUNTED` | 14 | `LAYOUT_REJECTED` (arg0 = pantalla) |
| 3 | `HID_UNMOUNTED` | 15 | `DEFERRED_WRITE_FLUSHED` |
| 4 | `HID_SUSPENDED` | 16 | `DISPLAY_SLEEP` |
| 5 | `CDC_OPENED` | 17 | `DISPLAY_WAKE` |
| 6 | `CDC_CLOSED` | 18 | `LATENCY_OUTLIER` (arg0 = µs) |
| 7 | `NVS_INIT_FAILED` | 19 | `CDC_WRITE_DROPPED` |
| 8 | `NVS_ERASED` | 20 | `BUFFER_OVERFLOW` |
| 9 | `LCD_INIT_FAILED` | 21 | `UNKNOWN_HOST_MSG` (arg0 = etiqueta del campo) |
| 10 | `DECODE_FAILED` | 22 | `DECODE_BYTES` |
| 11 | `FRAME_TOO_LARGE` (bytes de CDC descartados; arg1 = motivo `DIAG_FRAME_DROP_*`, incluidos parcial obsoleto y CRC incorrecto) | 23 | `MEMORY` |
| 12 | `CONFIG_REJECTED` | 24 | `UI_PERF` |
| | | 25 | `BOOTLOADER_REFUSED` (arg0 = estado de ejecución; un reinicio al modo de descarga pedido fuera de `IDLE`) |

Dos de ellos necesitan más detalle:
  - `DIAG_EVENT_MEMORY = 23`: se registra una vez tras el arranque en [/firmware/main/app_main.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/app_main.c) con `arg0 =` RAM interna libre (bytes) y `arg1 =` mayor bloque interno libre apto para DMA (bytes); se ve en `opadctl logs`.
  - `DIAG_EVENT_UI_PERF = 24`: se registra en las compilaciones con `CONFIG_OPAD_UI_PERF_TEST` desde [/firmware/main/diag/ui_perf_test.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/diag/ui_perf_test.c) al final de cada fase (`DIAG_UI_PERF_IDLE = 0`, `DIAG_UI_PERF_SONG = 1`, `DIAG_UI_PERF_RESULT = 2`) con el número de fotogramas, el tiempo medio de fotograma y el fotograma más largo (en unidades de 0,1 ms).

## Autoprueba de las PCB de la placa portadora y del módulo de entrada (`board_test.c`)

Implementada en [/firmware/main/diag/board_test.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/diag/board_test.c) y lanzada con el mensaje del host `run_board_test` (`opadctl pad test`, o **Troubleshooting** → **Board test** en la GUI). La tarea del protocolo la rechaza fuera de `IDLE` (`"not while a map is played"`) y mientras se ejecuta la detección de pines (`"pin detection is running"`), porque la prueba reconfigura los pines de tecla ([/firmware/main/protocol/host_dispatch.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/protocol/host_dispatch.c), `host_refuse_run_board_test` y `host_on_run_board_test` en [protocol_handlers.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/protocol/protocol_handlers.c)). Pasos:

1. **Prueba de pull de las líneas de tecla (`keypad_line_test`)**: cambia temporalmente cada GPIO de tecla armado entre pull-up y pull-down internos (`LINE_TEST_SETTLE_US = 300` µs) para comprobar si los pull-ups externos de 10 kΩ de un módulo MX mantienen la línea alta frente al pull-down, o si un interruptor está mantenido o cortocircuitado a `GND`.
2. **Lectura del ID del módulo (`board_read_module_id`)**: muestrea las tensiones en abierto y con carga en el pin ADC del ID del módulo (`GPIO 8`) para clasificarlo como `HE_V3`, `MX_V3`, `PROTOTYPE` (un divisor por debajo de 1,35 V: un módulo anterior a V3, del que el pad no lee teclas) o `NONE`.
3. **Prueba del ADS7028 de HE V3 (`he_adc_test_run`, [/firmware/main/diag/he_adc_test.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/diag/he_adc_test.c))**: en `BOARD_MODULE_HE_V3`, reinicia el ADS7028, lee sus registros de estado y muestrea los sensores. Si el muestreador SPI está en marcha, se pausa durante la prueba (`he_backend_run_paused`, soltando antes las teclas); si en cambio en ese módulo están armados los pines de tecla MX, la prueba se omite con `"key input is on: restart the pad"`, porque seleccionar el ADC (CS es GPIO10) pulsaría una tecla.

## Leer un fallo (coredump)

Un pánico escribe un coredump ELF con CRC32 en la partición `coredump` (`0x420000`, 64 KB) antes del reinicio (`CONFIG_ESP_COREDUMP_ENABLE_TO_FLASH`, [/firmware/sdkconfig.defaults](https://github.com/OPad-dev/OPad/blob/main/firmware/sdkconfig.defaults), [/firmware/partitions.csv](https://github.com/OPad-dev/OPad/blob/main/firmware/partitions.csv)), y el siguiente arranque registra `Device boot (reset reason: PANIC [4])` en `opadctl logs`. Ningún comando de `opadctl` lee todavía el volcado; sin botones:

1. `opadctl pad bootloader` (pide al daemon que suelte el puerto) pone el teclado en el bootloader de la ROM por USB.
2. `espflash read-flash --chip esp32s3 -p <puerto> --before no-reset --after no-reset-no-stub --non-interactive 0x420000 0x10000 core.bin`, con el espflash fijado (`make espflash`). `--after watchdog-reset` no hace nada en el S3, así que no lo uses.
3. Desconecta y vuelve a conectar el teclado: arranca de nuevo su aplicación.
4. `esp-coredump` rechaza un ELF de otra compilación (recompilar siempre lo cambia: la hora de compilación). Quita los 24 bytes de cabecera del volcado (`dd bs=1 skip=24 if=core.bin of=core.elf`) y ábrelo con `xtensa-esp32s3-elf-gdb` y un ELF compilado desde el commit exacto que tenía el teclado.

<!-- src: /firmware/sdkconfig.defaults, /firmware/partitions.csv, /desktop/cli/src/flash.rs#bootloader, /desktop/crates/opad-model/src/diag.rs#format_diag_event -->
