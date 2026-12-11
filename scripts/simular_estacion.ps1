# Simula una estación: genera registros binarios de 32 B (igual que el firmware),
# los sube por lotes a /api/v1/lecturas.bin con CRC32 y envía un ping de monitoreo.
# Uso: .\scripts\simular_estacion.ps1 -Token <MC_TOKEN_E1> [-Url http://localhost:8080] [-Dias 3] [-Estacion E1] [-SensorFallando ph]
param(
    [Parameter(Mandatory = $true)][string]$Token,
    [string]$Url = "http://localhost:8080",
    [int]$Dias = 3,
    [string]$Estacion = "E1",
    [string]$SensorFallando = ""
)
$ErrorActionPreference = "Stop"

function Get-Crc16([byte[]]$b, [int]$n) {
    $crc = 0xFFFF
    for ($i = 0; $i -lt $n; $i++) {
        $crc = $crc -bxor ([int]$b[$i] -shl 8)
        for ($k = 0; $k -lt 8; $k++) {
            if ($crc -band 0x8000) { $crc = (($crc -shl 1) -bxor 0x1021) -band 0xFFFF } else { $crc = ($crc -shl 1) -band 0xFFFF }
        }
    }
    return $crc
}

# CRC-32 (IEEE) con enteros de 64 bits: en PowerShell 5.1 0xFFFFFFFF es -1 (Int32).
$poly = [int64]3988292384          # 0xEDB88320
$mask = [int64]4294967295          # 0xFFFFFFFF
$tablaCrc32 = [int64[]]::new(256)
for ($i = 0; $i -lt 256; $i++) {
    [int64]$c = $i
    for ($k = 0; $k -lt 8; $k++) { if ($c -band 1) { $c = $poly -bxor ($c -shr 1) } else { $c = $c -shr 1 } }
    $tablaCrc32[$i] = $c
}
function Get-Crc32([byte[]]$b) {
    [int64]$crc = $mask
    foreach ($x in $b) { $crc = $tablaCrc32[($crc -bxor $x) -band 0xFF] -bxor ($crc -shr 8) }
    return [uint32](($crc -bxor $mask) -band $mask)
}

function New-Registro([long]$ts, [hashtable]$v) {
    $ms = New-Object IO.MemoryStream 32
    $w = New-Object IO.BinaryWriter $ms
    $w.Write([uint32]$ts)
    $w.Write([int16][Math]::Round($v.t_agua * 100))
    $w.Write([uint16][Math]::Round($v.ph * 100))
    $w.Write([uint16]$v.ec)
    $w.Write([uint16]($v.ec / 2))
    $w.Write([uint16][Math]::Round($v.turb * 10))
    $w.Write([uint16][Math]::Round($v.od * 100))
    $w.Write([uint16][Math]::Round($v.irr * 10))
    $w.Write([int16][Math]::Round($v.nivel * 1000))
    $w.Write([uint16][Math]::Round($v.lluvia * 10))
    $w.Write([uint16][Math]::Round($v.bat * 1000))
    $w.Write([int16][Math]::Round($v.t_aire * 100))
    $w.Write([uint16][Math]::Round($v.hr * 10))
    $w.Write([uint16]2048)                           # ERR_SIMULADO
    $w.Flush()
    $b = $ms.ToArray()
    $crc = Get-Crc16 $b 30
    $w.Write([uint16]$crc)
    $w.Flush()
    return $ms.ToArray()
}

$encabezados = @{ Authorization = "Bearer $Token"; "X-Estacion" = $Estacion }

# ---- Registros cada 15 min
$ahora = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
$inicio = $ahora - $Dias * 86400
$registros = New-Object Collections.Generic.List[byte[]]
for ($ts = $inicio; $ts -lt $ahora; $ts += 900) {
    $h = ([DateTimeOffset]::FromUnixTimeSeconds($ts).AddHours(-6)).Hour
    $sol = [Math]::Max(0, [Math]::Sin(($h - 6) / 12 * [Math]::PI))
    $registros.Add((New-Registro $ts @{
        t_agua = 17 + 3 * $sol + (Get-Random -Min -20 -Max 20) / 100
        ph     = 7.2 + (Get-Random -Min -15 -Max 15) / 100
        ec     = 320 + (Get-Random -Min -30 -Max 30)
        turb   = 12 + (Get-Random -Min 0 -Max 80) / 10
        od     = 8.4 - 0.8 * $sol
        irr    = 950 * $sol * (Get-Random -Min 60 -Max 100) / 100
        nivel  = 0.45 + (Get-Random -Min -5 -Max 5) / 100
        lluvia = $(if ((Get-Random -Max 10) -lt 1) { 0.2 * (Get-Random -Min 1 -Max 15) } else { 0 })
        bat    = 12.6 + 0.4 * $sol
        t_aire = 16 + 9 * $sol
        hr     = 80 - 25 * $sol
    }))
}

# ---- Subida por lotes de 128 (como el firmware)
$lote = 128
for ($i = 0; $i -lt $registros.Count; $i += $lote) {
    $n = [Math]::Min($lote, $registros.Count - $i)
    $cuerpo = New-Object byte[] ($n * 32)
    for ($k = 0; $k -lt $n; $k++) { [Array]::Copy($registros[$i + $k], 0, $cuerpo, $k * 32, 32) }
    $h = $encabezados.Clone()
    $h["X-Registros"] = "$n"; $h["X-Indice"] = "$i"; $h["X-Fw"] = "simulador"
    $h["X-CRC32"] = (Get-Crc32 $cuerpo).ToString("x8")
    $r = Invoke-RestMethod -Method Post -Uri "$Url/api/v1/lecturas.bin" -Headers $h `
        -ContentType "application/octet-stream" -Body $cuerpo
    Write-Host ("Lote {0}: procesados {1}, nuevos {2}, duplicados {3}, rechazados {4}" -f ($i / $lote + 1), $r.procesados, $r.nuevos, $r.duplicados, $r.rechazados)
    if ($r.procesados -ne $n) { throw "El servidor no confirmó el lote completo" }
}

# ---- Ping de monitoreo con el estado de cada sensor
$ids = "t_agua", "ph", "ec", "turb", "od", "irr", "nivel", "lluvia", "bat", "aire", "reloj"
$sensores = foreach ($id in $ids) {
    if ($id -eq $SensorFallando) { @{ id = $id; estado = "sin_respuesta"; valor = $null; crudo = $null; fallos = 5 } }
    else { @{ id = $id; estado = "simulado"; valor = 1.0; crudo = 1.0; fallos = 0 } }
}
$ping = @{
    estacion = $Estacion; fw = "simulador"; chip = "pc"; ciclo = $registros.Count; ts = $ahora
    hora_valida = $true; rssi = -61; heap = 31000; fs_usado = 16384; fs_total = 2072576
    pendientes = 0; pila_rtc = 3; fallos_envio = 0; ultimo_envio_ok = $ahora; reset = "Deep-Sleep Wake"
    bat = 12.7; sensores = @($sensores)
} | ConvertTo-Json -Depth 4 -Compress
$r = Invoke-RestMethod -Method Post -Uri "$Url/api/v1/ping" -Headers $encabezados `
    -ContentType "application/json" -Body ([Text.Encoding]::UTF8.GetBytes($ping))
Write-Host "Ping: forzar_envio = $($r.forzar_envio)"
Write-Host "Listo. Panel en $Url"
