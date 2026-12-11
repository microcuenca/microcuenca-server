//! Análisis: resúmenes diarios, caudal por curva nivel-caudal y alertas.
use crate::config::{Curva, Estacion, Umbrales};
use crate::db::{LogGuardado, PingGuardado};
use crate::modelo::{Muestra, ERRORES, ERR_HORA_APROX, ERR_SIMULADO, PARAMETROS};
use chrono::{DateTime, FixedOffset, NaiveDate};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Serialize, Clone)]
pub struct ResumenVariable {
    pub clave: &'static str,
    pub promedio: Option<f64>,
    pub minimo: Option<f64>,
    pub maximo: Option<f64>,
    pub suma: Option<f64>,
    pub n: usize,
}

#[derive(Debug, Serialize, Clone)]
pub struct ResumenDia {
    pub fecha: NaiveDate,
    pub n_muestras: usize,
    /// Fracción de las muestras esperadas que llegaron (0..1).
    pub completitud: f64,
    pub variables: Vec<ResumenVariable>,
    /// Caudal medio del día (m³/s), promedio de Q(h) de cada muestra.
    pub caudal_m3s: Option<f64>,
    /// Radiación solar diaria (MJ/m²/día), a partir de la irradiancia media.
    pub radiacion_mj_m2: Option<f64>,
    /// Fracción de horas de sol n/N (0 = cubierto, 1 = despejado), por Angström.
    /// Solo con latitud configurada y día con suficientes muestras.
    pub fraccion_sol: Option<f64>,
    /// Veces que apareció cada error en el día.
    pub errores: BTreeMap<&'static str, usize>,
    pub simulado: bool,
}

impl ResumenDia {
    pub fn var(&self, clave: &str) -> Option<&ResumenVariable> {
        self.variables.iter().find(|v| v.clave == clave)
    }
    /// Valor representativo del día: suma para acumulados, promedio para el resto.
    pub fn diario(&self, clave: &str) -> Option<f64> {
        match clave {
            "caudal" => self.caudal_m3s,
            "radiacion" => self.radiacion_mj_m2,
            "fraccion_sol" => self.fraccion_sol,
            _ => {
                let p = PARAMETROS.iter().find(|p| p.clave == clave)?;
                let v = self.var(clave)?;
                if p.acumulado { v.suma } else { v.promedio }
            }
        }
    }
}

pub fn caudal(curva: &Curva, h: f64) -> f64 {
    if h <= curva.h0 { 0.0 } else { curva.a * (h - curva.h0).powf(curva.b) }
}

/// Radiación extraterrestre diaria Ra (MJ/m²/día), FAO-56 ec. 21–25.
pub fn radiacion_extraterrestre(latitud_grados: f64, dia_del_anio: u32) -> f64 {
    use std::f64::consts::PI;
    let j = dia_del_anio as f64;
    let phi = latitud_grados.to_radians();
    let dr = 1.0 + 0.033 * (2.0 * PI * j / 365.0).cos();
    let delta = 0.409 * (2.0 * PI * j / 365.0 - 1.39).sin();
    let ws = (-phi.tan() * delta.tan()).clamp(-1.0, 1.0).acos();
    24.0 * 60.0 / PI * 0.0820 * dr * (ws * phi.sin() * delta.sin() + phi.cos() * delta.cos() * ws.sin())
}

/// n/N a partir de Rs medida: Rs = (0.25 + 0.50 n/N) Ra  (Angström, coeficientes FAO-56).
pub fn fraccion_sol(rs: f64, ra: f64) -> f64 {
    ((rs / ra - 0.25) / 0.50).clamp(0.0, 1.0)
}

fn promedio(v: &[f64]) -> Option<f64> {
    if v.is_empty() { None } else { Some(v.iter().sum::<f64>() / v.len() as f64) }
}

pub fn zona(tz_horas: i32) -> FixedOffset {
    FixedOffset::east_opt(tz_horas * 3600).unwrap_or(FixedOffset::east_opt(0).unwrap())
}

pub fn fecha_local(ts: i64, tz: &FixedOffset) -> Option<NaiveDate> {
    DateTime::from_timestamp(ts, 0).map(|d| d.with_timezone(tz).date_naive())
}

/// Agrupa las muestras por día local y calcula estadísticas por parámetro.
pub fn resumen_diario(
    muestras: &[Muestra],
    tz_horas: i32,
    esperadas: u32,
    curva: Option<&Curva>,
    latitud: Option<f64>,
) -> Vec<ResumenDia> {
    use chrono::Datelike;
    let tz = zona(tz_horas);
    let mut grupos: BTreeMap<NaiveDate, Vec<&Muestra>> = BTreeMap::new();
    for m in muestras {
        if let Some(f) = fecha_local(m.ts, &tz) {
            grupos.entry(f).or_default().push(m);
        }
    }

    grupos
        .into_iter()
        .map(|(fecha, ms)| {
            let variables = PARAMETROS
                .iter()
                .map(|p| {
                    let vals: Vec<f64> = ms.iter().filter_map(|m| m.valor(p.clave)).filter(|v| v.is_finite()).collect();
                    ResumenVariable {
                        clave: p.clave,
                        promedio: promedio(&vals),
                        minimo: vals.iter().cloned().reduce(f64::min),
                        maximo: vals.iter().cloned().reduce(f64::max),
                        suma: if vals.is_empty() { None } else { Some(vals.iter().sum()) },
                        n: vals.len(),
                    }
                })
                .collect();

            let caudal_m3s = curva.and_then(|c| {
                let q: Vec<f64> = ms.iter().filter_map(|m| m.nivel).map(|h| caudal(c, h)).collect();
                promedio(&q)
            });
            let irr: Vec<f64> = ms.iter().filter_map(|m| m.irr).collect();
            // W/m² medio * 86400 s / 1e6 = MJ/m²/día
            let radiacion_mj_m2 = promedio(&irr).map(|w| w * 0.0864);
            // Exige al menos 80 % del día cubierto para no sesgar con días parciales.
            let fraccion_sol = match (radiacion_mj_m2, latitud) {
                (Some(rs), Some(lat)) if irr.len() as f64 >= 0.8 * esperadas as f64 => {
                    Some(fraccion_sol(rs, radiacion_extraterrestre(lat, fecha.ordinal())))
                }
                _ => None,
            };

            let mut errores = BTreeMap::new();
            for m in &ms {
                for (bit, nombre) in ERRORES {
                    if m.err & bit != 0 && *bit != ERR_SIMULADO && *bit != ERR_HORA_APROX {
                        *errores.entry(*nombre).or_insert(0) += 1;
                    }
                }
            }

            ResumenDia {
                fecha,
                n_muestras: ms.len(),
                completitud: (ms.len() as f64 / esperadas.max(1) as f64).min(1.0),
                variables,
                caudal_m3s,
                radiacion_mj_m2,
                fraccion_sol,
                errores,
                simulado: ms.iter().any(|m| m.err & ERR_SIMULADO != 0),
            }
        })
        .collect()
}

#[derive(Debug, Serialize, Clone, PartialEq)]
pub enum Gravedad {
    Critica,
    Aviso,
}

#[derive(Debug, Serialize, Clone)]
pub struct Alerta {
    pub gravedad: Gravedad,
    pub mensaje: String,
}

fn critica(m: String) -> Alerta { Alerta { gravedad: Gravedad::Critica, mensaje: m } }
fn aviso(m: String) -> Alerta { Alerta { gravedad: Gravedad::Aviso, mensaje: m } }

/// Lo que se sabe de una estación para evaluar sus alertas.
pub struct EstadoEstacion<'a> {
    pub ultimo_dia: Option<&'a ResumenDia>,
    pub ultima_muestra: Option<&'a Muestra>,
    pub ultimo_contacto: Option<i64>,
    pub ultimo_ping: Option<&'a PingGuardado>,
    pub muestras_por_dia: u32,
    /// Logs de error recibidos en los últimos 7 días.
    pub logs_recientes: &'a [LogGuardado],
}

/// Revisa la estación: conectividad, auditoría de cada sensor (último ping),
/// calibración y calidad del agua del último día.
pub fn alertas(est: &Estacion, u: &Umbrales, s: &EstadoEstacion, ahora: i64, hoy: NaiveDate) -> Vec<Alerta> {
    let mut a = Vec::new();

    match s.ultimo_contacto {
        None => a.push(aviso("la estación nunca ha enviado datos".into())),
        Some(r) => {
            let horas = (ahora - r) / 3600;
            if horas > u.horas_sin_datos {
                a.push(critica(format!("sin contacto desde hace {horas} h (revisar energía o señal)")));
            }
        }
    }

    // ---- Auditoría remota por sensor (ping de monitoreo)
    match s.ultimo_ping {
        None => a.push(aviso("sin ping de monitoreo todavía".into())),
        Some(pg) => {
            let p = &pg.ping;
            let horas = (ahora - pg.recibido) / 3600;
            if horas > u.horas_sin_ping {
                a.push(aviso(format!("último ping hace {horas} h (se esperan cada 6 h)")));
            }
            for d in &p.sensores {
                let mal = matches!(d.estado.as_str(), "sin_respuesta" | "fuera_de_rango");
                if mal {
                    let texto = format!("sensor {}: {} ({} lecturas seguidas)", d.id, d.estado.replace('_', " "), d.fallos);
                    a.push(if d.fallos >= u.fallos_sensor_critico { critica(texto) } else { aviso(texto) });
                }
            }
            if let Some(n) = p.pendientes {
                let dias = n as f64 / s.muestras_por_dia.max(1) as f64;
                if dias >= 2.0 {
                    a.push(aviso(format!("{n} registros sin subir en la estación (~{dias:.0} días)")));
                }
            }
            if let Some(f) = p.fallos_envio.filter(|f| *f > 0) {
                a.push(aviso(format!("{f} intentos de subida fallidos seguidos")));
            }
            if let (Some(us), Some(t)) = (p.fs_usado, p.fs_total) {
                if t > 0 && us * 10 >= t * 8 {
                    a.push(aviso(format!("memoria de la estación al {:.0} %", us as f64 * 100.0 / t as f64)));
                }
            }
            if p.hora_valida == Some(false) {
                a.push(aviso("la estación no tiene hora válida (revisar DS3231 o NTP)".into()));
            }
        }
    }

    // ---- Logs de errores de los últimos 7 días
    let crashes: Vec<&LogGuardado> = s.logs_recientes.iter().filter(|l| crate::modelo::es_crash(&l.evento)).collect();
    if let Some(ultimo) = crashes.first() {
        a.push(critica(format!(
            "{} reinicio(s) anormal(es) en 7 días; el último: {}",
            crashes.len(),
            ultimo.descripcion
        )));
    }
    let cortes = s.logs_recientes.iter().filter(|l| l.evento.codigo == "reinicio" && l.evento.dato == 0).count();
    if cortes > 0 {
        a.push(aviso(format!("{cortes} arranque(s) por corte de energía en 7 días (revisar batería y panel)")));
    }
    for codigo in ["fs_fallo", "pila_desbordada", "memoria_llena"] {
        if let Some(l) = s.logs_recientes.iter().find(|l| l.evento.codigo == codigo) {
            a.push(critica(l.descripcion.clone()));
        }
    }

    let bat = s.ultimo_ping.and_then(|p| p.ping.bat).or(s.ultima_muestra.and_then(|m| m.bat));
    if let Some(v) = bat {
        if v < u.bateria_min_v {
            a.push(critica(format!("batería baja: {v:.2} V (mínimo {:.1} V)", u.bateria_min_v)));
        }
    }

    if let Some(f) = est.fecha_calibracion {
        let dias = (hoy - f).num_days();
        if dias > u.dias_calibracion {
            a.push(aviso(format!("calibración vencida: {dias} días desde {f} (máximo {})", u.dias_calibracion)));
        }
    } else {
        a.push(aviso("sin fecha de calibración registrada".into()));
    }

    if let Some(d) = s.ultimo_dia {
        if d.simulado {
            a.push(aviso("los datos son simulados (SIMULAR_SENSORES activo en el firmware)".into()));
        }
        if d.completitud < u.completitud_min {
            a.push(aviso(format!("{}: solo {:.0} % de las muestras esperadas", d.fecha, d.completitud * 100.0)));
        }
        if let Some(ph) = d.var("ph").and_then(|v| v.promedio) {
            if ph < u.ph_min || ph > u.ph_max {
                a.push(critica(format!("{}: pH promedio {ph:.2} fuera de {:.1}–{:.1}", d.fecha, u.ph_min, u.ph_max)));
            }
        }
        if let Some(v) = d.var("ph") {
            if let (Some(mn), Some(mx)) = (v.minimo, v.maximo) {
                if v.n >= 10 && mx - mn < 0.005 {
                    a.push(aviso(format!("{}: pH constante todo el día ({mn:.2}); posible sonda dañada o desconectada", d.fecha)));
                }
            }
        }
        if let Some(od) = d.var("od").and_then(|v| v.minimo) {
            if od < u.od_min_mg_l {
                a.push(critica(format!("{}: oxígeno disuelto mínimo {od:.2} mg/L (< {:.1})", d.fecha, u.od_min_mg_l)));
            }
        }
        if let Some(t) = d.var("turb").and_then(|v| v.maximo) {
            if t > u.turbidez_max_ntu {
                a.push(aviso(format!("{}: turbidez máxima {t:.0} NTU (> {:.0})", d.fecha, u.turbidez_max_ntu)));
            }
        }
        for (nombre, veces) in &d.errores {
            if *veces * 2 >= d.n_muestras.max(1) {
                a.push(aviso(format!("{}: {nombre} en {veces} de {} muestras", d.fecha, d.n_muestras)));
            }
        }
    }
    a
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn muestra(ts: i64) -> Muestra {
        Muestra { ts, ..Default::default() }
    }

    #[test]
    fn caudal_curva_potencia() {
        let c = Curva { a: 2.0, h0: 0.1, b: 1.5 };
        assert_eq!(caudal(&c, 0.05), 0.0);
        assert!((caudal(&c, 1.1) - 2.0).abs() < 1e-9);
    }

    #[test]
    fn agrupa_por_dia_local() {
        // 2026-12-11 05:00 UTC = 2026-12-10 23:00 en UTC-6
        let base = 1_796_965_200; // 2026-12-11T05:00:00Z
        let mut a = muestra(base);
        a.lluvia = Some(1.0);
        let mut b = muestra(base + 2 * 3600); // 01:00 local del 11
        b.lluvia = Some(2.0);
        let mut c = muestra(base + 3 * 3600);
        c.lluvia = Some(0.4);
        let dias = resumen_diario(&[a, b, c], -6, 96, None, None);
        assert_eq!(dias.len(), 2);
        assert_eq!(dias[0].fecha, NaiveDate::from_ymd_opt(2026, 12, 10).unwrap());
        assert_eq!(dias[1].n_muestras, 2);
        assert!((dias[1].diario("lluvia").unwrap() - 2.4).abs() < 1e-9);
    }

    #[test]
    fn estadisticas_y_radiacion() {
        let ms: Vec<Muestra> = (0..4)
            .map(|i| {
                let mut m = muestra(1_797_012_000 + i * 900); // 12:00 local del 2026-12-11
                m.ph = Some(7.0 + i as f64 * 0.1);
                m.irr = Some(500.0);
                m
            })
            .collect();
        let d = &resumen_diario(&ms, -6, 96, None, None)[0];
        let ph = d.var("ph").unwrap();
        assert_eq!(ph.n, 4);
        assert!((ph.minimo.unwrap() - 7.0).abs() < 1e-9);
        assert!((ph.maximo.unwrap() - 7.3).abs() < 1e-9);
        assert!((d.radiacion_mj_m2.unwrap() - 43.2).abs() < 1e-9);
    }

    #[test]
    fn alertas_por_sensor_desde_el_ping() {
        use crate::config::Umbrales;
        use crate::modelo::{DiagSensor, Ping};
        let est = Estacion {
            id: "E1".into(), nombre: "x".into(), token: String::new(), altitud_m: None,
            latitud: None, longitud: None,
            fecha_calibracion: NaiveDate::from_ymd_opt(2026, 12, 1), curva: None,
        };
        let u = Umbrales {
            ph_min: 6.5, ph_max: 8.5, od_min_mg_l: 5.0, turbidez_max_ntu: 100.0, bateria_min_v: 11.8,
            horas_sin_datos: 26, horas_sin_ping: 8, dias_calibracion: 90, completitud_min: 0.8,
            fallos_sensor_critico: 3,
        };
        let diag = |id: &str, estado: &str, fallos| DiagSensor {
            id: id.into(), estado: estado.into(), valor: None, crudo: None, fallos,
        };
        let ping: Ping = serde_json::from_value(serde_json::json!({"estacion": "E1", "bat": 12.5})).unwrap();
        let ping = PingGuardado {
            recibido: 1_000_000,
            ping: Ping {
                sensores: vec![diag("ph", "sin_respuesta", 5), diag("od", "fuera_de_rango", 1), diag("ec", "ok", 0)],
                ..ping
            },
        };
        let s = EstadoEstacion {
            ultimo_dia: None, ultima_muestra: None, ultimo_contacto: Some(1_000_000),
            ultimo_ping: Some(&ping), muestras_por_dia: 96, logs_recientes: &[],
        };
        let a = alertas(&est, &u, &s, 1_000_000 + 3600, NaiveDate::from_ymd_opt(2026, 12, 11).unwrap());
        let criticas: Vec<_> = a.iter().filter(|x| x.gravedad == Gravedad::Critica).collect();
        assert_eq!(criticas.len(), 1);
        assert!(criticas[0].mensaje.contains("sensor ph"));
        assert!(a.iter().any(|x| x.gravedad == Gravedad::Aviso && x.mensaje.contains("sensor od")));
        assert!(!a.iter().any(|x| x.mensaje.contains("sensor ec")));
    }

    #[test]
    fn radiacion_extraterrestre_fao56() {
        // FAO-56, ejemplo 8: 20° S, 3 de septiembre (día 246) -> Ra = 32.2 MJ/m²/día
        let ra = radiacion_extraterrestre(-20.0, 246);
        assert!((ra - 32.2).abs() < 0.1, "Ra = {ra}");
        assert_eq!(fraccion_sol(0.75 * ra, ra), 1.0);
        assert!((fraccion_sol(0.5 * ra, ra) - 0.5).abs() < 1e-9);
    }
}
