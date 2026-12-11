//! Servidor de la microcuenca: recibe datos de las estaciones, los guarda en
//! SQLite, audita cada sensor, analiza y publica un panel y exportaciones WEAP.
//!
//! Uso:  microcuenca-servidor [ruta/config.toml]
//!       microcuenca-servidor --salud        (healthcheck del contenedor)
mod analisis;
mod config;
mod db;
mod modelo;
mod reporte;
mod seguridad;

use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
    Form, Json, Router,
};
use chrono::{Duration, NaiveDate, Utc};
use rusqlite::Connection;
use seguridad::{AccesoApi, AccesoPanel, EstacionAutenticada};
use serde::Deserialize;
use std::sync::{Arc, Mutex};
use tower_http::{compression::CompressionLayer, timeout::TimeoutLayer};

#[derive(Clone)]
pub struct App {
    pub cfg: Arc<config::Config>,
    db: Arc<Mutex<Connection>>,
}

const MAX_REGISTROS_LOTE: usize = 2048;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--salud") {
        std::process::exit(if salud_local() { 0 } else { 1 });
    }
    let ruta = args.get(1).cloned().unwrap_or_else(|| "config.toml".into());
    let cfg = config::cargar(&ruta).unwrap_or_else(|e| {
        eprintln!("Error de configuración: {e}");
        std::process::exit(1);
    });
    let conn = db::abrir(&cfg.base_datos).unwrap_or_else(|e| {
        eprintln!("No se pudo abrir la base de datos {}: {e}", cfg.base_datos);
        std::process::exit(1);
    });
    let puerto = cfg.puerto;
    let n_estaciones = cfg.estaciones.len();
    let app = App { cfg: Arc::new(cfg), db: Arc::new(Mutex::new(conn)) };

    let rutas = Router::new()
        // Públicas
        .route("/salud", get(|| async { "ok" }))
        .route("/acceso", get(acceso_formulario).post(acceso_entrar))
        .route("/salir", get(salir))
        // Estaciones (token de estación): webhook de ingesta y ping
        .route("/api/v1/lecturas.bin", post(recibir_binario))
        .route("/api/v1/lecturas", post(recibir_json))
        .route("/api/v1/ping", post(recibir_ping))
        .route("/api/v1/logs", post(recibir_logs))
        // Panel y API (MC_API_TOKEN)
        .route("/", get(panel))
        .route("/api/v1/estaciones", get(listar_estaciones))
        .route("/api/v1/estaciones/{id}/pings", get(historial_pings))
        .route("/api/v1/estaciones/{id}/logs", get(historial_logs))
        .route("/api/v1/estaciones/{id}/forzar-envio", post(forzar_envio))
        .route("/api/v1/diario", get(diario_json))
        .route("/api/v1/muestras.csv", get(muestras_csv))
        .route("/api/v1/weap.csv", get(weap_csv))
        .layer(DefaultBodyLimit::max(MAX_REGISTROS_LOTE * modelo::TAM_REGISTRO + 4096))
        .layer(CompressionLayer::new())
        .layer(TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, std::time::Duration::from_secs(30)))
        .with_state(app);

    let escucha = tokio::net::TcpListener::bind(("0.0.0.0", puerto)).await.unwrap_or_else(|e| {
        eprintln!("No se pudo abrir el puerto {puerto}: {e}");
        std::process::exit(1);
    });
    println!("Servidor de la microcuenca en :{puerto} ({n_estaciones} estaciones). Panel en /");
    axum::serve(escucha, rutas)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .expect("error del servidor");
}

/// Healthcheck sin curl: GET /salud por TCP local.
fn salud_local() -> bool {
    use std::io::{Read, Write};
    let puerto = std::env::var("MC_PUERTO").ok().and_then(|p| p.parse().ok()).unwrap_or(8080u16);
    let Ok(mut s) = std::net::TcpStream::connect(("127.0.0.1", puerto)) else { return false };
    let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(3)));
    if s.write_all(b"GET /salud HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").is_err() {
        return false;
    }
    let mut r = String::new();
    let _ = s.read_to_string(&mut r);
    r.starts_with("HTTP/1.1 200")
}

// ------------------------------ Utilidades ---------------------------

fn error(codigo: StatusCode, msg: impl Into<String>) -> Response {
    (codigo, Json(serde_json::json!({ "error": msg.into() }))).into_response()
}

fn error_db(e: rusqlite::Error) -> Response {
    eprintln!("[db] {e}");
    error(StatusCode::INTERNAL_SERVER_ERROR, "error de base de datos")
}

/// Ejecuta una operación de base de datos fuera del hilo async.
async fn bd<T, F>(app: &App, f: F) -> Result<T, Response>
where
    T: Send + 'static,
    F: FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
{
    let db = app.db.clone();
    match tokio::task::spawn_blocking(move || {
        let mut c = db.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut c)
    })
    .await
    {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(error_db(e)),
        Err(_) => Err(error(StatusCode::INTERNAL_SERVER_ERROR, "falló una tarea interna")),
    }
}

fn encabezado<'a>(h: &'a HeaderMap, nombre: &str) -> Option<&'a str> {
    h.get(nombre).and_then(|v| v.to_str().ok())
}

fn ahora() -> i64 {
    Utc::now().timestamp()
}

// ------------------------------ Ingesta ------------------------------

/// Webhook binario: cuerpo = N registros de 32 B; X-Registros = N; X-CRC32 = CRC del cuerpo.
/// Solo responde 2xx si el lote llegó íntegro; la estación borra lo confirmado.
async fn recibir_binario(
    State(app): State<App>,
    EstacionAutenticada(id): EstacionAutenticada,
    headers: HeaderMap,
    cuerpo: Bytes,
) -> Response {
    let n: usize = match encabezado(&headers, "x-registros").and_then(|v| v.parse().ok()) {
        Some(n) => n,
        None => return error(StatusCode::BAD_REQUEST, "falta X-Registros"),
    };
    let crc_esperado = match encabezado(&headers, "x-crc32").and_then(|v| u32::from_str_radix(v, 16).ok()) {
        Some(c) => c,
        None => return error(StatusCode::BAD_REQUEST, "falta X-CRC32"),
    };
    if n == 0 || n > MAX_REGISTROS_LOTE || cuerpo.len() != n * modelo::TAM_REGISTRO {
        return error(StatusCode::BAD_REQUEST, format!("el cuerpo debe tener {n} x 32 bytes (máx. {MAX_REGISTROS_LOTE})"));
    }
    if crc32fast::hash(&cuerpo) != crc_esperado {
        return error(StatusCode::UNPROCESSABLE_ENTITY, "CRC32 del lote incorrecto: reenviar");
    }

    let mut muestras = Vec::with_capacity(n);
    let mut invalidos = 0;
    for trozo in cuerpo.chunks_exact(modelo::TAM_REGISTRO) {
        match modelo::decodificar(trozo.try_into().expect("trozo de 32 bytes")) {
            Ok(m) => muestras.push(m),
            Err(_) => invalidos += 1,
        }
    }
    let fw = encabezado(&headers, "x-fw").map(str::to_owned);
    let indice = encabezado(&headers, "x-indice").and_then(|v| v.parse().ok());
    let id2 = id.clone();
    let t = ahora();
    match bd(&app, move |c| db::insertar_lote(c, &id2, fw.as_deref(), indice, &muestras, invalidos, t)).await {
        Ok(r) => {
            println!(
                "[{id}] lote {} registros: {} nuevos, {} duplicados, {} rechazados",
                r.procesados, r.nuevos, r.duplicados, r.rechazados
            );
            Json(r).into_response()
        }
        Err(e) => e,
    }
}

/// Alternativa JSON (pruebas e integraciones). Mismo resultado que la binaria.
async fn recibir_json(
    State(app): State<App>,
    EstacionAutenticada(id): EstacionAutenticada,
    Json(p): Json<modelo::PaqueteJson>,
) -> Response {
    if p.estacion != id {
        return error(StatusCode::FORBIDDEN, "el token no corresponde a esa estación");
    }
    if p.muestras.is_empty() || p.muestras.len() > MAX_REGISTROS_LOTE {
        return error(StatusCode::BAD_REQUEST, format!("entre 1 y {MAX_REGISTROS_LOTE} muestras por envío"));
    }
    let t = ahora();
    match bd(&app, move |c| db::insertar_lote(c, &p.estacion, p.fw.as_deref(), None, &p.muestras, 0, t)).await {
        Ok(r) => Json(r).into_response(),
        Err(e) => e,
    }
}

/// Ping de monitoreo: estado de la estación y de cada sensor. Responde si el
/// panel pidió forzar el envío de los datos pendientes.
async fn recibir_ping(
    State(app): State<App>,
    EstacionAutenticada(id): EstacionAutenticada,
    Json(p): Json<modelo::Ping>,
) -> Response {
    if p.estacion != id {
        return error(StatusCode::FORBIDDEN, "el token no corresponde a esa estación");
    }
    let malos = p.sensores.iter().filter(|s| matches!(s.estado.as_str(), "sin_respuesta" | "fuera_de_rango")).count();
    let pendientes = p.pendientes.unwrap_or(0);
    let t = ahora();
    match bd(&app, move |c| db::registrar_ping(c, &p, t)).await {
        Ok(forzar) => {
            println!("[{id}] ping: {pendientes} pendientes, {malos} sensores con falla{}", if forzar { ", se pidió envío" } else { "" });
            Json(serde_json::json!({ "ok": true, "forzar_envio": forzar })).into_response()
        }
        Err(e) => e,
    }
}

/// Logs de errores de la estación. Responde `procesados == N` para que la
/// estación borre lo enviado; los reenvíos se deduplican.
async fn recibir_logs(
    State(app): State<App>,
    EstacionAutenticada(id): EstacionAutenticada,
    Json(p): Json<modelo::PaqueteLogs>,
) -> Response {
    if p.estacion != id {
        return error(StatusCode::FORBIDDEN, "el token no corresponde a esa estación");
    }
    if p.eventos.len() > 256 {
        return error(StatusCode::BAD_REQUEST, "máximo 256 eventos por envío");
    }
    for e in p.eventos.iter().filter(|e| modelo::log_critico(e)) {
        eprintln!("[{id}] LOG CRÍTICO: {}", modelo::describir_log(e));
    }
    let t = ahora();
    let id2 = id.clone();
    match bd(&app, move |c| db::insertar_logs(c, &id2, &p.eventos, t)).await {
        Ok(r) => {
            println!("[{id}] logs: {} recibidos, {} nuevos", r.procesados, r.nuevos);
            Json(r).into_response()
        }
        Err(e) => e,
    }
}

// ------------------------------ Sesión del panel ---------------------

#[derive(Deserialize)]
struct FormAcceso {
    token: String,
}

async fn acceso_formulario() -> Html<String> {
    Html(reporte::pagina_acceso(false))
}

async fn acceso_entrar(State(app): State<App>, Form(f): Form<FormAcceso>) -> Response {
    if !app.cfg.token_api_valido(f.token.trim()) {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await; // frena la fuerza bruta
        return (StatusCode::UNAUTHORIZED, Html(reporte::pagina_acceso(true))).into_response();
    }
    let cookie = seguridad::cookie_sesion(&app.cfg.api_token, app.cfg.cookie_segura, 7 * 86_400);
    ([(header::SET_COOKIE, cookie)], Redirect::to("/")).into_response()
}

async fn salir(State(app): State<App>) -> Response {
    let cookie = seguridad::cookie_sesion("", app.cfg.cookie_segura, 0);
    ([(header::SET_COOKIE, cookie)], Redirect::to("/acceso")).into_response()
}

// ------------------------------ Consultas ----------------------------

#[derive(Deserialize, Default)]
struct Consulta {
    estacion: String,
    desde: Option<NaiveDate>,
    hasta: Option<NaiveDate>,
    variable: Option<String>,
}

/// Rango [desde, hasta] en fechas locales -> epoch UTC [inicio, fin).
fn rango(app: &App, desde: Option<NaiveDate>, hasta: Option<NaiveDate>, dias_por_defecto: i64) -> (i64, i64) {
    let tz = analisis::zona(app.cfg.zona_horaria_horas);
    let hoy = Utc::now().with_timezone(&tz).date_naive();
    let hasta = hasta.unwrap_or(hoy);
    let desde = desde.unwrap_or(hasta - Duration::days(dias_por_defecto - 1));
    let a_epoch = |f: NaiveDate| {
        f.and_hms_opt(0, 0, 0).unwrap().and_local_timezone(tz).single().map(|d| d.timestamp()).unwrap_or(0)
    };
    (a_epoch(desde), a_epoch(hasta + Duration::days(1)))
}

async fn resumen(app: &App, e: &config::Estacion, desde: i64, hasta: i64) -> Result<Vec<analisis::ResumenDia>, Response> {
    let id = e.id.clone();
    let ms = bd(app, move |c| db::muestras(c, &id, desde, hasta)).await?;
    Ok(analisis::resumen_diario(
        &ms,
        app.cfg.zona_horaria_horas,
        app.cfg.muestras_por_dia_esperadas,
        e.curva.as_ref(),
        e.latitud,
    ))
}

async fn listar_estaciones(_: AccesoApi, State(app): State<App>) -> Response {
    let mut lista = Vec::new();
    for e in &app.cfg.estaciones {
        let id = e.id.clone();
        let (contacto, ping) = match bd(&app, move |c| {
            Ok((db::ultimo_contacto(c, &id)?, db::pings(c, &id, 1)?.into_iter().next()))
        })
        .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
        lista.push(serde_json::json!({
            "id": e.id, "nombre": e.nombre, "altitud_m": e.altitud_m,
            "latitud": e.latitud, "longitud": e.longitud,
            "fecha_calibracion": e.fecha_calibracion,
            "ultimo_contacto": contacto, "ultimo_ping": ping,
        }));
    }
    Json(lista).into_response()
}

#[derive(Deserialize)]
struct Limite {
    limite: Option<u32>,
}

async fn historial_pings(_: AccesoApi, State(app): State<App>, Path(id): Path<String>, Query(q): Query<Limite>) -> Response {
    if app.cfg.estacion(&id).is_none() {
        return error(StatusCode::NOT_FOUND, "estación desconocida");
    }
    let limite = q.limite.unwrap_or(50).min(1000);
    match bd(&app, move |c| db::pings(c, &id, limite)).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => e,
    }
}

async fn historial_logs(_: AccesoApi, State(app): State<App>, Path(id): Path<String>, Query(q): Query<Limite>) -> Response {
    if app.cfg.estacion(&id).is_none() {
        return error(StatusCode::NOT_FOUND, "estación desconocida");
    }
    let limite = q.limite.unwrap_or(100).min(2000);
    match bd(&app, move |c| db::logs(c, &id, 0, limite)).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => e,
    }
}

async fn forzar_envio(_: AccesoApi, State(app): State<App>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    if app.cfg.estacion(&id).is_none() {
        return error(StatusCode::NOT_FOUND, "estación desconocida");
    }
    let t = ahora();
    let id2 = id.clone();
    if let Err(e) = bd(&app, move |c| db::pedir_envio(c, &id2, t)).await {
        return e;
    }
    // Desde el panel (formulario HTML) se vuelve al panel; desde la API, JSON.
    if encabezado(&headers, "accept").is_some_and(|a| a.contains("text/html")) {
        return Redirect::to("/").into_response();
    }
    Json(serde_json::json!({ "ok": true, "estacion": id, "nota": "se enviará en el próximo ping" })).into_response()
}

async fn diario_json(_: AccesoApi, State(app): State<App>, Query(q): Query<Consulta>) -> Response {
    let Some(e) = app.cfg.estacion(&q.estacion) else { return error(StatusCode::NOT_FOUND, "estación desconocida") };
    let (desde, hasta) = rango(&app, q.desde, q.hasta, 30);
    match resumen(&app, e, desde, hasta).await {
        Ok(d) => Json(d).into_response(),
        Err(r) => r,
    }
}

fn csv(nombre: &str, cuerpo: String) -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{nombre}\"")),
        ],
        cuerpo,
    )
        .into_response()
}

fn celda(v: Option<f64>) -> String {
    v.map(|x| x.to_string()).unwrap_or_default()
}

/// Todas las muestras crudas (hora local y UTC) para análisis externo.
async fn muestras_csv(_: AccesoApi, State(app): State<App>, Query(q): Query<Consulta>) -> Response {
    let Some(e) = app.cfg.estacion(&q.estacion) else { return error(StatusCode::NOT_FOUND, "estación desconocida") };
    let (desde, hasta) = rango(&app, q.desde, q.hasta, 365);
    let id = e.id.clone();
    let ms = match bd(&app, move |c| db::muestras(c, &id, desde, hasta)).await {
        Ok(m) => m,
        Err(r) => return r,
    };
    let tz = analisis::zona(app.cfg.zona_horaria_horas);
    let mut s = String::with_capacity(64 + ms.len() * 120);
    s += "hora_local,ts_utc,t_agua_c,ph,ec_us_cm,tds_ppm,turbidez_ntu,od_mg_l,irradiancia_w_m2,nivel_m,caudal_m3_s,lluvia_mm,bateria_v,t_aire_c,hr_pct,errores\n";
    for m in &ms {
        let local = chrono::DateTime::from_timestamp(m.ts, 0)
            .map(|d| d.with_timezone(&tz).format("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_default();
        let q = e.curva.as_ref().and_then(|c| m.nivel.map(|h| analisis::caudal(c, h)));
        s += &format!(
            "{local},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}\n",
            m.ts, celda(m.t_agua), celda(m.ph), celda(m.ec), celda(m.tds), celda(m.turb), celda(m.od),
            celda(m.irr), celda(m.nivel), celda(q), celda(m.lluvia), celda(m.bat), celda(m.t_aire), celda(m.hr), m.err
        );
    }
    csv(&format!("muestras_{}.csv", e.id), s)
}

/// Serie diaria de una variable para importar en WEAP.
async fn weap_csv(_: AccesoApi, State(app): State<App>, Query(q): Query<Consulta>) -> Response {
    let Some(e) = app.cfg.estacion(&q.estacion) else { return error(StatusCode::NOT_FOUND, "estación desconocida") };
    let variable = q.variable.clone().unwrap_or_else(|| "caudal".into());
    const VALIDAS: [&str; 12] =
        ["caudal", "lluvia", "t_agua", "t_aire", "hr", "radiacion", "fraccion_sol", "nivel", "ph", "ec", "turb", "od"];
    if !VALIDAS.contains(&variable.as_str()) {
        return error(StatusCode::BAD_REQUEST, format!("variable inválida; usar una de {VALIDAS:?}"));
    }
    let (desde, hasta) = rango(&app, q.desde, q.hasta, 365);
    let dias = match resumen(&app, e, desde, hasta).await {
        Ok(d) => d,
        Err(r) => return r,
    };
    let mut s = String::from("fecha,anio,dia_del_anio,valor,muestras,completitud\n");
    for d in &dias {
        use chrono::Datelike;
        s += &format!(
            "{},{},{},{},{},{:.2}\n",
            d.fecha, d.fecha.year(), d.fecha.ordinal(), celda(d.diario(&variable)), d.n_muestras, d.completitud
        );
    }
    csv(&format!("weap_{}_{}.csv", e.id, variable), s)
}

// ------------------------------ Panel --------------------------------

async fn panel(_: AccesoPanel, State(app): State<App>) -> Response {
    let tz = analisis::zona(app.cfg.zona_horaria_horas);
    let t = ahora();
    let hoy = Utc::now().with_timezone(&tz).date_naive();

    let mut vistas = Vec::with_capacity(app.cfg.estaciones.len());
    for e in &app.cfg.estaciones {
        let (desde, hasta) = rango(&app, None, None, 14);
        let dias = match resumen(&app, e, desde, hasta).await {
            Ok(d) => d,
            Err(r) => return r,
        };
        let id = e.id.clone();
        let hace_7_dias = t - 7 * 86_400;
        let (contacto, ping, ultima, pedido, logs) = match bd(&app, move |c| {
            Ok((
                db::ultimo_contacto(c, &id)?,
                db::pings(c, &id, 1)?.into_iter().next(),
                db::ultima_muestra(c, &id)?,
                db::envio_pendiente(c, &id)?,
                db::logs(c, &id, hace_7_dias, 200)?,
            ))
        })
        .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
        // Hoy está incompleto: las alertas de calidad usan el último día cerrado si existe.
        let dia_eval = dias.iter().rev().find(|d| d.fecha < hoy).or(dias.last());
        let estado = analisis::EstadoEstacion {
            ultimo_dia: dia_eval,
            ultima_muestra: ultima.as_ref(),
            ultimo_contacto: contacto,
            ultimo_ping: ping.as_ref(),
            muestras_por_dia: app.cfg.muestras_por_dia_esperadas,
            logs_recientes: &logs,
        };
        let alertas = analisis::alertas(e, &app.cfg.umbrales, &estado, t, hoy);
        vistas.push(reporte::VistaEstacion {
            estacion: e,
            ultimo_contacto: contacto,
            ping,
            envio_pedido: pedido,
            alertas,
            logs: logs.into_iter().take(15).collect(),
            dias,
        });
    }
    (
        [(header::CACHE_CONTROL, "no-store")],
        Html(reporte::pagina(&vistas, &tz, t)),
    )
        .into_response()
}
