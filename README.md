# Reflow Oven

Toaster oven conversion to a reflow soldering oven with a custom controller PCB.

> [!CAUTION]
> **Risk of electric shock, fire and burns.** This project switches mains voltage and bypasses the oven's own thermostat.
>
> - **Prototype:** not certified, and the safety functions are not yet tested on real hardware. Build and use it at your own risk.
> - **Never leave it unattended,** and keep the emergency stop in reach.
> - **Do not rely on the software.** A failed solid-state relay can stay on, and then no firmware can switch the heater off.
> - Only work on the mains side if you are qualified to do so, and unplug it first.
>
> Read [Safety](#safety) before you build or use it.

## Goals

- Reliable lead-free reflow profiles (peak ~245°C)
- Thermocouple-based closed-loop temperature control
- Programmable profiles (preheat → soak → reflow → cooling)
- Safe operation (over-temperature protection, door interlock)

## Architecture

```
MAINS → [Emergency Stop] → [Electronics Box] → [Oven]
                                  │
                            ┌─────┴─────┐
                            │ Fuse 5 A  │──── short circuit
                            │ STB       │──── overheating, sensor bulb in oven chamber
                            │ SSR       │──── switches Live to oven elements
                            │ ESP32-S3  │──── WiFi web UI, PID control
                            │ MAX31855  │──── thermocouple into oven chamber
                            └───────────┘
```

## Components

| Component | Part | Role |
|-----------|------|------|
| Toaster oven | Severin TO-2052 (9L, 800W) | Heating chamber |
| Controller | ESP32-S3-DevKitC-1 | Profile management, PID control, WiFi web UI |
| SSR | Solid-state relay (available) | Switches mains to heating elements |
| Temperature sensor | MAX31855 + Type K thermocouple | Temperature sensing inside chamber (±2°C up to 1350°C) |
| Emergency stop | Mushroom-head switch | Mains kill switch |
| Fuse | T 5 A, 250 V, 5×20 mm ceramic, high breaking capacity | Protects the wires against a short circuit (oven: 800 W, about 3.5 A) |
| Thermal cutoff | Safety thermostat with manual reset (STB), 270–290 °C, 230 V AC, 16 A | Cuts the heater when the oven overheats, also with a failed SSR |
| Enclosure | Abzweigdose ~180×120mm | Houses ESP32 + SSR + PSU |
| Solder paste | Relife HW21 Sn63/Pb37 (183°C) | Primary paste |
| Solder paste | Sn42/Bi58 low-temp (138°C) | Alternative for heat-sensitive components |

## Wiring

> [!WARNING]
> Mains voltage can kill. Unplug the oven before opening it, and connect the oven chassis to earth.

```
MAINS (230V) ─── [Emergency Stop] ─── Kabelverschraubung into box
                                              │
  Live ── Fuse 5 A ── STB ── SSR input ── SSR output ── Oven thermal fuse (if present) ── Oven element (hot)
  Neutral ─────────────────────────────────────────── Oven element (neutral)
  Earth ───────────────────────────────────────────── Oven chassis

  SSR control (+) ──── ESP32 GPIO5
  SSR control (-) ──── ESP32 GND

  ESP32 3.3V ─── MAX31855 VCC    (red)
  ESP32 GND  ─── MAX31855 GND    (black)
  ESP32 GPIO17 ── MAX31855 CS    (brown)
  ESP32 GPIO18 ── MAX31855 SCK   (orange)
  ESP32 GPIO7 ── MAX31855 SO     (yellow)
  Type K thermocouple ── MAX31855 T+/T-

  ESP32 powered via USB (separate charger)
  Thermocouple wires through Kabelverschraubung into oven chamber
```

## Oven Modifications

> [!WARNING]
> Step 1 removes the oven's temperature control. Never bypass the thermal fuse, and fit the thermal cutoff from step 3.

1. Bypass (short) the built-in thermostat
2. Drill ~4mm hole for thermocouple wire, seal with Kapton tape
3. Fit the STB: sensor bulb in the chamber, away from the heating elements, switch body outside in a cooler place
4. Check whether the oven has a thermal fuse: a small metal cylinder in the live wire, often in a glass-fibre sleeve and marked with a temperature. Keep it in the heating circuit

### The two fuses

They protect against different things, so both are needed:

- **Overheating:** the STB opens when the chamber gets too hot, and stays off until it is reset by hand. It must trip above the software cutoff (250 °C). A 5 A fuse does not help here, because the current stays normal.
- **Short circuit:** the 5 A fuse blows when the current is too high. The circuit breaker of the house is sized for thicker wires.

An original thermal fuse is an extra layer. It may blow during reflow if its place gets hotter than before. If it does, find out why. Never bridge it or replace it with a higher rating.

The values are general recommendations. Compare them with the oven's rating plate and the datasheets of the parts.

## Firmware

Rust (esp-rs) firmware for ESP32-S3-DevKitC in `firmware/`.

### Modules

| File | Purpose |
|------|---------|
| `sensor.rs` | `TemperatureSensor` trait + MAX31855 thermocouple (SPI) |
| `max31855.rs` | Validity check for raw sensor frames |
| `pid.rs` | PID controller (output 0–100%) |
| `profile.rs` | Reflow profile state machine (Preheat→Soak→Reflow→Cooling) |
| `ssr.rs` | Slow PWM driver for solid-state relay |
| `web.rs` | HTTP server with live dashboard + JSON API |
| `main.rs` | WiFi, control loop (4 Hz), wires everything together |

### Wiring

```
GPIO17 (CS)  ── MAX31855 CS
GPIO18 (SCK) ── MAX31855 SCK
GPIO7 (MISO) ── MAX31855 DO

GPIO5        ── SSR input (+)
GND          ── SSR input (-)
```

### Build & Flash

```sh
# Prerequisites: mise (https://mise.jdx.dev)
make setup

# Build and flash (WiFi secrets sourced from ../home-assistant-config/esphome/secrets.sops.yaml):
make flash

# OTA update over WiFi (no USB needed):
make ota
```

### Web UI

Once running, open `http://reflow-oven.home/` in a browser. Endpoints:

![Web UI](docs/web-ui.png)

- `GET /` — dashboard with live temperature chart
- `GET /status` — JSON: `{temperature, target, duty_pct, phase, simulating, elapsed_s}`
- `GET /history` — JSON array of `{t, temp, target, phase}` points
- `POST /start` — begin reflow profile
- `POST /stop` — abort
- `POST /simulate` — toggle simulated sensor
- `POST /profile` — set profile (`sn63pb37` or `sn42bi58`)
- `POST /ota` — upload firmware binary for OTA update

## Status

🚧 **Prototype** — firmware scaffolded, hardware assembly pending.

## Safety

This design comes without any warranty, and you build and use it entirely at your own risk. The authors are not liable for any damage, to the maximum extent permitted by law. See section 5 of the [license](LICENSE).

### Before you build

- Have the mains wiring done or checked by a qualified person
- Connect the oven chassis to earth, and use a socket with a residual current device (RCD/FI)
- Keep mains and low-voltage wiring apart in the box, with strain relief on every cable
- Choose an SSR and heat sink that suit the oven's current. SSRs often fail in the "on" state
- Fit [both fuses](#the-two-fuses), and test that the STB really switches the heater off
- If the mains plug fits both ways round, use a two-pole emergency stop: live and neutral can be swapped

### Every time you use it

- Stay next to the oven, with the emergency stop in reach
- Set the oven's mechanical timer as a backup
- Place it on a surface that cannot burn, away from anything flammable, with a smoke detector and a fire extinguisher nearby
- Ventilate well: solder paste gives off harmful fumes, and some pastes contain lead
- Never use the oven for food again
- Unplug it when you are done. "Idle" in the web UI does not mean that it is safe to touch
- The web UI has no login: anyone on the network can start the oven. Never make it reachable from the internet

### Protection layers

The software layers can fail, and they do not replace the hardware layers.

| Layer | Protection |
|-------|-----------|
| Hardware | Emergency stop switch (mains kill) |
| Hardware | STB with manual reset, 270–290 °C (overheating, also with a failed SSR) |
| Hardware | Fuse T 5 A (short circuit) |
| Hardware | Oven thermal fuse, if present |
| Hardware | Oven mechanical timer (backup cutoff) |
| Software | Over-temperature >250°C → heater off |
| Software | Sensor broken (<-10°C or >300°C) → heater off |
| Software | Profile timeout >10 min → heater off |

## Open Questions

- [x] Which toaster oven? → Severin TO-2052 (9L, 800W, fits Granit 92×99.5mm and pedalboard 179×112mm)
- [x] Over-temperature safety cutoff (software watchdog)
- [ ] Does the Severin TO-2052 have a thermal fuse, where is it and what is its rating?
- [ ] Fit and test the STB and the 5 A fuse
- [x] PID tuning for chosen oven → Kp=1.5, Ki=0.005, Kd=15.0 with ramped targets
- [x] Replace NTC with MAX31855 + Type K thermocouple (NTC too inaccurate above 150°C)

## Related

- [Granit project](https://github.com/laenzlinger/granit) — the PCB this oven will reflow
- [df40c-jig](https://github.com/laenzlinger/df40c-jig) — alignment jig used during assembly

## License

[CERN Open Hardware Licence Version 2 - Permissive](https://ohwr.org/cern_ohl_p_v2.txt)
