---
title: Subsistema de UI del firmware
description: Referencia de implementación del driver de pantalla ST7789 por SPI2, la integración de LVGL 9.5 en el núcleo 1, la colocación en memoria, el temporizador del pad de 20 ms, el motor de layouts portable ui/core, el almacenamiento diferido de layouts y la superposición de calibración Hall Effect.
sidebar:
  order: 5
---

La UI dibuja los layouts personalizables de 320×240 de Idle y Playing, las animaciones de resultado, la respuesta visual de los deslizamientos y la superposición de calibración Hall Effect en la LCD IPS ST7789 de 2,0" de Waveshare. Se ejecuta entera en el **núcleo 1** con LVGL **9.5.0** y `esp_lvgl_port` **2.9.0** ([/firmware/dependencies.lock](https://github.com/OPad-dev/OPad/blob/main/firmware/dependencies.lock)). La ruta del teclado solo la toca mediante `ui_notify_activity()`, un único store atómico de una marca de tiempo ([/firmware/main/ui/ui.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/ui/ui.h)).

La pantalla es opcional: si `ui_init()` falla, el pad registra `DIAG_EVENT_LCD_INIT_FAILED` y sigue funcionando como teclado sin pantalla (`CONFIG_OPAD_TEST_FAIL_LCD` lo demuestra).

## Archivos

| Archivo | Función |
|---|---|
| [/firmware/main/ui/ui_port.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/ui/ui_port.c) | `ui_init()`, configuración del port de LVGL, cambio de pantalla, `pad_timer_cb`, suspensión de la pantalla, la API pública `ui_*` que usa la tarea del protocolo |
| [/firmware/main/ui/ui_store.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/ui/ui_store.c) | Persistencia de layouts en NVS, diferida fuera de `IDLE` |
| [/firmware/main/ui/he_cal_ui.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/ui/he_cal_ui.c) | Pantalla de bloqueo HE y superposición del flujo de calibración |
| [/firmware/main/ui/easter_egg.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/ui/easter_egg.c) | El GIF del "67" (`FREAKY67`, o un mapa que acaba con un PP terminado en 67) |
| [/firmware/main/ui/flash_anim.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/ui/flash_anim.c) | La animación `updating` antes del reinicio al bootloader de la ROM |
| [/firmware/main/assets/asset_pack.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/assets/asset_pack.c) | Lee los paquetes de recursos de las particiones `assets` y `user` |
| [/firmware/main/ui/core/](https://github.com/OPad-dev/OPad/tree/main/firmware/main/ui/core) | Motor portable: modelo de layout (`ui_core.h`), la tabla de fuentes y la validación de layouts sin LVGL (`ui_model.c`), subjects de datos (`ui_data.c`), constructor de pantallas (`ui_screen.c`), animaciones de resultado (`ui_anim.c`), layouts y paleta por defecto (`ui_defaults.c`), IDs de protocolo (`ui_ids.h`). Solo depende de LVGL, así que `opad-ui-preview` compila el mismo código para el Screen Designer del escritorio ([crates](../desktop/crates.md#7-opad-ui-preview)) |
| [/firmware/boards/waveshare_esp32s3_touch_lcd_2/board_display.c](https://github.com/OPad-dev/OPad/blob/main/firmware/boards/waveshare_esp32s3_touch_lcd_2/board_display.c) | Arranque del panel ST7789, suspensión/despertar, brillo |

Los valores de `ui_ids.h` son formato de protocolo compartido con `protocol/opad.proto` y el escritorio: solo se añaden, nunca se renumeran. Las fuentes de datos que puede enlazar un layout están en [Personalizar el layout de la pantalla](../../guides/customize-screen-layout.md).

## Hardware de la pantalla (`board_display.c`)

- **Panel**: ST7789, 320×240 RGB565, `LCD_RGB_ENDIAN_RGB`, inversión de color activada; horizontal mediante `swap_xy` y `mirror_x` en el panel, reflejado en `.rotation` en la configuración de pantalla de LVGL. `.swap_bytes = true` da el RGB565 big-endian que quiere el panel.
- **Bus**: `SPI2_HOST`, DMA (`buff_dma`), `BOARD_LCD_PIXEL_CLOCK_HZ = 80 MHz`: un fotograma completo en ~15 ms en lugar de ~31 ms. Está por encima del reloj de escritura nominal de 62,5 MHz del ST7789; se comprobó en un pad sin artefactos ([/firmware/boards/waveshare_esp32s3_touch_lcd_2/board_pins.h](https://github.com/OPad-dev/OPad/blob/main/firmware/boards/waveshare_esp32s3_touch_lcd_2/board_pins.h)).
- **Afinidad de interrupciones**: la interrupción SPI del IO del panel se reserva en el núcleo 1 (`isr_cpu_id = ESP_INTR_CPU_AFFINITY_1`), así que las transferencias a la LCD nunca interrumpen al núcleo 0.
- **Pines**: SCLK GPIO39, MOSI GPIO38, DC GPIO42, CS GPIO45, sin línea de reset, retroiluminación GPIO1 por PWM de LEDC (`board_backlight_init`, `board_backlight_set`).

## Port de LVGL y bucle de renderizado (`ui_port.c`)

- **Tarea del port**: `lvgl_port_init()` con `task_affinity = 1`, `task_priority = 2`, `task_max_sleep_ms = 500`. El temporizador de tick de `esp_lvgl_port` vive en el núcleo 0, así que `ui_init()` lo detiene (`lvgl_port_stop()`) y fija `lv_tick_set_cb(ui_tick_ms)`: LVGL lee `esp_timer` directamente.
- **Búferes de dibujo**: dos (`double_buffer`) de `UI_SCREEN_W × UI_DRAW_BUF_LINES` = 320×40 píxeles, 25,6 KB cada uno, en RAM interna DMA. Con 20 líneas se ahorraban 25,6 KB, pero la animación de resultado se dibujaba un tercio más lenta.
- **Refresco**: `CONFIG_LV_DEF_REFR_PERIOD = 33` limita los redibujados a 30 fps; los valores cambian como mucho 10 veces por segundo y a 60 fps no se veía ninguna diferencia ([/firmware/sdkconfig.defaults](https://github.com/OPad-dev/OPad/blob/main/firmware/sdkconfig.defaults)).
- **`pad_timer_cb`** (`PAD_TIMER_PERIOD_MS = 20`, en la tarea de LVGL):
  - carga `UI_SCREEN_PLAYING` mientras `runtime_get_state() == OPAD_STATE_PLAYING` y, si no, `UI_SCREEN_IDLE`; fuerza Idle mientras el pad HE está bloqueado o calibrando; detiene una animación de resultado y el easter egg cuando empieza un mapa;
  - lanza el easter egg cuando un mapa acaba con un PP terminado en 67. Solo se reproduce una cosa encima cada vez: el easter egg sustituye a una animación de resultado, y no empieza ninguna mientras dura;
  - `update_sleep()`: tras `sleep_s` sin actividad (por defecto 600 s), desactiva la invalidación y suspende el panel; la actividad lo despierta y restaura el brillo;
  - mientras está despierta, `update_pad_sources()`: cuentas de por vida y por mapa de las dos tarjetas de teclas de juego (`game_keys_slots`), un destello de tecla mantenido 80 ms para que se vea un toque, totales, KPS móviles de 1 s, estado de PC/tosu (borra los valores que vienen del daemon cuando se cierra el puerto), tiempo encendido, y hora/fecha una vez por minuto cuando el host ya ha fijado la hora.
- **API del lado del protocolo**: `ui_set_layout()`, `ui_play_animation()` (ignorada durante un mapa), `ui_trigger_easter_egg()` (`FREAKY67`, `PlayAnimation` con id 127; solo en Idle) toman el bloqueo de LVGL desde la tarea del protocolo; `ui_lock()` / `ui_unlock()` agrupan varias actualizaciones y devuelven false sin pantalla.

## Colocación en memoria

- **Pool de LVGL**: `CONFIG_LV_MEM_SIZE_KILOBYTES = 160`, reservado en PSRAM al arrancar cuando `CONFIG_OPAD_LVGL_PSRAM = y` (por defecto) mediante `LV_MEM_POOL_ALLOC` ([/firmware/main/ui/lvgl_psram_pool.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/ui/lvgl_psram_pool.h)). Con el pool en RAM interna, a un pad HE V3 le quedaba muy poca RAM DMA para los búferes de dibujo y arrancaba con la pantalla en blanco. `easter_egg_init()` añade otro pool de 512 KB en PSRAM para el GIF.
- **Búferes estáticos en PSRAM** (`EXT_RAM_BSS_ATTR`, `CONFIG_SPIRAM_ALLOW_BSS_SEG_EXTERNAL_MEMORY`): `s_layouts` (`ui_port.c`), `s_pending_layouts` (`ui_store.c`), `s_subjects` / `s_str_buf` / `s_str_prev` (`ui_data.c`, tras `#ifdef ESP_PLATFORM` para que la vista previa de escritorio compile sin `esp_attr.h`).
- **Cachés**: 32 KB de instrucciones y 64 KB de datos con líneas de 64 B reducen a la mitad el tiempo de fotograma del código y las fuentes en flash y del pool en PSRAM (pantalla de partida de 29 → 14,5 ms por fotograma, según el comentario de `sdkconfig.defaults`).

## Layouts y persistencia diferida (`ui_store.c`)

- Dos pantallas, `UI_SCREEN_IDLE` y `UI_SCREEN_PLAYING`, cada una con hasta `UI_MAX_WIDGETS = 32` widgets ([/firmware/main/ui/core/ui_core.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/ui/core/ui_core.h)). Al arrancar, `ui_store_load()` lee cada una y recurre a `ui_default_layout()` si falta.
- Se guardan en `NVS_NS_UI` (`opad_ui`) bajo `layout0` / `layout1`, envueltas en `layout_blob_t` (`LAYOUT_BLOB_VERSION = 1`, con el tamaño comprobado frente a `ui_layout_t`).
- **Nada de escrituras en flash fuera de `IDLE`**: `ui_store_save()` y `ui_store_erase()` solo fijan `s_pending_layouts`, `s_dirty_save_mask` y `s_dirty_erase_mask` mientras `runtime_get_state() != OPAD_STATE_IDLE`; `ui_store_flush_dirty()` (que llama la tarea de ejecución) las confirma en `IDLE` y reintenta una escritura fallida tras `FLUSH_RETRY_US = 10 s`.

## Superposición de calibración Hall Effect (`he_cal_ui.c`)

Se construye sobre `lv_layer_top()` con su propio temporizador de LVGL de 20 ms, y solo cuando `he_backend_running()` (los pads MX no tienen temporizador de calibración). El temporizador solo dibuja una instantánea del flujo de `he_cal_engine.c`: una tarea en el núcleo 1 (con prioridad por encima de LVGL) que `app_main` arranca en todo pad HE, tenga pantalla o no, y que cada 20 ms vacía las muestras de los frames, ejecuta la captura, guarda una calibración terminada e informa a la app. Así un pad cuya pantalla o LVGL fallaron al arrancar sigue calibrándose desde la app, y ninguna escritura en NVS ni la barrera de inicio corren con el bloqueo de LVGL tomado. <!-- src: /firmware/main/ui/he_cal_engine.c, /firmware/main/ui/he_cal_ui.c#he_cal_ui_timer_cb --> Implementa la decisión D7 de [/docs/specs/v2-hall-effect-decisions.md](../../../specs/v2-hall-effect-decisions.md); el flujo de usuario está en [Calibrar Hall Effect](../../guides/calibrate-hall-effect.md).

| Pantalla | Se muestra cuando | Texto |
|---|---|---|
| `HE_LOCK_SCREEN_WAIT_FOR_APP` | Bloqueado, primeros 5 s tras arrancar (`BOOT_APP_WAIT_US`) | **Keys not calibrated** / "Looking for the OPad app..." |
| `HE_LOCK_SCREEN_USE_APP` | Bloqueado, hay conectada una app capaz de calibrar | "Calibrate in the OPad app" / "on your PC"; sin botón |
| `HE_LOCK_SCREEN_NO_APP_BUTTON` | Bloqueado, sin una app capaz | "For the best setup, get the app:" `https://opad.dev/download` (`OPAD_DOWNLOAD_URL`) y un botón **Calibrate here** |
| Reposo | Calibración iniciada | **Calibrating** / "Take your fingers off both keys" (todas las teclas en V3) |
| Tecla *n* | Cada tecla por turno | **Key *n*** / "Press key *n* all the way, 5 times", cinco casillas de progreso |
| Éxito | Todas las teclas capturadas y guardadas | **Done!** / "Your keys are ready", verde, 1 s |
| Fallo | Error de captura, error al guardar o la app se ha desconectado | **Calibration failed** con el motivo, rojo, 2 s; un botón **Try again** solo en un pad bloqueado sin app |

El botón usa `he_cal_button.c` (bajada y subida dentro de él, desplazamiento de menos de 30 px), así que un deslizamiento que lo cruce no hace nada. El bloqueo se levanta en cuanto se guarda la nueva calibración; sin reiniciar.

## Paquetes de recursos y animación de flasheo (`asset_pack.c`, `flash_anim.c`)

Las particiones `assets` (de OPad, 5 MB) y `user` (del dueño, 6,8 MB) guardan cada una un paquete de recursos: una cabecera de 64 bytes con un CRC32 del resto (para las herramientas: el teclado solo comprueba la cabecera, la tabla y los límites de cada entrada, así que un paquete cortado puede mostrar frames rotos pero nunca se lee fuera de su partición), una tabla de entradas de 64 bytes (nombre, GIF o MJPEG, tamaño, número de frames, tiempo por frame) y sus datos. `scripts/build_asset_pack.py` escribe el paquete y comprueba cada recurso antes en el PC: un MJPEG tiene que ser JPEG baseline (SOF0), que JPEGDEC decodifica (4:2:0 o 4:4:4). `opadctl flash --full` escribe `opad-assets.bin` y `opad-user.bin` cuando están junto a la imagen de la aplicación. <!-- src: /firmware/main/assets/asset_pack.h, /scripts/build_asset_pack.py, /desktop/cli/src/flash.rs#resolve_flash_set -->

`asset_pack_open()` mapea el paquete con `esp_partition_mmap()` y lo lee a través de la caché de la flash, nunca con `esp_flash_read()`, que apaga la caché en los dos núcleos y frenaría las teclas. Un paquete que falta, borrado o ilegible cuenta como ausente, y todo lo que lo usa sigue sin él. <!-- src: /firmware/main/assets/asset_pack.c -->

El MJPEG llamado `updating` se dibuja directamente en el panel, sin LVGL (`flash_anim.c`). JPEGDEC (`firmware/components/jpegdec`, incluido en el repositorio para que su código SIMD del ESP32-S3 esté activo: 23–27 ms por frame en el teclado, frente a 54–59 ms con TJpgDec antes) decodifica un frame entero en un búfer de 150 KB en PSRAM, que después sale en franjas de 40 columnas a través de un búfer DMA en RAM interna, unos 19 ms por frame. El pin TE del panel no está conectado, y aun así los frames no se cortan: el panel refresca sus 320 columnas de izquierda a derecha, unos 16,3 ms por refresco, y `board_display_read_scanline()` lee la línea por la que va (`RDSCANL` del ST7789, que contesta por la línea de datos, GPIO38, mientras los pines SPI se mueven a mano durante unos 160 µs; cada lectura devuelve la línea de la lectura anterior, así que lee dos veces). Un frame empieza cuando el refresco va por las líneas 60–130: por delante de las franjas y más rápido, así que un refresco muestra el frame viejo entero y el siguiente el nuevo entero. Un vídeo a cámara lenta del panel no mostró cortes así, y sí con las franjas de derecha a izquierda o por filas. Donde la línea no se puede leer, los frames salen por filas y pueden cortarse. Se reproduce en tres sitios: <!-- src: /firmware/main/ui/flash_anim.c, /firmware/boards/waveshare_esp32s3_touch_lcd_2/board_display.c#board_display_read_scanline, /firmware/components/jpegdec/README.md -->

- **Actualización por USB** (`OtaBegin`, `ota/ota_usb.c`): su primer frame sale enseguida, y después se repite desde una tarea propia mientras se escribe la imagen, con la invalidación de LVGL apagada: dos vueltas (`LOOP_ROUNDS`), y luego se queda el último frame. Cuando la imagen está verificada la retroiluminación queda fijada (`board_backlight_hold_on()`: la retención de GPIO1 sobrevive a `esp_restart()`), una marca en memoria RTC lo indica, y la tarea runtime guarda el estado del teclado y lo reinicia. Si la transferencia falla, la pantalla vuelve a LVGL. <!-- src: /firmware/main/ota/ota_usb.c, /firmware/main/runtime/runtime.c#runtime_request_restart_then -->
- **Cada arranque** (`flash_anim_boot()`, desde `ui_init()`): el clip llamado `boot` se reproduce una vez desde una tarea en el núcleo 1 mientras la interfaz se construye detrás, con la invalidación de LVGL apagada hasta que el clip termina. Las teclas y el USB ya funcionan antes de que empiece. Un panel recién reseteado se pinta antes de negro. Tras una actualización por USB (`flash_anim_resuming()`), `board_display_init()` se salta el reset por software del panel, así que el panel, cuyo pin de reset no está conectado, conserva el último frame de la actualización hasta que empieza el clip de boot; aun así devuelve FRCTRL2 a ~60 Hz, porque una build de prueba que lo dejó a ~119 Hz puso el panel gris con líneas. Sin clip `boot` LVGL dibuja enseguida. <!-- src: /firmware/main/ui/flash_anim.c#flash_anim_boot, /firmware/main/ui/ui_port.c#ui_init, /firmware/boards/waveshare_esp32s3_touch_lcd_2/board_display.c -->
- **Flasheo por el bootloader de la ROM** (`reboot_to_rom_download()`, anfitriones sin actualización por USB): 1,2 s (`FLASH_ANIM_MS`), y después el último frame se queda con la retroiluminación fijada mientras la ROM escribe; el anfitrión espera 3 s al bootloader antes de su siguiente intento. El reset RTC del final de ese flasheo libera la retención, así que no continúa nada. <!-- src: /firmware/main/usb/usb_cdc.c#reboot_to_rom_download, /desktop/crates/opad-device/src/flash.rs#enter_bootloader -->

Un `lv_image` redibujado a partir de un frame decodificado a 12 fps colgó el teclado en 4–30 s en una build de prueba (watchdog de interrupciones, sin coredump), mientras que las animaciones de nota redibujadas igual de a menudo durante 90 s no, y por eso la animación de flasheo no usa LVGL. <!-- src: docs/history/2026-11-28-asset-demo-hang.md -->

`CONFIG_LV_USE_TJPGD` está apagado: como decodificador de imágenes, LVGL le pregunta primero por cada imagen que dibuja, y su callback de información guarda en la pila un búfer de trabajo de 4 KB, más de lo que le queda a la tarea de LVGL (7168 bytes) mientras dibuja. Con él activo, el GIF del easter egg reiniciaba el teclado (firmware 1.0.0-rc.3), y el cuelgue de arriba es muy probablemente el mismo desbordamiento. <!-- src: /firmware/sdkconfig.defaults, docs/history/2026-12-01-easter-egg-stack-overflow.md -->
