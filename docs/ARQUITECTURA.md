# Arquitectura del sistema de monitoreo de la microcuenca

```
 Estación (ESP8266)                          Servidor (Rust, Docker)
 ┌────────────────────────────┐   HTTPS     ┌──────────────────────────────────┐
 │ sensores → pila RTC → flash├────────────►│ /api/v1/lecturas.bin  (webhook)  │
 │            (32 B/registro) │  token por  │ /api/v1/ping          (auditoría)│
 │ ping de monitoreo (6 h)    ├────────────►│ SQLite → análisis → panel / CSV  │
 └────────────────────────────┘  estación   └──────────────┬───────────────────┘
                                                           │ token de API
                                                   panel web, WEAP, API
```

Hay dos repositorios:

- **microcuenca-sensors:** firmware de la estación (`main/`).
- **microcuenca-server:** servidor.

La carpeta `docs/` es la misma en los dos.

## 1. Firmware: pila de tareas

Cada despertar ejecuta una **pila de tareas** (LIFO, `main/tareas.cpp`). Cada tarea usa solo lo que necesita y lo libera antes de que empiece la siguiente. Así la RAM se mantiene constante (unos 34 KB de 80 KB) y nunca hay varios periféricos activos ni escribiendo a la vez.

```
ENCENDER → MEDIR_TEMP → MEDIR_AIRE → MEDIR_CALIDAD → MEDIR_CAMPO → APAGAR → MEDIR_LLUVIA
   → APILAR ──(decide)──► [CONECTAR → SINCRONIZAR] → [VOLCAR] → [PING] → [SUBIR] → [LOGS] → [DESCONECTAR] → DORMIR
```

- `APILAR` codifica la muestra en un **registro binario de 32 bytes** y la guarda en la **pila de la memoria RTC** (12 posiciones). Esa memoria se conserva mientras la placa duerme. Después, `APILAR` agrega a la pila las tareas que hagan falta.
- `VOLCAR` pasa la pila RTC a la flash (`/cola.bin`) por bloques: cada 8 registros (2 h), antes de usar la red, o en cada ciclo si la batería está baja. Así hay menos escrituras, se ahorra energía y se desgasta menos la flash.
- `PING` puede agregar `SUBIR` a la pila si el servidor lo pide.

### Prioridad de los datos de los sensores

1. **Medir y guardar va primero.** La muestra queda en memoria RTC antes de encender el WiFi; si la red se cuelga o se reinicia la placa, no se pierde.
2. **La red solo usa lo que sobra:**
   - con batería menor a `BAT_MIN_RED_V` no se enciende el WiFi;
   - cada despertar tiene como máximo `PRESUPUESTO_RED_MS` de red;
   - si una subida no alcanza a terminar, continúa en el ciclo siguiente.
3. **Nada se borra sin confirmación.** Un lote solo sale de la flash cuando el servidor responde 2xx, el CRC-32 coincide y confirma exactamente esa cantidad de registros (`procesados == N`).
4. **Si la memoria se llena, se conservan los datos nuevos.** Se descartan los registros más antiguos y se marca `ERR_MEMORIA_LLENA`. Con 1.5 MB caben unos 49 000 registros, cerca de **500 días** sin conexión.

### Calendario

| Acción | Cuándo |
|---|---|
| Medición | Cada 15 min (`INTERVALO_MUESTREO_S`) |
| Volcado a flash | Cada 2 h, o antes de usar la red |
| Ping de monitoreo | Cada 6 h (`CICLOS_POR_PING`) y en cada subida |
| Subida | Al final del día (desde las 23:00 hora local), una vez por día |
| Reintento | Backoff de 1 h, 2 h, 4 h y luego 6 h como máximo |
| Subida forzada | En el ping siguiente al pedido hecho desde el panel |

## 2. Auditoría remota (ping)

El ping informa el estado de **cada sensor por separado**:

- `ok`, `sin_respuesta`, `fuera_de_rango`, `no_instalado` o `simulado`;
- valor físico;
- señal cruda (V, mV o mA);
- lecturas fallidas seguidas.

También informa el estado de la estación: batería, señal WiFi, memoria libre, uso de la flash, registros pendientes, envíos fallidos y motivo del último reinicio.

Con esos datos el panel muestra una tabla por sensor y genera alertas. Por ejemplo: «sensor ph: sin respuesta (5 lecturas seguidas)» es crítica a partir de `fallos_sensor_critico`. Si la estación pasa más de 8 horas sin hacer ping, se marca como sospechosa.

### Logs de errores

La estación también lleva un registro de errores (`main/logs.cpp`).

- **Qué registra:** solo cambios de estado, para no llenar la memoria con el mismo error cada 15 minutos:
  - un sensor que empieza a fallar o que se recupera;
  - reinicios anormales, con su motivo y la dirección del crash;
  - fallos de WiFi, NTP, ping y subida;
  - errores de la flash;
  - batería baja.
- **Cómo se guarda:** en una pila de 6 eventos en RTC, que pasa a `/logs.bin` junto con las mediciones.
- **Cuándo se envía:** `T_LOGS` corre después de `T_SUBIR`, porque los datos de los sensores van primero.
- **Si hubo un crash:** la estación contacta al servidor en ese mismo despertar.
- **Si se llena la memoria:** se descartan logs, nunca mediciones, y se informa cuántos se perdieron.

El panel muestra el «Registro de errores de la estación» y genera alertas:
- **Crítica:** reinicios por excepción o watchdog, y errores de flash.
- **Aviso:** arranques por corte de energía.

## 3. Servidor

- **Ingesta idempotente:** la clave es (estación, ts), así que los reenvíos no duplican datos.
- **Análisis** (`src/analisis.rs`):
  - resúmenes diarios: promedio, mínimo, máximo, número de muestras y completitud;
  - caudal con la curva nivel-caudal de cada estación;
  - radiación diaria y fracción de sol (FAO-56 con Angström);
  - alertas de calidad del agua, energía, calibración y sensores.
- **Panel web:** sin JavaScript. Muestra la auditoría por sensor, las alertas, el resumen de 14 días y un botón «Pedir envío».
- **Exportaciones:** CSV con todas las muestras y CSV diario para WEAP.
- **Rendimiento:**
  - formato binario (32 B por muestra, contra unos 200 B en JSON);
  - SQLite en modo WAL con sentencias preparadas en caché;
  - las consultas a la base corren en `spawn_blocking`, fuera del hilo async;
  - respuestas comprimidas con gzip;
  - binario compilado con LTO, en una imagen Docker sin compilador.

## 4. Seguridad

| Ruta | Credencial |
|---|---|
| `POST /api/v1/lecturas.bin`, `/api/v1/lecturas`, `/api/v1/ping`, `/api/v1/logs` | `Authorization: Bearer <token de la estación>` y `X-Estacion: <id>`. El token de una estación no sirve para otra. |
| `GET /`, `/api/v1/*` (lectura y comandos) | `Authorization: Bearer <MC_API_TOKEN>`, o la cookie de sesión del panel (HttpOnly, SameSite=Strict) |
| `GET /salud` | Pública (healthcheck) |

- Los tokens van en variables de entorno (`.env`), nunca en el repositorio. Se exige un largo mínimo y se comparan en tiempo constante.
- El contenedor corre sin privilegios: usuario sin root, sistema de archivos de solo lectura y `no-new-privileges`.
- En producción, el servidor va detrás de HTTPS (Caddy o nginx). En ese caso hay que poner `cookie_segura = true` y fijar el certificado en el firmware (`setTrustAnchors`).
