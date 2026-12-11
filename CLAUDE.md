# microcuenca-server

Servidor Rust (axum 0.8 + SQLite/rusqlite + tower-http) de las estaciones de monitoreo de la microcuenca (UVG).
Repositorio: https://github.com/microcuenca/microcuenca-server — el firmware está en microcuenca-sensors.

## Cómo trabajar
- **No hay Rust instalado en la PC: todo se compila y prueba con Docker.**
  - Pruebas: `docker build --target pruebas -t mc-pruebas .`
  - Levantar: `docker compose up -d --build` (panel en http://localhost:8080)
  - Actualizar Cargo.lock: `docker run --rm -v "${PWD}:/app" -w /app rust:1-slim-bookworm cargo update`
- Prueba de punta a punta: `scripts/simular_estacion.ps1 -Token <MC_TOKEN_E1>` (mismo protocolo binario que la placa).
- Secretos solo en `.env` (MC_API_TOKEN, MC_TOKEN_<ID>); `config.toml` y `.env` no se versionan.

## Reglas
- Idioma: español en código, comentarios, mensajes y documentación.
- **Hacer commit y push de cada cambio terminado** (pruebas en Docker pasando), con mensajes en español. Nunca versionar `.env`, `config.toml` ni la base de datos.
- `docs/` es compartida con microcuenca-sensors: si se cambia aquí, copiarla allá.
- El contrato con el firmware está en `docs/PROTOCOLO.md`. Si cambia el registro de 32 B, los bits de error o las rutas,
  actualizar `src/modelo.rs` y el firmware (`main/tipos.h`, `main/registro.cpp`, `main/red.cpp`) a la vez.
- Toda ruta nueva debe llevar extractor de autenticación (`EstacionAutenticada`, `AccesoApi` o `AccesoPanel`); solo `/salud` y `/acceso` son públicas.
- Operaciones de base de datos siempre con `bd(&app, ...)` (spawn_blocking), nunca bloqueando el hilo async.
- La ingesta debe seguir siendo idempotente (clave estación+ts) y responder `procesados == N` solo si el lote completo se procesó: la estación borra sus datos con esa confirmación.
