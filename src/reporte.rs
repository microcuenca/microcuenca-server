//! Panel HTML (sin JavaScript ni recursos externos).
use crate::analisis::{Alerta, Gravedad, ResumenDia};
use crate::config::Estacion;
use crate::db::{LogGuardado, PingGuardado};
use chrono::{DateTime, FixedOffset};

pub struct VistaEstacion<'a> {
    pub estacion: &'a Estacion,
    pub ultimo_contacto: Option<i64>,
    pub ping: Option<PingGuardado>,
    pub envio_pedido: bool,
    pub alertas: Vec<Alerta>,
    /// Últimos eventos de error (más recientes primero).
    pub logs: Vec<LogGuardado>,
    pub dias: Vec<ResumenDia>,
}

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn num(v: Option<f64>, dec: usize) -> String {
    v.map(|x| format!("{x:.dec$}")).unwrap_or_else(|| "—".into())
}

const ESTILO: &str = "
:root{color-scheme:light dark;--fondo:#f7f7f5;--tarjeta:#fff;--texto:#1d1d1b;--suave:#6b6b66;--borde:#e2e2dd;
--critico:#b3261e;--aviso:#8a5a00;--ok:#2e6b3a}
@media(prefers-color-scheme:dark){:root{--fondo:#161615;--tarjeta:#1f1f1d;--texto:#ececea;--suave:#a3a39e;--borde:#33332f;
--critico:#f2b8b5;--aviso:#f0c674;--ok:#9fd3a8}}
*{box-sizing:border-box}body{margin:0;font:15px/1.5 system-ui,sans-serif;background:var(--fondo);color:var(--texto)}
main{max-width:1200px;margin:0 auto;padding:24px}h1{font-size:22px;margin:0 0 4px}h2{font-size:18px;margin:0}
h3{font-size:14px;margin:16px 0 6px;color:var(--suave);font-weight:600}
.sub{color:var(--suave);margin:0 0 24px}section{background:var(--tarjeta);border:1px solid var(--borde);border-radius:10px;padding:20px;margin-bottom:20px}
.cab{display:flex;flex-wrap:wrap;gap:8px 24px;align-items:baseline;margin-bottom:12px}.meta{color:var(--suave);font-size:13px}
ul.al{list-style:none;padding:0;margin:0 0 8px}ul.al li{padding:3px 0}.c{color:var(--critico)}.a{color:var(--aviso)}.ok{color:var(--ok)}
.tabla{overflow-x:auto}table{border-collapse:collapse;width:100%;font-size:13px;font-variant-numeric:tabular-nums}
th,td{padding:6px 8px;border-bottom:1px solid var(--borde);text-align:right;white-space:nowrap}th:first-child,td:first-child{text-align:left}
th{color:var(--suave);font-weight:600}a{color:inherit}.enl{font-size:13px;margin-top:12px;color:var(--suave)}
button{font:inherit;font-size:13px;padding:4px 10px;border:1px solid var(--borde);border-radius:6px;background:var(--fondo);color:var(--texto);cursor:pointer}
form.linea{display:inline;margin-left:8px}input{font:inherit;padding:8px;border:1px solid var(--borde);border-radius:6px;width:100%;max-width:420px;background:var(--fondo);color:var(--texto)}";

fn cabecera(titulo: &str) -> String {
    format!(
        "<!DOCTYPE html><html lang=\"es\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta name=\"robots\" content=\"noindex\"><title>{}</title><style>{ESTILO}</style></head><body><main>",
        esc(titulo)
    )
}

pub fn pagina_acceso(error: bool) -> String {
    let mut h = cabecera("Microcuenca · Acceso");
    h += "<h1>Monitoreo de la microcuenca</h1><p class=\"sub\">Ingresa el token de acceso al panel.</p><section>";
    if error {
        h += "<p class=\"c\">Token incorrecto.</p>";
    }
    h += "<form method=\"post\" action=\"/acceso\"><input type=\"password\" name=\"token\" autocomplete=\"current-password\" \
          placeholder=\"MC_API_TOKEN\" required autofocus> <button type=\"submit\">Entrar</button></form></section></main></body></html>";
    h
}

pub fn pagina(vistas: &[VistaEstacion], tz: &FixedOffset, generado: i64) -> String {
    let hora = |ts: i64| {
        DateTime::from_timestamp(ts, 0)
            .map(|d| d.with_timezone(tz).format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_default()
    };
    let mut h = cabecera("Microcuenca · Panel de estaciones");
    h.reserve(48_000);
    h += "<h1>Monitoreo de la microcuenca</h1>";
    h += &format!(
        "<p class=\"sub\">Generado {} (hora local). Valores diarios: promedio; lluvia: suma. · <a href=\"/salir\">Salir</a></p>",
        hora(generado)
    );

    for v in vistas {
        let e = v.estacion;
        let id = esc(&e.id);
        h += "<section><div class=\"cab\">";
        h += &format!("<h2>{id} · {}</h2>", esc(&e.nombre));
        let mut meta = Vec::new();
        if let Some(a) = e.altitud_m { meta.push(format!("altitud {a:.0} m")); }
        if let (Some(la), Some(lo)) = (e.latitud, e.longitud) { meta.push(format!("{la:.5}, {lo:.5}")); }
        match v.ultimo_contacto {
            Some(r) => meta.push(format!("último contacto {}", hora(r))),
            None => meta.push("sin contacto".into()),
        }
        if let Some(p) = &v.ping {
            if let Some(r) = p.ping.rssi { meta.push(format!("señal {r} dBm")); }
            if let Some(fw) = &p.ping.fw { meta.push(format!("fw {}", esc(fw))); }
        }
        h += &format!("<span class=\"meta\">{}</span>", meta.join(" · "));
        if v.envio_pedido {
            h += "<span class=\"meta\">Envío solicitado: se hará en el próximo ping</span>";
        } else {
            h += &format!(
                "<form class=\"linea\" method=\"post\" action=\"/api/v1/estaciones/{id}/forzar-envio\">\
                 <button type=\"submit\" title=\"La estación subirá sus datos pendientes en el próximo ping\">Pedir envío</button></form>"
            );
        }
        h += "</div><ul class=\"al\">";
        if v.alertas.is_empty() {
            h += "<li class=\"ok\">✓ Sin alertas</li>";
        }
        for a in &v.alertas {
            let (cl, ic) = if a.gravedad == Gravedad::Critica { ("c", "▲ Crítico") } else { ("a", "● Aviso") };
            h += &format!("<li class=\"{cl}\"><strong>{ic}:</strong> {}</li>", esc(&a.mensaje));
        }
        h += "</ul>";

        // ---- Auditoría por sensor (último ping)
        if let Some(pg) = &v.ping {
            let p = &pg.ping;
            h += &format!(
                "<h3>Sensores · ping {} · batería {} V · {} registros pendientes · memoria {} </h3>",
                hora(pg.recibido),
                num(p.bat, 2),
                p.pendientes.map(|x| x.to_string()).unwrap_or_else(|| "—".into()),
                match (p.fs_usado, p.fs_total) {
                    (Some(u), Some(t)) if t > 0 => format!("{:.0} %", u as f64 * 100.0 / t as f64),
                    _ => "—".into(),
                }
            );
            h += "<div class=\"tabla\"><table><thead><tr><th>Sensor</th><th>Estado</th><th>Valor</th>\
                  <th>Señal cruda</th><th>Fallos seguidos</th></tr></thead><tbody>";
            for d in &p.sensores {
                let cl = match d.estado.as_str() {
                    "ok" | "simulado" => "ok",
                    "no_instalado" => "meta",
                    _ => "c",
                };
                h += &format!(
                    "<tr><td>{}</td><td class=\"{cl}\">{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                    esc(&d.id),
                    esc(&d.estado.replace('_', " ")),
                    num(d.valor, 3),
                    num(d.crudo, 4),
                    d.fallos
                );
            }
            h += "</tbody></table></div>";
        }

        // ---- Registro de errores enviado por la estación
        h += "<h3>Registro de errores de la estación</h3>";
        if v.logs.is_empty() {
            h += "<p class=\"meta\">Sin eventos registrados.</p>";
        } else {
            h += "<div class=\"tabla\"><table><thead><tr><th>Hora del evento</th><th>Recibido</th><th>Evento</th></tr></thead><tbody>";
            for l in &v.logs {
                // Hora del evento: si la estación no tenía hora, se muestra la de recepción.
                let cuando = if l.evento.ts >= 1_704_067_200 { hora(l.evento.ts) } else { format!("{} (aprox.)", hora(l.recibido)) };
                let cl = if l.critico { "c" } else if l.evento.codigo == "sensor_recuperado" { "ok" } else { "a" };
                h += &format!(
                    "<tr><td>{}</td><td>{}</td><td class=\"{cl}\" style=\"text-align:left;white-space:normal\">{}</td></tr>",
                    cuando,
                    hora(l.recibido),
                    esc(&l.descripcion)
                );
            }
            h += "</tbody></table></div>";
        }

        // ---- Resumen diario
        h += "<h3>Últimos 14 días</h3>";
        if v.dias.is_empty() {
            h += "<p class=\"meta\">Sin datos en el periodo.</p>";
        } else {
            h += "<div class=\"tabla\"><table><thead><tr><th>Fecha</th><th>Muestras</th>\
                  <th>T agua °C</th><th>T aire °C</th><th>HR %</th><th>pH (mín–máx)</th><th>EC µS/cm</th><th>Turbidez NTU</th>\
                  <th>OD mg/L (mín)</th><th>Radiación MJ/m²</th><th>Lluvia mm</th><th>Nivel m</th>\
                  <th>Caudal m³/s</th><th>Batería mín V</th></tr></thead><tbody>";
            for d in v.dias.iter().rev() {
                let ph = d.var("ph");
                let od = d.var("od");
                h += &format!(
                    "<tr><td>{}</td><td>{} ({:.0} %)</td><td>{}</td><td>{}</td><td>{}</td><td>{} ({}–{})</td><td>{}</td><td>{}</td>\
                     <td>{} ({})</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                    d.fecha,
                    d.n_muestras,
                    d.completitud * 100.0,
                    num(d.diario("t_agua"), 1),
                    num(d.diario("t_aire"), 1),
                    num(d.diario("hr"), 0),
                    num(d.diario("ph"), 2),
                    num(ph.and_then(|x| x.minimo), 2),
                    num(ph.and_then(|x| x.maximo), 2),
                    num(d.diario("ec"), 0),
                    num(d.diario("turb"), 1),
                    num(d.diario("od"), 2),
                    num(od.and_then(|x| x.minimo), 2),
                    num(d.radiacion_mj_m2, 1),
                    num(d.diario("lluvia"), 1),
                    num(d.diario("nivel"), 3),
                    num(d.caudal_m3s, 3),
                    num(d.var("bat").and_then(|x| x.minimo), 2),
                );
            }
            h += "</tbody></table></div>";
        }
        h += &format!(
            "<p class=\"enl\">Descargas: <a href=\"/api/v1/muestras.csv?estacion={id}\">muestras (CSV)</a> · \
             WEAP: <a href=\"/api/v1/weap.csv?estacion={id}&variable=caudal\">caudal</a>, \
             <a href=\"/api/v1/weap.csv?estacion={id}&variable=lluvia\">lluvia</a>, \
             <a href=\"/api/v1/weap.csv?estacion={id}&variable=t_aire\">temperatura del aire</a>, \
             <a href=\"/api/v1/weap.csv?estacion={id}&variable=hr\">humedad</a>, \
             <a href=\"/api/v1/weap.csv?estacion={id}&variable=radiacion\">radiación</a>, \
             <a href=\"/api/v1/weap.csv?estacion={id}&variable=fraccion_sol\">fracción de sol</a> · \
             <a href=\"/api/v1/diario?estacion={id}\">JSON diario</a> · \
             <a href=\"/api/v1/estaciones/{id}/pings\">historial de pings</a> · \
             <a href=\"/api/v1/estaciones/{id}/logs\">logs de errores</a></p>"
        );
        h += "</section>";
    }
    h += "</main></body></html>";
    h
}
