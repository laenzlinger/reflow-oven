mod led;
mod max31855;
mod pid;
mod profile;
mod sensor;
mod ssr;
mod web;

use anyhow::Result;
use esp_idf_svc::hal::gpio::PinDriver;
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::http::Method;
use esp_idf_svc::wifi::{BlockingWifi, ClientConfiguration, Configuration, EspWifi};
use esp_idf_svc::{eventloop::EspSystemEventLoop, nvs::EspDefaultNvsPartition};
use log::info;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use pid::Pid;
use profile::{Phase, Profile, ProfileRunner};
use sensor::{Max31855, SimulatedSensor, TemperatureSensor};
use ssr::Ssr;
use web::{History, OvenState, SharedHistory, SharedState};

const WIFI_SSID: &str = env!("WIFI_SSID");
const WIFI_PASS: &str = env!("WIFI_PASS");

fn main() -> Result<()> {
    esp_idf_svc::sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();

    let peripherals = Peripherals::take()?;
    let sysloop = EspSystemEventLoop::take()?;
    let nvs = EspDefaultNvsPartition::take()?;

    // Status LED (NeoPixel on GPIO48) - purple = connecting
    let mut status_led = led::StatusLed::new(peripherals.pins.gpio48)?;
    let _ = status_led.set_color(15, 0, 15); // purple = connecting WiFi

    // WiFi
    let mut wifi = BlockingWifi::wrap(
        EspWifi::new(peripherals.modem, sysloop.clone(), Some(nvs))?,
        sysloop,
    )?;
    wifi.set_configuration(&Configuration::Client(ClientConfiguration {
        ssid: WIFI_SSID.try_into().unwrap(),
        password: WIFI_PASS.try_into().unwrap(),
        ..Default::default()
    }))?;
    // Set hostname before DHCP so router sees it
    {
        use esp_idf_svc::handle::RawHandle;
        let hostname = std::ffi::CString::new("reflow-oven").unwrap();
        unsafe {
            esp_idf_svc::sys::esp_netif_set_hostname(
                wifi.wifi().sta_netif().handle(),
                hostname.as_ptr(),
            );
        }
    }
    wifi.start()?;
    wifi.connect()?;
    wifi.wait_netif_up()?;
    unsafe { esp_idf_svc::sys::esp_wifi_set_ps(esp_idf_svc::sys::wifi_ps_type_t_WIFI_PS_NONE); }
    let ip = wifi.wifi().sta_netif().get_ip_info()?.ip;
    info!("WiFi connected, IP: {} (hostname: reflow-oven)", ip);
    status_led.update(Phase::Idle); // blue = connected

    // Shared state
    let state: SharedState = Arc::new(Mutex::new(OvenState::default()));
    let history: SharedHistory = Arc::new(Mutex::new(History::new()));
    let cmd: Arc<Mutex<Option<Cmd>>> = Arc::new(Mutex::new(None));

    // Web server
    let mut server = web::start_server(state.clone(), history.clone())?;
    let cmd_start = cmd.clone();
    server.fn_handler("/start", Method::Post, move |req| {
        *cmd_start.lock().unwrap() = Some(Cmd::Start);
        req.into_ok_response().map(|_| ())
    })?;
    let cmd_stop = cmd.clone();
    server.fn_handler("/stop", Method::Post, move |req| {
        *cmd_stop.lock().unwrap() = Some(Cmd::Stop);
        req.into_ok_response().map(|_| ())
    })?;
    let cmd_sim = cmd.clone();
    server.fn_handler("/simulate", Method::Post, move |req| {
        *cmd_sim.lock().unwrap() = Some(Cmd::ToggleSimulate);
        req.into_ok_response().map(|_| ())
    })?;
    let cmd_profile = cmd.clone();
    server.fn_handler("/profile", Method::Post, move |mut req| {
        let mut buf = [0u8; 32];
        let len = req.read(&mut buf).unwrap_or(0);
        let name = std::str::from_utf8(&buf[..len]).unwrap_or("");
        let profile_cmd = match name {
            "sn42bi58" => Some(Cmd::SetProfile(Profile::sn42_bi58())),
            "sac305" => Some(Cmd::SetProfile(Profile::sac305())),
            _ => Some(Cmd::SetProfile(Profile::sn63_pb37())),
        };
        *cmd_profile.lock().unwrap() = profile_cmd;
        req.into_ok_response().map(|_| ())
    })?;

    // Sensor (MAX31855 thermocouple via hardware SPI)
    // Pins: GPIO18=SCK, GPIO7=MISO(DO), GPIO17=CS, GPIO9=MOSI(dummy/unused)
    use esp_idf_svc::hal::spi::{SpiDeviceDriver, SpiDriver, SpiDriverConfig, config::Config as SpiConfig};
    use esp_idf_svc::hal::units::Hertz;
    let spi_driver = SpiDriver::new(
        peripherals.spi2,
        peripherals.pins.gpio18,  // SCK
        peripherals.pins.gpio9,   // MOSI (dummy, MAX31855 is read-only)
        Some(peripherals.pins.gpio7),  // MISO (DO from MAX31855)
        &SpiDriverConfig::default(),
    )?;
    let spi_config = SpiConfig::default().baudrate(Hertz(1_000_000));
    let spi_device = SpiDeviceDriver::new(spi_driver, Some(peripherals.pins.gpio17), &spi_config)?;
    let mut real_sensor = Max31855::new(spi_device);
    let mut sim_sensor = SimulatedSensor::new();
    let mut simulating = false;

    // SSR on GPIO5
    let ssr_pin = PinDriver::output(peripherals.pins.gpio5)?;
    let mut ssr = Ssr::new(ssr_pin, 2000);

    // PID controller
    let mut pid = Pid::new(1.5, 0.005, 15.0);

    // Profile
    let mut runner = ProfileRunner::new(Profile::default());

    // Control loop (~4 Hz)
    let dt = 0.25_f32;
    let mut elapsed_s: f32 = 0.0;
    let mut time_above_liquidus: f32 = 0.0;
    let mut last_phase = Phase::Idle;
    loop {
        let now = Instant::now();

        // Handle commands
        if let Some(c) = cmd.lock().unwrap().take() {
            match c {
                Cmd::Start => {
                    runner.start();
                    pid.reset();
                    sim_sensor = SimulatedSensor::new();
                    elapsed_s = 0.0;
                    time_above_liquidus = 0.0;
                    history.lock().unwrap().clear();
                }
                Cmd::Stop => {
                    runner.stop();
                    pid.reset();
                    ssr.set_duty(0.0);
                    ssr.tick();
                }
                Cmd::ToggleSimulate => {
                    // Stop first, so a simulated run never continues on the real heater.
                    runner.stop();
                    pid.reset();
                    simulating = !simulating;
                }
                Cmd::SetProfile(p) => {
                    runner = ProfileRunner::new(p);
                }
            }
        }

        // Read temperature
        let temp = if simulating {
            sim_sensor.tick(dt);
            sim_sensor.read_celsius().unwrap_or(0.0)
        } else {
            match real_sensor.read_celsius() {
                Ok(t) => {
                    state.lock().unwrap().sensor_error = None;
                    t
                }
                Err(e) => {
                    state.lock().unwrap().sensor_error = Some(format!("{e}"));
                    state.lock().unwrap().internal_temp = real_sensor.internal_celsius();
                    // No reading means no heat. Stop the profile and drive the SSR low now:
                    // the duty update and ssr.tick() below are skipped by the `continue`.
                    runner.stop();
                    pid.reset();
                    ssr.set_duty(0.0);
                    ssr.tick();
                    {
                        let mut s = state.lock().unwrap();
                        s.phase = runner.phase;
                        s.duty_pct = 0.0;
                    }
                    std::thread::sleep(Duration::from_millis(250).saturating_sub(now.elapsed()));
                    continue;
                }
            }
        };
        let internal_temp = if simulating {
            sim_sensor.internal_celsius()
        } else {
            real_sensor.internal_celsius()
        };

        // Update profile state machine
        runner.update(temp, dt);

        // PID
        let mut duty = if runner.phase == Phase::Idle || runner.phase == Phase::Done {
            0.0
        } else {
            pid.set_target(runner.target_temperature());
            pid.update(temp, dt)
        };

        // Over-temperature watchdog
        const MAX_SAFE_TEMP: f32 = 250.0;
        const MIN_SANE_TEMP: f32 = -10.0;
        const MAX_SANE_TEMP: f32 = 300.0;
        const MAX_PROFILE_DURATION_S: f32 = 600.0; // 10 minutes
        if temp > MAX_SAFE_TEMP || temp < MIN_SANE_TEMP || temp > MAX_SANE_TEMP {
            duty = 0.0;
            runner.stop();
            pid.reset();
            log::error!("SAFETY CUTOFF: temp={:.0}°C (sensor broken or over-temp)", temp);
        }
        if elapsed_s > MAX_PROFILE_DURATION_S && runner.phase != Phase::Idle && runner.phase != Phase::Done {
            duty = 0.0;
            runner.stop();
            pid.reset();
            log::error!("SAFETY CUTOFF: profile timeout ({:.0}s)", elapsed_s);
        }

        if simulating {
            sim_sensor.set_duty(duty);
        }
        // The simulated temperature must never drive the real heater.
        ssr.set_duty(if simulating { 0.0 } else { duty });
        ssr.tick();

        // Track elapsed time during active profile
        if runner.phase != Phase::Idle && runner.phase != Phase::Done {
            elapsed_s += dt;
        }

        // Track time above liquidus (183°C for Sn63/Pb37)
        const LIQUIDUS_TEMP: f32 = 183.0;
        const OPEN_DOOR_TIME: f32 = 50.0;
        if temp >= LIQUIDUS_TEMP && runner.phase != Phase::Idle {
            time_above_liquidus += dt;
        }

        // Record history during active profile (once per second)
        if runner.phase != Phase::Idle {
            let last_t = history.lock().unwrap().points.last().map(|p| p.t).unwrap_or(-1.0);
            if elapsed_s - last_t >= 1.0 {
                history.lock().unwrap().push(elapsed_s, temp, runner.target_temperature(), runner.phase);
            }
        }

        // Update shared state for web UI
        {
            let mut s = state.lock().unwrap();
            s.temperature = temp;
            s.internal_temp = internal_temp;
            s.target = runner.target_temperature();
            s.duty_pct = duty;
            s.phase = runner.phase;
            s.simulating = simulating;
            s.elapsed_s = elapsed_s;
            s.open_door = time_above_liquidus >= OPEN_DOOR_TIME;
        }

        // Update LED on phase change
        if runner.phase != last_phase {
            status_led.update(runner.phase);
            last_phase = runner.phase;
        }

        // Sleep remainder of loop period
        let elapsed = now.elapsed();
        let period = Duration::from_millis(250);
        if elapsed < period {
            thread::sleep(period - elapsed);
        }
    }
}

enum Cmd {
    Start,
    Stop,
    ToggleSimulate,
    SetProfile(Profile),
}
