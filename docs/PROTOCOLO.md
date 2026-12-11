# Protocolo estación ↔ servidor (v1)

Este documento es el contrato entre `microcuenca-sensors` (firmware) y `microcuenca-server`. Si cambia, hay que actualizar los dos repositorios:

| Firmware | Servidor |
|---|---|
| `main/tipos.h` | `src/modelo.rs` |
| `main/registro.cpp` | `src/modelo.rs` |
| `main/red.cpp` | `src/main.rs` |

## Autenticación de las estaciones

Todas las peticiones de una estación llevan:

```
Authorization: Bearer <token de la estación>     (MC_TOKEN_<ID> en el servidor, SERVIDOR_TOKEN en secrets.h)
X-Estacion: E1
```

## 1. Registro binario (32 bytes, little-endian)

| Offset | Tipo | Campo | Escala | Sin dato |
|---|---|---|---|---|
| 0 | u32 | ts | epoch UTC en segundos (0 = sin hora) | — |
| 4 | i16 | t_agua | 0.01 °C | 0x8000 |
| 6 | u16 | ph | 0.01 | 0xFFFF |
| 8 | u16 | ec | 1 µS/cm | 0xFFFF |
| 10 | u16 | tds | 1 ppm | 0xFFFF |
| 12 | u16 | turb | 0.1 NTU | 0xFFFF |
| 14 | u16 | od | 0.01 mg/L | 0xFFFF |
| 16 | u16 | irr | 0.1 W/m² | 0xFFFF |
| 18 | i16 | nivel | 1 mm | 0x8000 |
| 20 | u16 | lluvia | 0.1 mm (desde el registro anterior) | 0xFFFF |
| 22 | u16 | bat | 1 mV | 0xFFFF |
| 24 | i16 | t_aire | 0.01 °C | 0x8000 |
| 26 | u16 | hr | 0.1 % | 0xFFFF |
| 28 | u16 | err | bits de error (tabla abajo) | — |
| 30 | u16 | crc | CRC-16/CCITT-FALSE de los bytes 0–29 | — |

### Bits de error (`err`)

| Bit | Significado |
|---|---|
| 0 | ADS1115 de calidad (0x48) no responde |
| 1 | ADS1115 de campo (0x49) no responde |
| 2 | DS18B20 sin lectura válida |
| 3 | pH fuera de rango |
| 4 | EC fuera de rango |
| 5 | Turbidez fuera de rango |
| 6 | OD fuera de rango |
| 7 | Lazo de 4–20 mA abierto (nivel) |
| 8 | PCF8583 (lluvia) no responde |
| 9 | Hora estimada (sin DS3231) |
| 10 | Se descartaron registros antiguos por memoria llena |
| 11 | Datos simulados |
| 12 | SHT31 (aire) no responde |
| 13 | Pila RTC desbordada (falla de la flash) |

## 2. Subida de lecturas: `POST /api/v1/lecturas.bin`

```
Content-Type: application/octet-stream
X-Registros: N            (1..2048; el firmware usa 128)
X-CRC32: 1a2b3c4d         (CRC-32 IEEE del cuerpo, en hexadecimal)
X-Indice: 4096            (posición del primer registro en la cola, solo para el registro del servidor)
X-Fw: 0.2.0
cuerpo: N × 32 bytes
```

Respuestas:

| Código | Cuerpo | La estación… |
|---|---|---|
| 200 | `{"procesados":N,"nuevos":n,"duplicados":d,"rechazados":r}` | Borra los N registros, pero solo si `procesados == N` |
| 400 | Tamaño o encabezados inválidos | Conserva el lote y reintenta |
| 401 | Token inválido | Conserva el lote y reintenta |
| 422 | El CRC-32 del lote no coincide (error de transmisión) | Conserva el lote y reintenta |

Notas:

- Si un registro tiene el CRC-16 incorrecto o no tiene hora válida (antes de 2024 o más de un día en el futuro), cuenta como `rechazados`. Esos registros se dan por procesados para que no bloqueen la cola.
- Los registros con la misma (estación, ts) cuentan como `duplicados`. Por eso los reintentos son seguros.

Hay una alternativa en JSON, `POST /api/v1/lecturas`, para pruebas e integraciones:

```json
{"estacion":"E1","fw":"x","muestras":[{"ts":1797000000,"t_agua":18.2,"ph":7.1,"err":0}]}
```

## 3. Ping de monitoreo: `POST /api/v1/ping`

```json
{"estacion":"E1","fw":"0.2.0","chip":"643d31","ciclo":1234,"ts":1797000000,"hora_valida":true,
 "rssi":-67,"heap":31000,"fs_usado":16384,"fs_total":2072576,"pendientes":12,"pila_rtc":3,
 "fallos_envio":0,"ultimo_envio_ok":1796990000,"reset":"Deep-Sleep Wake","bat":12.71,
 "sensores":[{"id":"ph","estado":"ok","valor":7.08,"crudo":2.512,"fallos":0}, ...]}
```

- `id` de los sensores: `t_agua`, `ph`, `ec`, `turb`, `od`, `irr`, `nivel`, `lluvia`, `bat`, `aire`, `reloj`.
- `estado`: `ok`, `sin_respuesta`, `fuera_de_rango`, `no_instalado` o `simulado`.
- `crudo`: la señal eléctrica de cada sensor:
  - V a la salida del módulo para pH, EC, turbidez y OD;
  - mV para el piranómetro;
  - mA para el nivel;
  - conteo acumulado para la lluvia;
  - humedad relativa para `aire`.

Respuesta: `{"ok":true,"forzar_envio":false}`. Si es `true`, la estación sube su cola en ese mismo despertar.

## 4. Logs de errores: `POST /api/v1/logs`

La estación registra **cambios de estado**, no cada lectura fallida: un sensor que empieza a fallar o que se recupera, reinicios anormales, fallos de red y fallos de memoria. Cada evento ocupa 12 B en RTC o flash (`EventoLog` en `main/tipos.h`). Los eventos se envían después de los datos de los sensores, en lotes de hasta 16.

```json
{"estacion":"E1","eventos":[
  {"ts":1797030782,"codigo":"reinicio","dato":2,"aux":28,"epc":"0x40201234"},
  {"ts":1797030782,"codigo":"sensor_falla","dato":10,"aux":1,"sensor":"reloj"},
  {"ts":1797031000,"codigo":"subida_fallo","dato":0,"aux":-1,"extra":2}]}
```

| `codigo` | `dato` | `aux` | Otros campos |
|---|---|---|---|
| `reinicio` | Motivo: 0 encendido, 1 watchdog HW, 2 excepción, 3 watchdog SW, 6 reset externo | exccause | `epc` |
| `sensor_falla` | SensorId | 1 sin respuesta, 2 fuera de rango | `sensor`, `valor` (señal cruda) |
| `sensor_recuperado` | SensorId | Lecturas fallidas acumuladas | `sensor` |
| `wifi_fallo` | — | `WiFi.status()` | — |
| `ntp_fallo` | — | — | — |
| `subida_fallo` | — | Código HTTP (-1 servidor inalcanzable, -2 sin WiFi, -3 sin flash) | `extra` |
| `ping_fallo` | — | Código HTTP | — |
| `fs_fallo` | 0 montar, 1 escribir | — | — |
| `pila_desbordada`, `memoria_llena` | — | — | — |
| `bateria_baja` | — | — | `valor` (V) |
| `logs_perdidos` | — | Eventos descartados | — |

Respuesta: `{"procesados":N,"nuevos":n}`. La estación borra sus logs solo si `procesados` coincide con lo que envió. Si los reenvía, el servidor los deduplica por (estación, ts, codigo, dato, aux).

Un reinicio por excepción o watchdog marca `BANDERA_LOG_CRITICO`: la estación contacta al servidor en ese mismo despertar, sin esperar el ping de las 6 h.

## 5. API de consulta (token `MC_API_TOKEN`)

| Ruta | Descripción |
|---|---|
| `GET /` | Panel HTML. Sin sesión, redirige a `/acceso` |
| `GET /api/v1/estaciones` | Estaciones, último contacto y último ping |
| `GET /api/v1/estaciones/{id}/pings?limite=50` | Historial de pings (auditoría) |
| `GET /api/v1/estaciones/{id}/logs?limite=100` | Logs de errores de la estación, con descripción y gravedad |
| `POST /api/v1/estaciones/{id}/forzar-envio` | Pide a la estación que suba lo pendiente en su próximo ping |
| `GET /api/v1/diario?estacion=E1&desde=AAAA-MM-DD&hasta=AAAA-MM-DD` | Resumen diario en JSON |
| `GET /api/v1/muestras.csv?estacion=E1` | Muestras crudas, con el caudal calculado |
| `GET /api/v1/weap.csv?estacion=E1&variable=caudal` | Serie diaria. Variables: `caudal`, `lluvia`, `t_agua`, `t_aire`, `hr`, `radiacion`, `fraccion_sol`, `nivel`, `ph`, `ec`, `turb`, `od` |
