//! Autenticación. Todas las rutas salvo /salud y /acceso exigen un token:
//!
//! - Estaciones (webhook de ingesta y ping): `Authorization: Bearer <token de la estación>`
//!   + `X-Estacion: <id>`. El token de una estación no sirve para otra.
//! - API de lectura/administración: `Authorization: Bearer <MC_API_TOKEN>`.
//! - Panel web: cookie de sesión HttpOnly obtenida en /acceso con el mismo MC_API_TOKEN.
use crate::App;
use axum::{
    extract::FromRequestParts,
    http::{header, request::Parts, StatusCode},
    response::{IntoResponse, Redirect, Response},
    Json,
};

pub const COOKIE_SESION: &str = "mc_sesion";

fn bearer(parts: &Parts) -> Option<&str> {
    parts
        .headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
}

fn cookie<'a>(parts: &'a Parts, nombre: &str) -> Option<&'a str> {
    parts
        .headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|par| par.trim().split_once('='))
        .find(|(k, _)| *k == nombre)
        .map(|(_, v)| v)
}

fn no_autorizado(msg: &str) -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Bearer")],
        Json(serde_json::json!({ "error": msg })),
    )
        .into_response()
}

/// Estación autenticada (id verificado contra su token).
pub struct EstacionAutenticada(pub String);

impl FromRequestParts<App> for EstacionAutenticada {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, Self::Rejection> {
        let id = parts
            .headers
            .get("x-estacion")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| no_autorizado("falta el encabezado X-Estacion"))?;
        let token = bearer(parts).ok_or_else(|| no_autorizado("falta el token"))?;
        match app.cfg.autenticar_estacion(id, token) {
            Some(e) => Ok(EstacionAutenticada(e.id.clone())),
            None => Err(no_autorizado("token de estación inválido")),
        }
    }
}

/// Acceso a la API de lectura/administración (Bearer o cookie de sesión).
pub struct AccesoApi;

impl FromRequestParts<App> for AccesoApi {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, Self::Rejection> {
        let token = bearer(parts).or_else(|| cookie(parts, COOKIE_SESION));
        match token {
            Some(t) if app.cfg.token_api_valido(t) => Ok(AccesoApi),
            _ => Err(no_autorizado("token de API inválido")),
        }
    }
}

/// Acceso al panel HTML: si no hay sesión, redirige a /acceso.
pub struct AccesoPanel;

impl FromRequestParts<App> for AccesoPanel {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, Self::Rejection> {
        let token = cookie(parts, COOKIE_SESION).or_else(|| bearer(parts));
        match token {
            Some(t) if app.cfg.token_api_valido(t) => Ok(AccesoPanel),
            _ => Err(Redirect::to("/acceso").into_response()),
        }
    }
}

pub fn cookie_sesion(valor: &str, segura: bool, max_edad_s: i64) -> String {
    format!(
        "{COOKIE_SESION}={valor}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_edad_s}{}",
        if segura { "; Secure" } else { "" }
    )
}
