---
title: Arquitectura de la herramienta CLI opadctl
description: Referencia de implementación de la utilidad de línea de comandos opadctl, el parseo con clap, el despacho como cliente IPC y el flasheo/recuperación serie autónomos.
sidebar:
  order: 4
---

`opadctl` ([/desktop/cli/src/main.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/cli/src/main.rs)) es la CLI de OPad basada en Clap para consultar el estado, sincronizar/reiniciar contadores, hacer copias de seguridad JSON, monitorizar logs, inspeccionar la latencia y la frecuencia de toques, lanzar pruebas de placa, preparar el entorno y flashear/recuperar por USB sin tocar botones.

`main.rs` conecta (`connect`) y entrega cada comando a su módulo (`run`). Los comandos están a su lado, un módulo por grupo: `args.rs` (los tipos de clap y `Action`), `output.rs` (códigos de salida, `--json`, `say!`), `status.rs`, `counters.rs`, `backup.rs`, `stats.rs` (`stats` y `latency`), `logs.rs`, `update.rs`, `pad.rs` (`pad restart`, `test`, `animation`), `flash.rs` (`flash`, `recover`, `pad bootloader`) y `doctor.rs`. <!-- src: /desktop/cli/src/main.rs#run -->

## Modos de ejecución

```mermaid
flowchart TD
    A["opadctl COMMAND"] --> B{command}
    B -->|"status, sync, reset, export, import, monitor,<br/>firmware-update, update, latency, stats,<br/>board-test, animation, restart"| IPC["Cliente IPC:<br/>connect_and_handshake, IpcRequest / IpcResponse"]
    IPC --> D["opad-daemon"]
    B -->|"flash, recover, bootloader"| P{"¿daemon en marcha?"}
    P -->|sí| PF["PrepareFlash: el daemon libera el puerto CDC"]
    P -->|no| HW
    PF --> HW["opad_device::flash<br/>(espflash 4.6.0)"]
    HW -->|"flash / recover terminado"| FF["FinishFlash: el daemon reconecta y verifica"]
    HW -->|"bootloader, o un fallo"| RD["ResumeDevice: se devuelve el puerto, sin verificación"]
    B -->|setup| L["Solo comprobaciones locales, sin daemon"]
```

1. **Cliente IPC**: `opad_ipc::connect_and_handshake()`, tramas `IpcRequest` tipadas, salida formateada de `IpcResponse` ([Referencia de IPC](../../reference/ipc.md)).
2. **Hardware directo (`flash`, `recover`, `bootloader`)**: con el daemon en marcha, `PrepareFlash` hace que libere el puerto serie; después, las rutinas de `opad_device::flash` hablan con el pad y con su bootloader de la ROM (`303a:1001`) ([crates](crates.md#5-opad-device)). Al terminar, `FinishFlash` reanuda el daemon y verifica el nuevo firmware, o `ResumeDevice` devuelve el puerto sin esperar a la app (tras `bootloader`, o cuando el flasheo falló). Sin daemon, estos comandos funcionan por sí solos.
3. **Preparación local (`setup`)**: comprueba sin daemon la regla udev de Linux (`/etc/udev/rules.d/70-opad.rules` o `/usr/lib/udev/rules.d/70-opad.rules`) y `ptrace_scope` de Yama / `cap_sys_ptrace`, o informa de los drivers integrados en Windows.

## Subcomandos

Los comandos públicos de [/desktop/cli/src/args.rs](https://github.com/OPad-dev/OPad/blob/main/desktop/cli/src/args.rs) (`Cmd` y sus grupos), tal como los lista `opadctl --help`. Todos aceptan `--json`.
- `status`: modo del daemon, datos del pad, ranura OTA en uso, módulo de entrada y calibración HE, contadores, propiedad, estado de tosu, latencia (`p50`/`p99.9`/`max`) y configuración.
- `doctor`: comprueba la configuración del equipo (la regla udev y Yama `ptrace_scope` / `cap_sys_ptrace` en Linux, o los controladores integrados en Windows) sin daemon, y no cambia nada.
- `counters sync` / `counters reset [--yes]`: una sincronización ahora (`IpcRequest::ForceSync`), o la puesta a cero que sube la generación.
- `backup export <FICHERO>` / `backup import [--yes] <FICHERO>`: ficheros `JsonBackup`; importar enseña antes una vista previa.
- `stats [--period <DÍAS>]`: ritmo de pulsaciones del intento y del historial en KPM; `--period` fija el periodo del historial (`0` = todo).
- `latency` / `latency reset`: latencia de pulsación a HID medida en el pad (`p50`, `p99`, `p99.9`, `max`, reports diferidos), o borrarla.
- `logs [-l <LÍMITE>] [-f] [--level <NIVEL>] [--source <ORIGEN>]`: las últimas `LÍMITE` entradas (50 por defecto) del daemon, el pad, el programa y tosu; `-f` las sigue.
- `update` (`status`, `check`, `install`, `channel`, `auto`): actualizaciones de la app, tosu y el firmware. `check` espera a una comprobación terminada después de pedirla.
- `pad restart`, `pad test`, `pad animation <NOMBRE> [NOTA]`: reiniciar cuando esté en reposo, el test de placas, la vista previa de una animación de resultado.
- `pad flash [--port <PUERTO>] [--full] <FIRMWARE>` (también `flash`): actualización OTA a la ranura inactiva, o flasheo completo de recuperación con `--full`. Sin daemon, pregunta al pad por su ranura en uso.
- `pad recover [--timeout <SEGUNDOS>] <FIRMWARE>` (también `recover`): espera al bootloader de la ROM tras reconectar el cable y escribe el conjunto completo de imágenes; sin botones BOOT ni RESET ([Recuperación](../../recovery.md) §7.6–7.7).
- `pad bootloader [--port <PUERTO>]`: reinicia el pad en modo de descarga de la ROM (`303a:1001`) y lo deja ahí.

Los nombres planos antiguos (`sync`, `reset`, `export`, `import`, `monitor`, `firmware-update`, `restart`, `board-test`, `animation`, `bootloader`) siguen funcionando y no salen en la ayuda. `freaky67` (alias `easter-egg`) envía `IpcRequest::TriggerEasterEgg`. Uso y ejemplos de cara al usuario: [Referencia de opadctl](../../reference/opadctl.md).
