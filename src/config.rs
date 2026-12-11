//! Configuración: config.toml + secretos por variables de entorno.
//!
//! - MC_API_TOKEN        token de lectura/administración (panel y API). Obligatorio.
//! - MC_TOKEN_<ID>       token de cada estación (p. ej. MC_TOKEN_E1). Sustituye al de config.toml.
use chrono::NaiveDate;
use serde::Deserialize;

const LARGO_MIN_API: usize = 24;
const LARGO_MIN_ESTACION: usize = 16;

#[derive(Debug, Deserialize)]
pub struct Config {
    pub puerto: u16,
    pub base_datos: String,
    pub zona_horaria_horas: i32,
    pub muestras_por_dia_esperadas: u32,
    /// true si el servidor está detrás de HTTPS: la cookie de sesión se marca Secure.
    #[serde(default)]
    pub cookie_segura: bool,
    pub umbrales: Umbrales,
    pub estaciones: Vec<Estacion>,
    #[serde(skip)]
    pub api_token: String,
}

#[derive(Debug, Deserialize)]
pub struct Umbrales {
    pub ph_min: f64,
    pub ph_max: f64,
    pub od_min_mg_l: f64,
    pub turbidez_max_ntu: f64,
    pub bateria_min_v: f64,
    pub horas_sin_datos: i64,
    pub horas_sin_ping: i64,
    pub dias_calibracion: i64,
    pub completitud_min: f64,
    /// Lecturas fallidas seguidas de un sensor para considerarlo crítico.
    pub fallos_sensor_critico: u32,
}

#[derive(Debug, Deserialize)]
pub struct Estacion {
    pub id: String,
    pub nombre: String,
    #[serde(default)]
    pub token: String,
    pub altitud_m: Option<f64>,
    pub latitud: Option<f64>,
    pub longitud: Option<f64>,
    pub fecha_calibracion: Option<NaiveDate>,
    pub curva: Option<Curva>,
}

/// Curva nivel-caudal de potencia: Q = a * (h - h0)^b
#[derive(Debug, Deserialize, Clone, Copy)]
pub struct Curva {
    pub a: f64,
    pub h0: f64,
    pub b: f64,
}

/// Comparación en tiempo constante (no filtra por tiempos cuántos caracteres coinciden).
pub fn iguales(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl Config {
    pub fn estacion(&self, id: &str) -> Option<&Estacion> {
        self.estaciones.iter().find(|e| e.id == id)
    }
    /// Estación cuyo id y token coinciden.
    pub fn autenticar_estacion(&self, id: &str, token: &str) -> Option<&Estacion> {
        self.estacion(id).filter(|e| iguales(&e.token, token))
    }
    pub fn token_api_valido(&self, token: &str) -> bool {
        iguales(&self.api_token, token)
    }
}

pub fn cargar(ruta: &str) -> Result<Config, String> {
    let texto = std::fs::read_to_string(ruta).map_err(|e| format!("no se pudo leer {ruta}: {e}"))?;
    let mut cfg: Config = toml::from_str(&texto).map_err(|e| format!("{ruta} inválido: {e}"))?;
    if cfg.estaciones.is_empty() {
        return Err("config.toml no define estaciones".into());
    }

    cfg.api_token = std::env::var("MC_API_TOKEN").unwrap_or_default();
    if cfg.api_token.len() < LARGO_MIN_API {
        return Err(format!("MC_API_TOKEN es obligatorio y debe tener al menos {LARGO_MIN_API} caracteres"));
    }
    let mut ids = std::collections::HashSet::new();
    for e in &mut cfg.estaciones {
        if !ids.insert(e.id.clone()) {
            return Err(format!("estación duplicada: {}", e.id));
        }
        if let Ok(t) = std::env::var(format!("MC_TOKEN_{}", e.id.to_uppercase())) {
            e.token = t;
        }
        if e.token.len() < LARGO_MIN_ESTACION {
            return Err(format!(
                "la estación {} necesita un token de al menos {LARGO_MIN_ESTACION} caracteres (MC_TOKEN_{})",
                e.id,
                e.id.to_uppercase()
            ));
        }
        if iguales(&e.token, &cfg.api_token) {
            return Err(format!("el token de {} no puede ser igual a MC_API_TOKEN", e.id));
        }
    }
    Ok(cfg)
}

#[cfg(test)]
mod pruebas {
    use super::iguales;

    #[test]
    fn comparacion_constante() {
        assert!(iguales("abc", "abc"));
        assert!(!iguales("abc", "abd"));
        assert!(!iguales("abc", "abcd"));
        assert!(!iguales("", "a"));
    }
}
