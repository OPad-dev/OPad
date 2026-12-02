---
title: Cambios en el protocolo
description: Cómo cambiar opad.proto, regenerar los bindings de nanopb y prost, y mantener funcionando toda combinación de app y firmware antiguos y nuevos.
sidebar:
  order: 4
---

El protocolo de comunicación de OPad entre la suite de escritorio y el firmware del teclado se define en un único esquema: [`protocol/opad.proto`](https://github.com/OPad-dev/OPad/blob/main/protocol/opad.proto). Tanto los crates de escritorio en Rust como el firmware en C del ESP32-S3 generan sus tipos de cable a partir de este archivo.

Como el teclado y la app se actualizan por separado ([AGENTS.md](https://github.com/OPad-dev/OPad/blob/main/AGENTS.md) §1.3), cada cambio tiene que funcionar con una app nueva sobre firmware antiguo y con una app antigua sobre firmware nuevo. El diseño que hay detrás (entramados, banderas de capacidad, qué hace cada lado cuando el otro es más antiguo) está en [Versiones de la app y del teclado](../explanation/app-and-pad-versions.md); esta página es el procedimiento.

## De dónde salen los tipos

La canalización del protocolo alimenta dos generadores de código:

```mermaid
flowchart TD
    Schema["protocol/opad.proto & opad.options"] -->|nanopb_generator.py| NanoPB["firmware/main/protocol/opad.pb.c / .h (structs estáticos de C)"]
    Schema -->|protox + prost_build| Prost["desktop/crates/opad-protocol (structs y enums de Rust)"]
    NanoPB --> ESP["Compilación del firmware ESP32-S3 (tarea de protocolo del núcleo 1)"]
    Prost --> Desktop["Suite de escritorio (opad-device, daemon, cli)"]
```

- **Firmware (C)**: usa nanopb incluido en el repositorio ([`firmware/main/protocol/nanopb/pb.h`](https://github.com/OPad-dev/OPad/blob/main/firmware/main/protocol/nanopb/pb.h)) para codificar y decodificar mensajes con asignación de memoria estática (`pb_byte_t`). Nunca modifiques los archivos de nanopb incluidos ([AGENTS.md](https://github.com/OPad-dev/OPad/blob/main/AGENTS.md) §5).
- **Escritorio (Rust)**: usa `protox` para compilar [`protocol/opad.proto`](https://github.com/OPad-dev/OPad/blob/main/protocol/opad.proto) dentro del proceso, sin necesitar un binario `protoc` del sistema, y después genera los structs de Rust con `prost-build` en [`desktop/crates/opad-protocol/build.rs`](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-protocol/build.rs).

## Reglas

Siempre que modifiques [`protocol/opad.proto`](https://github.com/OPad-dev/OPad/blob/main/protocol/opad.proto):

1. **Nunca renumeres las etiquetas de los campos existentes**: las etiquetas de cable de protobuf identifican los campos; cambiar una etiqueta rompe la decodificación con interlocutores más antiguos o más nuevos.
2. **Nunca cambies el tipo de los campos existentes**: pasar de `uint32` a `uint64` o de `string` a `bytes` cambia el tipo de cable.
3. **Mantén compatibles hacia atrás los campos nuevos**: en proto3, los campos escalares omitidos se decodifican con su valor cero (`0`, `false`, cadena vacía), y los campos `optional` distinguen la ausencia del cero cuando `0` es un valor válido (como con `ConfigPayload.key3_hid_usage`). Marca como `reserved` los números de etiqueta retirados en lugar de reutilizarlos (consulta `reserved 14;` en `ConfigPayload`).
4. **Negocia los cambios de comportamiento durante el saludo inicial**: si una función cambia el comportamiento en el cable o requiere que el anfitrión sepa si el teclado la admite, anúnciala en `Hello` (lo que puede hacer el anfitrión) y en `HelloAck` (lo que puede hacer el teclado). El firmware antiguo no envía la bandera, que se decodifica como `false`, así que el anfitrión recurre al comportamiento antiguo sin comprobar versiones: `HelloAck.board_test`, `restart`, `he_live` y `frame_crc` funcionan todos así. Nunca envíes a un interlocutor un mensaje que no haya dicho que entiende.
5. **Define límites estáticos en `protocol/opad.options`**: cada campo `string` y `bytes` necesita `max_size`, y cada campo `repeated` necesita `max_count` en [`protocol/opad.options`](https://github.com/OPad-dev/OPad/blob/main/protocol/opad.options), para que nanopb genere arrays fijos en lugar de punteros a callbacks.
6. **Un valor nuevo de un ajuste guardado recibe una revisión de configuración**: una app anterior a ese valor muestra en su lugar su propio valor por defecto y lo devuelve en el siguiente `SetConfig`, como si se hubiera elegido. Los dos lados lo impiden. El teclado conserva cualquier ajuste cuyo valor guardado sea más nuevo que el `Hello.config_revision` del anfitrión (`device_config_keep_newer_than_host()` en [config_validate.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/config/config_validate.c); un anfitrión que no indica revisión conoce la revisión 1), y una app que lee un valor para el que no tiene nombre lo guarda como `Unknown` y envía `0`, «mantener el actual» (`config_payload()` en [opad-device](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-device/src/convert.rs)). Así que al añadir una acción de deslizamiento o un modo de rapid trigger: dale la siguiente revisión en `swipe_action_revision()` (el `switch` no tiene `default`, así que el firmware no compila hasta que lo hagas), sube `CONFIG_REVISION_CURRENT` en [device_config.h](https://github.com/OPad-dev/OPad/blob/main/firmware/main/config/device_config.h) y sube `CONFIG_REVISION` en [opad-protocol](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-protocol/src/lib.rs) en la versión de la app que conozca el valor. <!-- src: /firmware/main/config/config_validate.c#device_config_keep_newer_than_host, /firmware/main/config/config_validate.c#swipe_action_revision, /firmware/main/protocol/protocol_handlers.c#host_on_set_config, /desktop/crates/opad-device/src/convert.rs#config_payload, /desktop/crates/opad-model/src/config.rs#SwipeAction -->

## Procedimiento

### 1. Editar `protocol/opad.proto`

Añade los mensajes o campos nuevos con números de campo sin usar y estrictamente crecientes (por ejemplo, `HelloAck` termina ahora en la etiqueta `21`, `frame_crc`):

```protobuf
message HelloAck {
    // ... existing fields ...
    uint32 key_count = 19;
    InputModule input_module = 20;
    bool frame_crc = 21;

    // Example new feature flag
    bool experimental_feature = 22;
}
```

### 2. Fijar los límites en `protocol/opad.options`

Si tus campos nuevos incluyen miembros `string`, `bytes` o `repeated`, añade sus límites a [`protocol/opad.options`](https://github.com/OPad-dev/OPad/blob/main/protocol/opad.options):

```text
opad.MyNewMessage.name max_size:32
opad.MyNewMessage.items max_count:16
```

### 3. Regenerar los archivos de nanopb

Ejecuta [`scripts/gen_proto.sh`](https://github.com/OPad-dev/OPad/blob/main/scripts/gen_proto.sh) desde la raíz del repositorio:

```sh
./scripts/gen_proto.sh
```

El script busca `nanopb_generator` en el `PATH` o en el entorno de Python de ESP-IDF y sobrescribe `firmware/main/protocol/opad.pb.c` y `firmware/main/protocol/opad.pb.h`.

> [!WARNING]
> Nunca edites a mano `firmware/main/protocol/opad.pb.c` ni `firmware/main/protocol/opad.pb.h`. CI los regenera y falla ante cualquier diferencia. Usa nanopb **0.4.9.1**, la versión que instala CI: los archivos generados indican la versión del generador, y una distinta hace fallar el diff solo por esa línea.

### 4. Recompilar los crates de escritorio

[`desktop/crates/opad-protocol/build.rs`](https://github.com/OPad-dev/OPad/blob/main/desktop/crates/opad-protocol/build.rs) emite `cargo:rerun-if-changed` para `protocol/opad.proto`, así que Cargo regenera automáticamente los bindings de Rust en la siguiente compilación:

```sh
cd desktop && cargo check
```

### 5. Un mensaje nuevo del anfitrión al teclado

El firmware decide qué entramado habla un anfitrión antiguo o nuevo a partir de la primera trama que se decodifica como un mensaje que conoce: una carga `HostToDevice` con entrada en la tabla de handlers, `HANDLERS` en [host_dispatch.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/protocol/host_dispatch.c) (`host_dispatch_known()`, comprobado en `on_frame_received` en [protocol_link.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/protocol/protocol_link.c)). La etiqueta 5 está reservada, así que una trama que la lleve se decodifica sin carga y no cuenta. Para añadir un mensaje, añade su entrada a `HANDLERS` con su handler (en [protocol_handlers.c](https://github.com/OPad-dev/OPad/blob/main/firmware/main/protocol/protocol_handlers.c), declarado en `protocol_handlers.h`) y su política: `HOST_IDLE_ONLY` si solo puede ejecutarse en `IDLE`, con una función `refuse` que envía la propia respuesta del mensaje diciendo que no, si la tiene. `test_host_dispatch` comprueba la tabla. La entrada hace también que el mensaje sirva de prueba del entramado del anfitrión, lo que no hace daño porque los anfitriones de OPad envían `Hello` primero.

## Comprobarlo

1. **Comprobación de desviaciones:** el trabajo `proto-check` ([scripts/ci/jobs.sh](https://github.com/OPad-dev/OPad/blob/main/scripts/ci/jobs.sh)) ejecuta `./scripts/gen_proto.sh` y después:
   ```sh
   git diff --exit-code firmware/main/protocol/
   ```
2. **Pruebas:** `make check` ejecuta las pruebas de ida y vuelta y de entramado de `opad-protocol` y el `test_frame_parser` del firmware ([Pruebas](testing.md#make-check)).
3. **Ambos sentidos en un teclado:** flashea el firmware nuevo y conecta la versión anterior de la app; luego la app nueva con el firmware anterior, y comprueba que cada lado ignora lo que no conoce.

## Commit

Al commitear cambios de protocolo, incluye un trailer `Compatibility:` que diga cómo funcionan juntos la app y el firmware antiguos y nuevos ([AGENTS.md](https://github.com/OPad-dev/OPad/blob/main/AGENTS.md) §3):

```text
feat(protocol): add experimental feature flag to HelloAck

Negotiate experimental capabilities during initial handshake.

Compatibility: older firmware never sets field 22, so a new app sees
false and keeps the old behaviour; an old app ignores the field.
AI: assisted
```
