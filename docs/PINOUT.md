# Asignación de pines y conexiones del PCB — Estación de monitoreo (v0.2)

Placa de control: **NodeMCU v3 (ESP8266 / ESP-12E)**. Esta asignación es la misma que usa el firmware en `main/config.h`; si se cambia un pin, cambiar los dos.

## 1. Pines del ESP8266

| Pin NodeMCU | GPIO | Función | Notas para el PCB |
|---|---|---|---|
| D0 | 16 | **Puente a RST** (despertar de deep sleep) | Pista D0 → RST con resistencia 470 Ω–1 kΩ. Poner un jumper para poder quitarlo al programar. |
| D1 | 5 | I2C SCL | Pull-up 4.7 kΩ a 3.3 V (una sola vez en el bus) |
| D2 | 4 | I2C SDA | Pull-up 4.7 kΩ a 3.3 V |
| D3 | 0 | Libre (reservado) | Pin de arranque (FLASH). No conectar cargas que lo bajen al encender. |
| D4 | 2 | LED de estado (LED integrado) | Pin de arranque, debe estar en ALTO al encender. Solo LED. |
| D5 | 14 | Bus OneWire (DS18B20) | Pull-up 4.7 kΩ a 3.3 V. Admite varias sondas en el mismo bus. |
| D6 | 12 | Pulsos de caudal YF-201 | Solo banco de pruebas. En campo queda libre. |
| D7 | 13 | Habilita riel de 5 V de sensores | Maneja el MOSFET del riel 5V_SENS (ver sección 3) |
| D8 | 15 | Habilita boost de 12 V del sensor de nivel | **Pull-down 10 kΩ obligatorio**: GPIO15 debe estar en BAJO al arrancar |
| A0 | ADC | Reservado | 0–3.3 V en NodeMCU. Sin uso (todo lo analógico va al ADS1115). |
| RX/TX | 3/1 | Serie USB (depuración) | Dejar un conector de 3 pines (TX, RX, GND) para depurar en campo |
| RST | — | Reset | Botón de reset accesible con la caja abierta |

## 2. Bus I2C (D1/D2)

| Dispositivo | Dirección | Configuración |
|---|---|---|
| ADS1115 #1 «calidad» | 0x48 | ADDR → GND |
| ADS1115 #2 «campo» | 0x49 | ADDR → VDD |
| PCF8583 (contador del pluviómetro) | 0x50 | A0 → GND |
| DS3231 (reloj) | 0x68 | La EEPROM AT24C32 del módulo usa 0x57 |
| SHT31 (temperatura y humedad del aire) | 0x44 | ADDR → GND. Dentro de un protector de radiación (WEAP) |

Los dos ADS1115 van alimentados a **3.3 V** (VDD). Ninguna entrada puede pasar de VDD + 0.3 V.

### ADS1115 #1 — calidad de agua (0x48), entradas simples, ganancia ±4.096 V

| Canal | Sensor | Acondicionamiento |
|---|---|---|
| A0 | pH (PH-4502C, salida 0–5 V) | Divisor 10 kΩ / 20 kΩ (factor 1.5) + capacitor de 100 nF a GND |
| A1 | EC / TDS | Divisor 10 kΩ / 20 kΩ + 100 nF |
| A2 | Turbidez | Divisor 10 kΩ / 20 kΩ + 100 nF |
| A3 | Oxígeno disuelto | Divisor 10 kΩ / 20 kΩ + 100 nF |

### ADS1115 #2 — campo (0x49)

| Canal | Sensor | Acondicionamiento |
|---|---|---|
| A0 (+) / A1 (−) | Piranómetro, entrada **diferencial**, ganancia ±0.512 V | Directo, par trenzado blindado; malla a GND solo en el PCB |
| A2 | Nivel 4–20 mA | Resistencia shunt **150 Ω 0.1 %** a GND → 0.6–3.0 V. Diodo TVS en la entrada. |
| A3 | Voltaje de batería (12 V) | Divisor 100 kΩ / 22 kΩ (1 %) + 100 nF |

## 3. Alimentación

```
Panel solar ─► Controlador de carga MPPT ─► Batería 12 V LiFePO4
                                               │
                                               ├─► Buck 12V→5V (bajo consumo en reposo) ─► VIN NodeMCU
                                               │                                    └─► MOSFET (D7) ─► 5V_SENS: pH, EC, turbidez, OD
                                               ├─► Boost/directo 12–24 V (D8) ─► lazo 4–20 mA del sensor de nivel
                                               └─► Divisor ─► ADS #2 A3 (medir batería)
3.3 V del NodeMCU ─► ADS1115 x2, DS3231, PCF8583, DS18B20, pull-ups I2C
```

- **Conmutación de sensores en el lado positivo (high-side):** MOSFET canal P (p. ej. AO3401) entre 5 V y 5V_SENS, con la compuerta manejada por un MOSFET N (2N7002) desde D7. No cortar el GND de los sensores analógicos porque se pierde la referencia.
- El DS3231 lleva su pila CR2032 para conservar la hora.
- El PCF8583 se alimenta del 3.3 V permanente, para que cuente la lluvia aunque el ESP duerma.
- **Consumo:** la placa NodeMCU no es de bajo consumo, porque su regulador AMS1117 y el CH340 gastan varios mA incluso en deep sleep. Para la versión de campo conviene soldar un módulo ESP-12 (o ESP32) directamente en el PCB, con un regulador de baja corriente en reposo (MCP1700 o HT7333).

## 4. Conectores de las sondas

Cada sonda lleva su **propio conector sellado** (aviación GX16 o M12 IP67), para poder cambiar una sonda que se llevó la corriente sin desmontar el PCB.

| Conector | Pines |
|---|---|
| J1 pH | Coaxial BNC del electrodo al módulo PH-4502C (dentro de la caja); el módulo va en el PCB |
| J2 EC/TDS | 2 o 3 pines según la sonda |
| J3 Turbidez | 5V_SENS, GND, señal |
| J4 OD | BNC o 2 pines según la sonda; la tarjeta de acondicionamiento va dentro de la caja |
| J5 Temperatura del agua (DS18B20) | 3.3 V, GND, datos |
| J6 Piranómetro | señal +, señal −, malla |
| J7 Nivel 4–20 mA | +12–24 V del lazo, retorno (a la shunt) |
| J8 Pluviómetro | 2 pines (contacto reed) hacia la entrada del PCF8583, con pull-up y filtro RC antirrebote |
| J9 Panel solar / J10 Batería | Bornera con fusible |

**Protección:** diodo TVS en cada entrada con cable largo (nivel, pluviómetro, piranómetro). Separar el plano de tierra analógico del digital y unirlos en un solo punto cerca de los ADS1115. Mantener las pistas de pH lejos de la antena WiFi y del convertidor buck.

## 5. Nota para WEAP

- WEAP usa la **temperatura del aire**, no la del agua. El firmware ya lee un SHT31 (temperatura y humedad del aire, I2C 0x44), que debe ir dentro de un protector de radiación.
- La **nubosidad** no se mide directamente. El servidor la estima como fracción de sol n/N, a partir de la irradiancia medida, la latitud y la fecha (método FAO-56 con Angström).
- La **altitud** es un dato fijo de cada estación y se registra en `servidor/config.toml`.
