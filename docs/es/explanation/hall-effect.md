---
title: Hall Effect y Rapid Trigger
description: Cómo lee OPad los interruptores Hall Effect a través del ADC de su módulo, cómo decide las pulsaciones el motor Rapid Trigger de tres estados, por qué los ajustes van en porcentaje de un recorrido calibrado con suelos de ruido y por qué un fallo nunca puede dejar una tecla pulsada.
sidebar:
  order: 7
---

Un interruptor Hall Effect (HE) no tiene contactos. Un imán en el vástago se mueve sobre un sensor Hall lineal, así que el firmware lee *cuánto* está bajada la tecla, de forma continua, en lugar de *si* se cerró un contacto. Eso permite dos cosas: un punto de actuación que elige el usuario, y **Rapid Trigger**, que suelta una tecla en cuanto empieza a subir y la vuelve a pulsar en cuanto baja, ocurra donde ocurra dentro del recorrido.

También traslada los problemas difíciles al firmware: leer una señal analógica lo bastante rápido, distinguir el movimiento del ruido y garantizar que una lectura errónea nunca pueda dejar una tecla pulsada.

## Cómo se leen los sensores

El módulo Hall Effect lleva tres sensores y su propio ADC, y [he_backend.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_backend.c) lo lee así:

| | Módulo Hall Effect (3 teclas) |
|---|---|
| Fuente | ADC TI ADS7028 de 12 bits en el módulo, por SPI3 ([he_spi_source.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_spi_source.c)) |
| Canales | Tecla 1 `AIN5`, tecla 2 `AIN4`, tecla 3 `AIN3`, en autosecuencia |
| Frecuencia | Una alarma de `gptimer` cada `HE_SPI_FRAME_US = 50` µs: **20 kHz** |
| Por trama | 4 lecturas a 40 MHz (una obsoleta de la trama anterior y luego una por tecla), cada una con su CRC; una palabra con CRC erróneo se descarta, y esa tecla simplemente no tiene lectura en esa trama |
| Quién decide | La tarea `he_spi` del núcleo 0 decodifica la trama, ejecuta el motor e informa ella misma del cambio (`publish()`), sin pasar por `he_task` |
| La calibración ve | Una trama de cada cinco (`HE_CAL_EVERY = 5`): 4 kHz |
| Almacén de calibración | Espacio de nombres NVS `opad_cal3`: `cal_a` / `cal_b` para las teclas 1–2, `cal3_a` / `cal3_b` para la tecla 3 |

El módulo convierte junto a los sensores y solo envía SPI digital, con un CRC en cada palabra. Dos módulos prototipo anteriores enviaban tensiones analógicas por el cable del módulo hasta el ADC del propio ESP32, que recogía ruido por el camino ([hardware/pcb/V2/README.md en `aaabc1a`](https://github.com/OPad-dev/OPad/blob/aaabc1a/hardware/pcb/V2/README.md) documenta el ruido que motivó el cambio); el firmware ya no los lee.

Dos detalles mantienen la ruta lo bastante rápida para 20 kHz. `he_spi_source.c` configura SPI3 una vez mediante el driver de ESP-IDF y después inicia cada transferencia directamente sobre los registros `GPSPI3` (`ads7028_read16_again`), ahorrándose los ~10 µs por palabra del driver; las mediciones están en [las notas del ADS7028](../../hardware/components/ads7028.md). Y un cable de módulo conectado al revés se detecta en el arranque (`board_boot_cable_reversed()`), y `ads7028_carrier_pins()` intercambia los pines SPI para que coincidan.

El muestreador es una tarea, así que se detiene mientras el pad escribe en su flash (unos cientos de microsegundos en la mayoría de escrituras, decenas de milisegundos cuando se borra una página). Por eso el pad no escribe nada durante un mapa (solo en `IDLE`), y por eso los contadores esperan además a 30 s sin pulsaciones en ninguna tecla, o 5 minutos como mucho ([runtime.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/runtime/runtime.c)).

### Imanes en cualquier sentido

Un sensor lee más o menos al bajar su tecla según qué polo del imán mire hacia él. La calibración saca el sentido de la primera pulsación y guarda la tecla tal como se leyó: una tecla con el imán al revés tiene `full` por debajo de `rest` (`he_cal_falls()` en [he_params.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_params.h)). `he_backend.c` refleja entonces las lecturas de esa tecla (`HE_RAW_MAX - raw`) antes de que nada más las vea, así que el motor de abajo, los umbrales y el host trabajan siempre con una lectura que crece al bajar la tecla.

## El motor Rapid Trigger

Cada tecla es una pequeña máquina de estados en [he_rt.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_rt.c) (`he_rt_step`), alimentada con una lectura por trama. `raw` crece a medida que la tecla baja. `extreme` es el punto más profundo alcanzado mientras está pulsada, o el más alto alcanzado mientras está soltada por Rapid Trigger.

```mermaid
stateDiagram-v2
    [*] --> ARMED
    ARMED --> PRESSED: raw >= actuation (DOWN)
    PRESSED --> ARMED: raw <= region_exit (UP)
    PRESSED --> RT_RELEASED: RT on and raw <= extreme - rt_release (UP)
    RT_RELEASED --> PRESSED: raw >= extreme + rt_press (DOWN)
    RT_RELEASED --> ARMED: raw <= region_exit (sin evento, ya arriba)
```

- **`HE_RT_ARMED`**: soltada, esperando una primera pulsación en el punto de actuación. Tras el arranque, un cambio de ajustes o un fallo (`need_release`), la tecla tiene que verse primero de vuelta por encima del umbral de liberación antes de poder pulsarse.
- **`HE_RT_PRESSED`**: mantenida. Sin Rapid Trigger se suelta en el umbral de liberación fijo, por debajo de la actuación, lo que da histéresis. Con Rapid Trigger, `extreme` sigue a la tecla hacia abajo y la tecla se suelta en cuanto sube `rt_release` por encima de ese punto.
- **`HE_RT_RT_RELEASED`**: soltada a mitad de recorrido. Ahora `extreme` sigue a la tecla hacia *arriba*, y en cuanto vuelve a bajar `rt_press`, se pulsa, sin volver al punto de actuación.

`region_exit()` es donde termina la región de Rapid Trigger. En modo **Normal** es el umbral de liberación: si la tecla sube por encima, la siguiente pulsación necesita cruzar de nuevo la actuación por completo. En modo **Continuous** es `top_reset`, cerca de lo alto del recorrido, así que Rapid Trigger sigue activo casi hasta el reposo.

`extreme` está limitado a `peak_cap` (`cap_peak()`), la **zona muerta inferior** opcional: apretar más contra el amortiguador del fondo del interruptor no mueve el punto desde el que la tecla tiene que volver a subir.

Los umbrales nuevos nunca cambian una tecla a mitad de pulsación. `he_rt_set_params()` los deja pendientes hasta que la tecla está arriba.

## Porcentaje de un recorrido calibrado, con suelos de ruido

La fuerza del imán y la respuesta del sensor varían de un interruptor a otro y no son lineales con el recorrido, así que un ajuste en milímetros significaría algo distinto en cada tecla. Por eso los ajustes se guardan en décimas de porcentaje (0,1 %) del recorrido magnético calibrado de cada tecla, `full - rest` (`HE_PCT_FULL = 1000` en [he_params.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_params.h)); [v2-hall-effect-decisions.md](../../specs/v2-hall-effect-decisions.md) D3 documenta la decisión.

Un porcentaje puede pedir menos movimiento que el ruido del sensor. Por eso `he_params_build()` sube los umbrales de movimiento (`rt_press`, `rt_release`, la histéresis de liberación) y el margen del reinicio superior hasta unos suelos de ruido, y **lo dice**: cada valor subido activa una bandera `HE_PARAMS_*_RAISED` que la app muestra; nunca es un cambio silencioso. El punto de actuación es el único ajuste que se respeta tal cual: solo se mueve si cae dentro del ruido (los dos suelos por encima del reposo). Una histéresis de liberación que no cabe entre él y el suelo de reposo se acorta (`HE_PARAMS_RELEASE_SHORTENED`), y lo mismo el reinicio superior del Rapid Trigger continuo (`HE_PARAMS_TOP_RESET_LOWERED`); la app pone el slider en amarillo y dice dónde se libera de verdad la tecla. **Allow below the noise floor** (`no_floor`) baja los suelos a 1 cuenta para quien quiera asumir el riesgo de pulsaciones fantasma. Los suelos son los mismos para todas las teclas (`HE_NOISE_LIMITS` en [he_backend.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_backend.c)): 12 cuentas para el movimiento, alrededor del 1,7 % del recorrido de una tecla, y 52 cuentas por encima del reposo para la liberación, así que el punto de pulsación más bajo queda 64 cuentas por encima del reposo. Salen de todas las lecturas de un pad reproducidas por el motor ([v2-hall-effect-decisions.md](../../specs/v2-hall-effect-decisions.md), «What the readings said»): las lecturas de una tecla sin tocar nunca retrocedieron más de 8 cuentas, y una tecla que nadie pulsa lee hasta 19 cuentas por encima de su reposo calibrado, más hasta 32 durante unos milisegundos cuando se pulsa fuerte la tecla de al lado.

El suelo de movimiento es el ruido del sensor y nada más. Una pulsación fuerte mueve todo el pad, que es más que eso, y de ahí salen dos efectos con sensibilidades bajas de Rapid Trigger. La pulsación sacude las lecturas de las otras teclas hasta 39 cuentas: el pad informa de 48 (`neighbour_shake`), y la app pone en amarillo una sensibilidad por debajo y dice que una pulsación fuerte en la tecla de al lado puede pulsar o soltar la tecla. Y la tecla pulsada rebota donde aterriza, hasta una décima parte de su recorrido, cosa que el Rapid Trigger toma por la tecla subiendo y volviendo a bajar; la zona muerta inferior es lo que lo absorbe, cuando llega hasta donde aterriza la tecla. Ninguno de los dos tiene suelo: los ajustes se usan tal cual.

## Calibración

La calibración guiada ([he_cal_capture.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_cal_capture.h), [he_cal_runner.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_cal_runner.c)) mide los dos extremos del recorrido:

- **Reposo**: tras 64 tramas de asentamiento, la media de 64 tramas (16 ms a 4 kHz), comprobada en dispersión y en límites absolutos.
- **Pulsación completa**: cinco pulsaciones completas por tecla, en el sentido en que se mueva la lectura; se usa el pico **mediano**, así que un tope inusualmente fuerte no estira el recorrido. Una tecla que al soltarse pasa de su reposo medido hacia el otro lado falla (`HE_CAL_ERR_REST_PRESSED`): estaba pulsada mientras se medía el reposo.

[he_cal.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_cal.c) guarda dos copias (A/B) con números de secuencia y un CRC-32, y escribe la más antigua, así que una escritura cortada por una desconexión deja la otra intacta. Como toda escritura en NVS, el guardado espera a `IDLE`. El procedimiento para el usuario está en [Calibrar Hall Effect](../guides/calibrate-hall-effect.md).

## Un fallo nunca puede dejar una tecla pulsada

- **Bloqueo sin calibrar (D7).** Hasta que todas las teclas activas tienen una calibración válida (`he_cal_is_locked_decision` en `he_cal_policy.h`), `he_backend_input_suppressed` suprime toda salida de teclas, la pantalla queda bloqueada en la pantalla de calibración, el tacto solo acciona su botón y los deslizamientos están desactivados ([he_cal_ui.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/ui/he_cal_ui.c)).
- **Bloqueos de lectura.** `he_task` comprueba el estado con regularidad ([he_health.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/input/he_health.c)): una tecla sin lectura válida durante `HE_STALL_US` (5 ms) se suelta y se ignora hasta que vuelven las lecturas, lo que exige `HE_CLEAR_FRAMES` (20) tramas seguidas con una lectura válida cada una, así que una palabra suelta que pasa el CRC con un cable mal puesto no puede devolverla; si no llega ninguna trama durante ese tiempo, se sueltan todas las teclas y se reinicia la fuente, con una espera creciente. Solo cuenta el silencio durante el que `he_task` estuvo despierta: una escritura en la flash detiene a la vez `he_task` y el muestreador, y cuando `he_task` era la primera en volver a ejecutarse tomaba su propia ausencia por un ADC muerto y soltaba una tecla mantenida (2 de 40 pausas en un pad). Ahora una comprobación que llega tarde cuenta un solo periodo de comprobación, así que la pausa se perdona y un ADC muerto se sigue detectando tres comprobaciones después.
- **La recuperación nunca pulsa.** Una tecla soltada de este modo pasa por `he_rt_fault()`, que activa `need_release`: cuando vuelven las lecturas, la tecla tiene que verse arriba antes de poder pulsarse otra vez.
- **Pausar la fuente.** El trabajo que necesita SPI3 o el ADC en exclusiva pasa por `he_backend_run_paused()`, que primero suelta las teclas y después reanuda el flujo: `he_backend_probe_module`, que lee el ID del módulo cuando todas las teclas aparecen como ausentes, y las comprobaciones de ADC de la prueba de placa (`he_adc_test_run`).
- **Se cuenta.** El pad cuenta las lecturas tardías, las pausas más largas que el tiempo de parada, los errores de CRC y de SPI, los fallos de tecla, las paradas y los reinicios (`he_backend_get_stats`) y los envía con su estado; `opadctl status` los muestra como «HE Readings» y la app en Troubleshooting.

Cómo encajan estas piezas en el firmware está en [Entrada (firmware)](../develop/firmware/input.md).
