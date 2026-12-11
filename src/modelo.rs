//! Formatos de datos: registro binario de 32 bytes, JSON de muestras y ping.
//! Contrato completo en docs/PROTOCOLO.md.
use serde::{Deserialize, Serialize};

/// Una muestra en unidades físicas. None = sin dato.
#[derive(Debug, Deserialize, Serialize, Default, Clone, PartialEq)]
pub struct Muestra {
    pub ts: i64,
    pub t_agua: Option<f64>,
    pub ph: Option<f64>,
    pub ec: Option<f64>,
    pub tds: Option<f64>,
    pub turb: Option<f64>,
    pub od: Option<f64>,
    pub irr: Option<f64>,
    pub nivel: Option<f64>,
    pub lluvia: Option<f64>,
    pub bat: Option<f64>,
    pub t_aire: Option<f64>,
    pub hr: Option<f64>,
    #[serde(default)]
    pub err: u32,
}

impl Muestra {
    pub fn valor(&self, clave: &str) -> Option<f64> {
        match clave {
            "t_agua" => self.t_agua,
            "ph" => self.ph,
            "ec" => self.ec,
            "tds" => self.tds,
            "turb" => self.turb,
            "od" => self.od,
            "irr" => self.irr,
            "nivel" => self.nivel,
            "lluvia" => self.lluvia,
            "bat" => self.bat,
            "t_aire" => self.t_aire,
            "hr" => self.hr,
            _ => None,
        }
    }
}

// ------------------------- Registro binario ---------------------------

pub const TAM_REGISTRO: usize = 32;

#[derive(Debug, PartialEq)]
pub enum ErrorRegistro {
    Crc,
}

/// CRC-16/CCITT-FALSE (poly 0x1021, init 0xFFFF), igual que el firmware.
pub fn crc16(datos: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in datos {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    crc
}

/// Decodifica un registro de 32 bytes (little-endian). Ver main/tipos.h.
pub fn decodificar(b: &[u8; TAM_REGISTRO]) -> Result<Muestra, ErrorRegistro> {
    let u16_en = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    if crc16(&b[..30]) != u16_en(30) {
        return Err(ErrorRegistro::Crc);
    }
    let u = |i: usize, escala: f64| {
        let v = u16_en(i);
        (v != 0xFFFF).then(|| v as f64 / escala)
    };
    let s = |i: usize, escala: f64| {
        let v = i16::from_le_bytes([b[i], b[i + 1]]);
        (v != i16::MIN).then(|| v as f64 / escala)
    };
    Ok(Muestra {
        ts: u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as i64,
        t_agua: s(4, 100.0),
        ph: u(6, 100.0),
        ec: u(8, 1.0),
        tds: u(10, 1.0),
        turb: u(12, 10.0),
        od: u(14, 100.0),
        irr: u(16, 10.0),
        nivel: s(18, 1000.0),
        lluvia: u(20, 10.0),
        bat: u(22, 1000.0),
        t_aire: s(24, 100.0),
        hr: u(26, 10.0),
        err: u16_en(28) as u32,
    })
}

// ------------------------------ JSON ----------------------------------

/// POST /api/v1/lecturas (alternativa JSON al formato binario).
#[derive(Debug, Deserialize)]
pub struct PaqueteJson {
    pub estacion: String,
    pub fw: Option<String>,
    pub muestras: Vec<Muestra>,
}

/// Diagnóstico de un sensor dentro del ping.
#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct DiagSensor {
    pub id: String,
    pub estado: String,
    pub valor: Option<f64>,
    pub crudo: Option<f64>,
    #[serde(default)]
    pub fallos: u32,
}

/// POST /api/v1/ping — estado de la estación y de cada sensor.
#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct Ping {
    pub estacion: String,
    pub fw: Option<String>,
    pub chip: Option<String>,
    pub ciclo: Option<u32>,
    pub ts: Option<i64>,
    pub hora_valida: Option<bool>,
    pub rssi: Option<i32>,
    pub heap: Option<u32>,
    pub fs_usado: Option<u64>,
    pub fs_total: Option<u64>,
    pub pendientes: Option<u64>,
    pub pila_rtc: Option<u32>,
    pub fallos_envio: Option<u32>,
    pub ultimo_envio_ok: Option<i64>,
    pub reset: Option<String>,
    pub bat: Option<f64>,
    #[serde(default)]
    pub sensores: Vec<DiagSensor>,
}

// ------------------------- Logs de errores ----------------------------

/// Evento de error enviado por la estación (POST /api/v1/logs). Ver main/logs.cpp.
#[derive(Debug, Deserialize, Serialize, Clone, PartialEq)]
pub struct EventoLog {
    /// epoch UTC; puede ser aproximada o 0 si la estación no tenía hora.
    pub ts: i64,
    pub codigo: String,
    #[serde(default)]
    pub dato: i64,
    #[serde(default)]
    pub aux: i64,
    pub sensor: Option<String>,
    pub valor: Option<f64>,
    /// Dirección del fallo en reinicios por excepción (hex).
    pub epc: Option<String>,
    pub extra: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct PaqueteLogs {
    pub estacion: String,
    pub eventos: Vec<EventoLog>,
}

/// Motivo de reinicio del ESP8266 (rst_info.reason).
pub fn motivo_reinicio(r: i64) -> &'static str {
    match r {
        0 => "encendido (corte de energía o batería agotada)",
        1 => "watchdog de hardware",
        2 => "excepción (crash del firmware)",
        3 => "watchdog de software",
        4 => "reinicio por software",
        5 => "despertar de deep sleep",
        6 => "reset externo (botón o pin RST)",
        _ => "desconocido",
    }
}

/// Reinicio causado por una falla del firmware.
pub fn es_crash(e: &EventoLog) -> bool {
    e.codigo == "reinicio" && matches!(e.dato, 1..=3)
}

/// true si el evento requiere atención inmediata.
pub fn log_critico(e: &EventoLog) -> bool {
    es_crash(e) || matches!(e.codigo.as_str(), "fs_fallo" | "pila_desbordada" | "memoria_llena")
}

/// Descripción legible de un evento.
pub fn describir_log(e: &EventoLog) -> String {
    let sensor = e.sensor.as_deref().unwrap_or("?");
    match e.codigo.as_str() {
        "reinicio" => {
            let mut s = format!("reinicio: {}", motivo_reinicio(e.dato));
            if e.dato == 2 {
                s += &format!(" · exccause {} en {}", e.aux, e.epc.as_deref().unwrap_or("?"));
            }
            s
        }
        "sensor_falla" => format!(
            "sensor {sensor} empezó a fallar ({}){}",
            match e.aux {
                1 => "sin respuesta",
                2 => "fuera de rango",
                _ => "estado desconocido",
            },
            e.valor.map(|v| format!(" · señal cruda {v:.4}")).unwrap_or_default()
        ),
        "sensor_recuperado" => format!("sensor {sensor} se recuperó tras {} lecturas fallidas", e.aux),
        "wifi_fallo" => format!("no se pudo conectar al WiFi (estado {})", e.aux),
        "ntp_fallo" => "no se pudo sincronizar la hora por NTP".into(),
        "subida_fallo" => format!(
            "falló la subida de datos (HTTP {}){}",
            e.aux,
            match e.aux {
                -1 => " · servidor inalcanzable",
                -2 => " · sin WiFi",
                -3 => " · memoria flash no disponible",
                _ => "",
            }
        ),
        "ping_fallo" => format!("falló el ping de monitoreo (HTTP {})", e.aux),
        "fs_fallo" => format!(
            "error de la memoria flash al {}",
            if e.dato == 0 { "montar el sistema de archivos" } else { "escribir" }
        ),
        "pila_desbordada" => "la pila RTC se desbordó: se perdió una medición".into(),
        "memoria_llena" => "memoria llena: se descartaron las mediciones más antiguas".into(),
        "bateria_baja" => format!(
            "batería baja{}: red suspendida, solo mediciones",
            e.valor.map(|v| format!(" ({v:.2} V)")).unwrap_or_default()
        ),
        "logs_perdidos" => format!("se perdieron {} eventos de log por falta de espacio", e.aux),
        otro => format!("evento {otro}"),
    }
}

// --------------------------- Catálogos --------------------------------

#[allow(dead_code)] // etiqueta y unidad documentan el catálogo para futuros reportes
pub struct Parametro {
    pub clave: &'static str,
    pub etiqueta: &'static str,
    pub unidad: &'static str,
    /// true: el valor diario es la suma (lluvia); false: promedio.
    pub acumulado: bool,
}

pub const PARAMETROS: &[Parametro] = &[
    Parametro { clave: "t_agua", etiqueta: "Temperatura del agua", unidad: "°C", acumulado: false },
    Parametro { clave: "ph", etiqueta: "pH", unidad: "", acumulado: false },
    Parametro { clave: "ec", etiqueta: "Conductividad", unidad: "µS/cm", acumulado: false },
    Parametro { clave: "tds", etiqueta: "Sólidos disueltos", unidad: "ppm", acumulado: false },
    Parametro { clave: "turb", etiqueta: "Turbidez", unidad: "NTU", acumulado: false },
    Parametro { clave: "od", etiqueta: "Oxígeno disuelto", unidad: "mg/L", acumulado: false },
    Parametro { clave: "irr", etiqueta: "Irradiancia", unidad: "W/m²", acumulado: false },
    Parametro { clave: "nivel", etiqueta: "Nivel del río", unidad: "m", acumulado: false },
    Parametro { clave: "lluvia", etiqueta: "Precipitación", unidad: "mm", acumulado: true },
    Parametro { clave: "bat", etiqueta: "Batería", unidad: "V", acumulado: false },
    Parametro { clave: "t_aire", etiqueta: "Temperatura del aire", unidad: "°C", acumulado: false },
    Parametro { clave: "hr", etiqueta: "Humedad relativa", unidad: "%", acumulado: false },
];

/// Bits de error (deben coincidir con ErrorBit en main/tipos.h).
pub const ERRORES: &[(u32, &str)] = &[
    (1 << 0, "ADS1115 de calidad no responde"),
    (1 << 1, "ADS1115 de campo no responde"),
    (1 << 2, "sensor de temperatura del agua sin lectura"),
    (1 << 3, "pH fuera de rango"),
    (1 << 4, "conductividad fuera de rango"),
    (1 << 5, "turbidez fuera de rango"),
    (1 << 6, "oxígeno disuelto fuera de rango"),
    (1 << 7, "sensor de nivel desconectado (lazo 4-20 mA abierto)"),
    (1 << 8, "contador del pluviómetro no responde"),
    (1 << 9, "hora estimada (sin reloj DS3231)"),
    (1 << 10, "la estación descartó registros antiguos por memoria llena"),
    (1 << 11, "datos simulados"),
    (1 << 12, "sensor de aire (SHT31) no responde"),
    (1 << 13, "pila RTC desbordada (falla de la memoria flash)"),
];

pub const ERR_HORA_APROX: u32 = 1 << 9;
pub const ERR_SIMULADO: u32 = 1 << 11;

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn crc16_vector_estandar() {
        assert_eq!(crc16(b"123456789"), 0x29B1);
    }

    fn registro_de_prueba() -> [u8; TAM_REGISTRO] {
        let mut b = [0u8; TAM_REGISTRO];
        let mut pon = |i: usize, v: u16| b[i..i + 2].copy_from_slice(&v.to_le_bytes());
        pon(4, 1825);                 // 18.25 °C
        pon(6, 712);                  // pH 7.12
        pon(8, 320);                  // 320 µS/cm
        pon(10, 160);
        pon(12, 125);                 // 12.5 NTU
        pon(14, 840);                 // 8.40 mg/L
        pon(16, 0xFFFF);              // irradiancia sin dato
        pon(18, (-150i16) as u16);    // -0.150 m
        pon(20, 4);                   // 0.4 mm
        pon(22, 12650);               // 12.65 V
        pon(24, 0x8000);              // aire sin dato
        pon(26, 0xFFFF);
        pon(28, 1 << 11);
        b[0..4].copy_from_slice(&1_796_965_200u32.to_le_bytes());
        let crc = crc16(&b[..30]);
        b[30..32].copy_from_slice(&crc.to_le_bytes());
        b
    }

    #[test]
    fn decodifica_registro() {
        let m = decodificar(&registro_de_prueba()).unwrap();
        assert_eq!(m.ts, 1_796_965_200);
        assert_eq!(m.t_agua, Some(18.25));
        assert_eq!(m.ph, Some(7.12));
        assert_eq!(m.irr, None);
        assert_eq!(m.nivel, Some(-0.15));
        assert_eq!(m.lluvia, Some(0.4));
        assert_eq!(m.bat, Some(12.65));
        assert_eq!(m.t_aire, None);
        assert_eq!(m.hr, None);
        assert_eq!(m.err, ERR_SIMULADO);
    }

    #[test]
    fn rechaza_registro_corrupto() {
        let mut b = registro_de_prueba();
        b[6] ^= 0x01;
        assert_eq!(decodificar(&b), Err(ErrorRegistro::Crc));
    }
}
