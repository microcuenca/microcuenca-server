//! Base de datos SQLite: muestras, lotes recibidos, pings y comandos.
use crate::modelo::{EventoLog, Muestra, Ping};
use rusqlite::{params, Connection, OptionalExtension};

pub fn abrir(ruta: &str) -> rusqlite::Result<Connection> {
    let c = Connection::open(ruta)?;
    c.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA busy_timeout = 5000;
         CREATE TABLE IF NOT EXISTS muestras (
             estacion TEXT NOT NULL,
             ts       INTEGER NOT NULL,      -- epoch UTC (s)
             t_agua REAL, ph REAL, ec REAL, tds REAL, turb REAL, od REAL,
             irr REAL, nivel REAL, lluvia REAL, bat REAL, t_aire REAL, hr REAL,
             err      INTEGER NOT NULL DEFAULT 0,
             recibido INTEGER NOT NULL,
             PRIMARY KEY (estacion, ts)     -- idempotente: los reenvíos no duplican
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS lotes (
             id INTEGER PRIMARY KEY,
             estacion TEXT NOT NULL, recibido INTEGER NOT NULL, fw TEXT,
             indice INTEGER, registros INTEGER NOT NULL,
             nuevos INTEGER NOT NULL, duplicados INTEGER NOT NULL, rechazados INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_lotes ON lotes (estacion, recibido);
         CREATE TABLE IF NOT EXISTS pings (
             id INTEGER PRIMARY KEY,
             estacion TEXT NOT NULL, recibido INTEGER NOT NULL,
             bat REAL, pendientes INTEGER, rssi INTEGER,
             datos TEXT NOT NULL            -- ping completo (JSON)
         );
         CREATE INDEX IF NOT EXISTS idx_pings ON pings (estacion, recibido);
         CREATE TABLE IF NOT EXISTS logs (
             id INTEGER PRIMARY KEY,
             estacion TEXT NOT NULL, recibido INTEGER NOT NULL,
             ts INTEGER NOT NULL, codigo TEXT NOT NULL, dato INTEGER NOT NULL, aux INTEGER NOT NULL,
             sensor TEXT, valor REAL, epc TEXT, extra INTEGER
         );
         -- La estación reenvía si no recibe confirmación: no duplicar.
         CREATE UNIQUE INDEX IF NOT EXISTS uq_logs ON logs (estacion, ts, codigo, dato, aux);
         CREATE INDEX IF NOT EXISTS idx_logs ON logs (estacion, recibido);
         CREATE TABLE IF NOT EXISTS comandos (
             estacion TEXT PRIMARY KEY,
             forzar_envio INTEGER NOT NULL DEFAULT 0,
             pedido INTEGER
         );",
    )?;
    Ok(c)
}

#[derive(Debug, Default, serde::Serialize)]
pub struct ResultadoLote {
    /// Registros examinados (= enviados). La estación solo borra si coincide.
    pub procesados: usize,
    pub nuevos: usize,
    pub duplicados: usize,
    /// CRC del registro incorrecto o sin hora válida.
    pub rechazados: usize,
}

/// Hora válida: después de 2024-01-01 y no más de un día en el futuro.
pub fn hora_valida(ts: i64, ahora: i64) -> bool {
    (1_704_067_200..=ahora + 86_400).contains(&ts)
}

/// Inserta un lote ya decodificado. `invalidos` = registros con CRC incorrecto.
pub fn insertar_lote(
    c: &mut Connection,
    estacion: &str,
    fw: Option<&str>,
    indice: Option<i64>,
    muestras: &[Muestra],
    invalidos: usize,
    ahora: i64,
) -> rusqlite::Result<ResultadoLote> {
    let mut r = ResultadoLote { procesados: muestras.len() + invalidos, rechazados: invalidos, ..Default::default() };
    let tx = c.transaction()?;
    {
        let mut st = tx.prepare_cached(
            "INSERT OR IGNORE INTO muestras
             (estacion, ts, t_agua, ph, ec, tds, turb, od, irr, nivel, lluvia, bat, t_aire, hr, err, recibido)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        )?;
        for m in muestras {
            if !hora_valida(m.ts, ahora) {
                r.rechazados += 1;
                continue;
            }
            let n = st.execute(params![
                estacion, m.ts, m.t_agua, m.ph, m.ec, m.tds, m.turb, m.od, m.irr, m.nivel,
                m.lluvia, m.bat, m.t_aire, m.hr, m.err, ahora
            ])?;
            if n == 1 { r.nuevos += 1 } else { r.duplicados += 1 }
        }
    }
    tx.prepare_cached(
        "INSERT INTO lotes (estacion, recibido, fw, indice, registros, nuevos, duplicados, rechazados)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?
    .execute(params![
        estacion, ahora, fw, indice, r.procesados as i64, r.nuevos as i64, r.duplicados as i64, r.rechazados as i64
    ])?;
    tx.commit()?;
    Ok(r)
}

#[derive(Debug, Default, serde::Serialize)]
pub struct ResultadoLogs {
    pub procesados: usize,
    pub nuevos: usize,
}

/// Guarda eventos de error (idempotente).
pub fn insertar_logs(c: &mut Connection, estacion: &str, eventos: &[EventoLog], ahora: i64) -> rusqlite::Result<ResultadoLogs> {
    let mut r = ResultadoLogs { procesados: eventos.len(), nuevos: 0 };
    let tx = c.transaction()?;
    {
        let mut st = tx.prepare_cached(
            "INSERT OR IGNORE INTO logs (estacion, recibido, ts, codigo, dato, aux, sensor, valor, epc, extra)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )?;
        for e in eventos {
            r.nuevos += st.execute(params![
                estacion, ahora, e.ts, e.codigo, e.dato, e.aux, e.sensor, e.valor, e.epc, e.extra
            ])?;
        }
    }
    tx.commit()?;
    Ok(r)
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct LogGuardado {
    pub recibido: i64,
    #[serde(flatten)]
    pub evento: EventoLog,
    pub descripcion: String,
    pub critico: bool,
}

/// Logs de una estación, más recientes primero. `desde`: recibidos a partir de ese epoch.
pub fn logs(c: &Connection, estacion: &str, desde: i64, limite: u32) -> rusqlite::Result<Vec<LogGuardado>> {
    let mut st = c.prepare_cached(
        "SELECT recibido, ts, codigo, dato, aux, sensor, valor, epc, extra FROM logs
         WHERE estacion = ?1 AND recibido >= ?2 ORDER BY recibido DESC, ts DESC, id DESC LIMIT ?3",
    )?;
    let filas = st.query_map(params![estacion, desde, limite], |f| {
        let evento = EventoLog {
            ts: f.get(1)?,
            codigo: f.get(2)?,
            dato: f.get(3)?,
            aux: f.get(4)?,
            sensor: f.get(5)?,
            valor: f.get(6)?,
            epc: f.get(7)?,
            extra: f.get(8)?,
        };
        Ok(LogGuardado {
            recibido: f.get(0)?,
            descripcion: crate::modelo::describir_log(&evento),
            critico: crate::modelo::log_critico(&evento),
            evento,
        })
    })?;
    filas.collect()
}

/// Guarda el ping y devuelve (y limpia) el pedido de forzar envío.
pub fn registrar_ping(c: &mut Connection, p: &Ping, ahora: i64) -> rusqlite::Result<bool> {
    let tx = c.transaction()?;
    tx.prepare_cached("INSERT INTO pings (estacion, recibido, bat, pendientes, rssi, datos) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?
        .execute(params![
            p.estacion,
            ahora,
            p.bat,
            p.pendientes.map(|v| v as i64),
            p.rssi,
            serde_json::to_string(p).unwrap_or_default()
        ])?;
    let forzar: bool = tx
        .query_row("SELECT forzar_envio FROM comandos WHERE estacion = ?1", params![p.estacion], |f| f.get(0))
        .optional()?
        .unwrap_or(false);
    if forzar {
        tx.execute("UPDATE comandos SET forzar_envio = 0 WHERE estacion = ?1", params![p.estacion])?;
    }
    tx.commit()?;
    Ok(forzar)
}

pub fn pedir_envio(c: &Connection, estacion: &str, ahora: i64) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO comandos (estacion, forzar_envio, pedido) VALUES (?1, 1, ?2)
         ON CONFLICT(estacion) DO UPDATE SET forzar_envio = 1, pedido = ?2",
        params![estacion, ahora],
    )?;
    Ok(())
}

pub fn envio_pendiente(c: &Connection, estacion: &str) -> rusqlite::Result<bool> {
    Ok(c.query_row("SELECT forzar_envio FROM comandos WHERE estacion = ?1", params![estacion], |f| f.get(0))
        .optional()?
        .unwrap_or(false))
}

/// Muestras de una estación en [desde, hasta) (epoch UTC), ordenadas por hora.
pub fn muestras(c: &Connection, estacion: &str, desde: i64, hasta: i64) -> rusqlite::Result<Vec<Muestra>> {
    let mut st = c.prepare_cached(
        "SELECT ts, t_agua, ph, ec, tds, turb, od, irr, nivel, lluvia, bat, t_aire, hr, err
         FROM muestras WHERE estacion = ?1 AND ts >= ?2 AND ts < ?3 ORDER BY ts",
    )?;
    let filas = st.query_map(params![estacion, desde, hasta], |f| {
        Ok(Muestra {
            ts: f.get(0)?,
            t_agua: f.get(1)?,
            ph: f.get(2)?,
            ec: f.get(3)?,
            tds: f.get(4)?,
            turb: f.get(5)?,
            od: f.get(6)?,
            irr: f.get(7)?,
            nivel: f.get(8)?,
            lluvia: f.get(9)?,
            bat: f.get(10)?,
            t_aire: f.get(11)?,
            hr: f.get(12)?,
            err: f.get(13)?,
        })
    })?;
    filas.collect()
}

pub fn ultima_muestra(c: &Connection, estacion: &str) -> rusqlite::Result<Option<Muestra>> {
    let ts: Option<i64> = c
        .query_row("SELECT MAX(ts) FROM muestras WHERE estacion = ?1", params![estacion], |f| f.get(0))?;
    match ts {
        Some(t) => Ok(muestras(c, estacion, t, t + 1)?.into_iter().next()),
        None => Ok(None),
    }
}

/// Último contacto de cualquier tipo (lote, ping o logs).
pub fn ultimo_contacto(c: &Connection, estacion: &str) -> rusqlite::Result<Option<i64>> {
    c.query_row(
        "SELECT MAX(r) FROM (SELECT MAX(recibido) AS r FROM lotes WHERE estacion = ?1
                             UNION ALL SELECT MAX(recibido) FROM pings WHERE estacion = ?1
                             UNION ALL SELECT MAX(recibido) FROM logs WHERE estacion = ?1)",
        params![estacion],
        |f| f.get(0),
    )
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PingGuardado {
    pub recibido: i64,
    pub ping: Ping,
}

pub fn pings(c: &Connection, estacion: &str, limite: u32) -> rusqlite::Result<Vec<PingGuardado>> {
    let mut st = c.prepare_cached(
        "SELECT recibido, datos FROM pings WHERE estacion = ?1 ORDER BY recibido DESC, id DESC LIMIT ?2",
    )?;
    let filas = st.query_map(params![estacion, limite], |f| Ok((f.get::<_, i64>(0)?, f.get::<_, String>(1)?)))?;
    let mut v = Vec::new();
    for fila in filas {
        let (recibido, datos) = fila?;
        if let Ok(ping) = serde_json::from_str(&datos) {
            v.push(PingGuardado { recibido, ping });
        }
    }
    Ok(v)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn evento(ts: i64, codigo: &str, dato: i64) -> EventoLog {
        EventoLog { ts, codigo: codigo.into(), dato, aux: 0, sensor: None, valor: None, epc: None, extra: None }
    }

    #[test]
    fn logs_idempotentes_y_descritos() {
        let mut c = abrir(":memory:").unwrap();
        let ev = vec![evento(1_797_000_000, "reinicio", 2), evento(1_797_000_100, "wifi_fallo", 0)];
        let r = insertar_logs(&mut c, "E1", &ev, 1_797_000_200).unwrap();
        assert_eq!((r.procesados, r.nuevos), (2, 2));
        let r = insertar_logs(&mut c, "E1", &ev, 1_797_000_300).unwrap(); // reenvío
        assert_eq!((r.procesados, r.nuevos), (2, 0));
        let l = logs(&c, "E1", 0, 10).unwrap();
        assert_eq!(l.len(), 2);
        let crash = l.iter().find(|x| x.evento.codigo == "reinicio").unwrap();
        assert!(crash.critico);
        assert!(crash.descripcion.contains("excepción"));
    }
}
