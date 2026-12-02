---
title: Informar de un problema
description: Guarda el archivo de informe de OPad para un aviso de error y, si el problema es de las teclas, grábalo antes con el firmware de depuración.
sidebar:
  order: 9
---

Cuando algo no funciona, la aplicación puede meter en un solo archivo todo lo que necesita un desarrollador. Si el problema es de las propias teclas (una pulsación que no hiciste, una que se perdió, una tecla que se suelta) el teclado puede además grabar lo que lee, con el firmware de depuración.

## Guardar el informe

1. Abre OPad y ve a **Troubleshooting**, pestaña **Report**.
2. Pulsa **Save report…** y elige dónde guardarlo.

El archivo es un `.zip` con tres cosas dentro: <!-- src: /desktop/gui/src/report.rs#archive -->

| Archivo | Qué contiene |
|---|---|
| `summary.txt` | La versión de la aplicación y el sistema, si el servicio está en marcha, el firmware, la ranura, la placa y el módulo de entrada del teclado y, con Hall Effect, qué teclas están calibradas y si se perdieron lecturas. |
| `report.json` | Lo mismo con detalle: los ajustes y la calibración del teclado, los contadores, los resultados de la prueba de placa y de la prueba de teclas, las cifras de latencia y las últimas líneas del registro. |
| `he-debug.log` | Solo si el teclado tuvo el firmware de depuración en este PC: lo que grabó el teclado, sus 40 MB más recientes. |
<!-- src: /desktop/gui/src/troubleshooting/report.rs#generate_diagnostic_bundle, /desktop/gui/src/troubleshooting/mod.rs#report_summary, /desktop/gui/src/report.rs#debug_log -->

No contiene texto que hayas escrito ni archivos tuyos. Sí contiene el identificador del teclado y líneas del registro, que pueden nombrar carpetas de tu PC. Una issue de GitHub es pública, y también lo es un archivo adjunto: abre antes el `.zip` si quieres ver qué envías.

## Abrir un aviso de error

Pulsa **Report a bug on GitHub**. El formulario de errores se abre en el navegador con el resumen, tu sistema y tu módulo de entrada ya rellenados. Arrastra el `.zip` guardado a su casilla **Report file** y escribe qué pasó y cómo hacer que vuelva a pasar. <!-- src: /desktop/gui/src/report.rs#Summary, /.github/ISSUE_TEMPLATE/bug_report.yml -->

**Copy summary** copia ese mismo resumen al portapapeles, para un mensaje en otro sitio.

## Grabar un problema de teclas con el firmware de depuración

El firmware de depuración es el firmware normal del teclado con una grabadora añadida: apunta cada pulsación y cada suelta con las doce lecturas anteriores, el rango de cada tecla una vez por segundo y qué más estaba haciendo el teclado. <!-- src: /firmware/main/input/he_debug.h --> Añade latencia, así que sirve para encontrar un problema, no para jugar.

1. En **Troubleshooting → Report**, en **Debug Firmware**, pulsa **Install debug firmware…** y confirma. El teclado sigue funcionando mientras se instala y se reinicia una vez. Se conservan los ajustes, la calibración y los contadores. <!-- src: /desktop/crates/opad-update/src/firmware.rs#debug_consent_text -->
2. Usa el teclado hasta que el problema vuelva a ocurrir. El servicio de OPad tiene que estar en marcha: es quien guarda la grabación. <!-- src: /desktop/daemon/src/he_debug_log.rs -->
3. Pulsa **Save report…**. La grabación se añade al informe.
4. Pulsa **Back to normal firmware…** (también en la barra amarilla de la parte superior de la aplicación).

Mientras el firmware de depuración está instalado, la aplicación muestra en todas las páginas una barra amarilla que lo dice. <!-- src: /desktop/gui/src/main.rs#on_debug_firmware -->

Si se te olvida volver, OPad lo hace por ti: el firmware de depuración se mantiene durante una versión de firmware más nueva y, cuando se publica una segunda, OPad instala el firmware normal en cuanto el teclado lleva 30 minutos sin usarse, aunque las actualizaciones automáticas de firmware estén desactivadas. <!-- src: /desktop/crates/opad-update/src/firmware.rs#debug_stay, /desktop/daemon/src/firmware_update.rs#unasked -->

El botón está desactivado, con el motivo debajo, cuando el firmware de depuración no se puede instalar en ese momento: durante un mapa, sin teclado conectado, o cuando el firmware publicado es anterior a las compilaciones de depuración. <!-- src: /desktop/daemon/src/firmware_update.rs#switch_refusal -->

Desde un terminal lo mismo es `opadctl update debug-firmware on` y `opadctl update debug-firmware off` ([referencia de opadctl](../reference/opadctl.md)).

El firmware de depuración es además un archivo en la página de cada versión de firmware, `opad-firmware-debug.bin`, junto al `opad-firmware.bin` normal. Descargado a mano, cualquiera de los dos se instala con `opadctl flash <archivo>` ([Actualizar el firmware](update-firmware.md)). <!-- src: /.github/workflows/release-firmware.yml -->
