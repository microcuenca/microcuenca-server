# microcuenca-server

Servidor en Rust para el monitoreo de la microcuenca (UVG).

- Recibe los datos de las estaciones en un webhook binario con CRC y token.
- Guarda las muestras en SQLite.
- Audita cada sensor con el ping de monitoreo.
- Analiza los datos y publica un panel web y exportaciones CSV para WEAP.

El firmware de las estaciones está en [microcuenca-sensors](https://github.com/microcuenca/microcuenca-sensors). Para el diseño y el contrato entre los dos, ver [docs/ARQUITECTURA.md](docs/ARQUITECTURA.md) y [docs/PROTOCOLO.md](docs/PROTOCOLO.md).

## Ejecutar con Docker (no hace falta instalar Rust)

```powershell
copy config.example.toml config.toml     # estaciones, coordenadas, curva nivel-caudal
copy .env.example .env                   # generar tokens largos y aleatorios
docker compose up -d --build             # panel: http://localhost:8080
docker build --target pruebas .          # ejecuta las pruebas unitarias
```

Para cargar datos de prueba con el mismo protocolo binario que usa la placa:

```powershell
.\scripts\simular_estacion.ps1 -Token <MC_TOKEN_E1> -Dias 3
.\scripts\simular_estacion.ps1 -Token <MC_TOKEN_E1> -Dias 1 -SensorFallando ph   # prueba las alertas por sensor
```

El panel pide `MC_API_TOKEN` en `/acceso`. Para que la placa envíe datos a la PC:

- `SERVIDOR_BASE` en `main/secrets.h` debe apuntar a la IP de la PC (por ejemplo `http://192.168.1.50:8080`);
- `SERVIDOR_TOKEN` debe ser igual a `MC_TOKEN_E1`;
- hay que permitir el puerto 8080 en el firewall de Windows.

## Seguridad

- Todo el API REST exige token. La única ruta pública es `/salud`.
  - **Webhook y ping de cada estación:** `Authorization: Bearer <MC_TOKEN_ID>` más `X-Estacion`. El token de una estación no sirve para otra.
  - **Panel y API de consulta:** `Authorization: Bearer <MC_API_TOKEN>`, o la cookie de sesión del panel (HttpOnly, SameSite=Strict).
- Los tokens van por variables de entorno, se exige un largo mínimo y se comparan en tiempo constante. Un intento fallido en `/acceso` se retrasa 500 ms.
- El contenedor corre sin root, con sistema de archivos de solo lectura y `no-new-privileges`. La base de datos vive en el volumen `datos`.

## API

Detalle completo en [docs/PROTOCOLO.md](docs/PROTOCOLO.md).

| Ruta | Token |
|---|---|
| `POST /api/v1/lecturas.bin` (webhook binario), `POST /api/v1/lecturas` (JSON), `POST /api/v1/ping`, `POST /api/v1/logs` (errores de la estación) | Estación |
| `GET /`, `GET /api/v1/estaciones`, `GET /api/v1/estaciones/{id}/pings`, `GET /api/v1/estaciones/{id}/logs`, `POST /api/v1/estaciones/{id}/forzar-envio`, `GET /api/v1/diario`, `GET /api/v1/muestras.csv`, `GET /api/v1/weap.csv` | API |
| `GET /salud` | Pública |

## Análisis

- **Resumen diario:** en hora local. Incluye promedio, mínimo, máximo, número de muestras y completitud; la lluvia se suma.
- **Caudal:** Q = a·(h − h0)^b, con la curva de cada estación, que se ajusta con aforos.
- **Radiación:** en MJ/m²/día. La **fracción de sol** n/N se calcula con FAO-56 y Angström, usando la latitud.
- **Alertas:**
  - Por sensor, según el ping: sin respuesta o fuera de rango; pasa a crítica tras N lecturas fallidas seguidas.
  - De la estación: sin contacto o sin ping, batería baja, registros pendientes, memoria, calibración vencida.
  - De los logs de errores (últimos 7 días): reinicios por crash o watchdog, cortes de energía, errores de flash.
  - De calidad del agua: pH, oxígeno disuelto y turbidez.

## Estructura

```
src/main.rs        rutas, ingesta, consultas, panel
src/seguridad.rs   autenticación (estación, API, sesión del panel)
src/modelo.rs      registro binario, JSON, catálogos de parámetros y errores
src/db.rs          SQLite (muestras, lotes, pings, comandos)
src/analisis.rs    resúmenes diarios, caudal, radiación, alertas
src/reporte.rs     panel HTML
scripts/           simulador de estación
docs/              arquitectura, protocolo y pines (compartido con microcuenca-sensors)
```

## Pasar a AWS (después)

El servidor es un contenedor con un volumen SQLite. Lo más económico es una instancia EC2 `t4g.nano` o `t4g.micro` (ARM) o Lightsail:

1. Instalar Docker y copiar el repositorio con `config.toml` y `.env`.
2. `docker compose up -d --build`. Docker compila para ARM dentro de la instancia.
3. Poner Caddy delante para tener HTTPS. Luego cambiar a `cookie_segura = true` y a `SERVIDOR_BASE = "https://..."` en el firmware.
4. Respaldar el volumen `datos`, por ejemplo con una copia diaria a S3.
