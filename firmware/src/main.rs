mod control;
mod led;
mod max31855;
mod pid;
mod profile;
mod pwm;
mod sensor;
mod simulator;
mod ssr;
mod web;

use anyhow::Result;
use esp_idf_svc::hal::gpio::PinDriver;
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::http::Method;
use esp_idf_svc::wifi::{BlockingWifi, ClientConfiguration, Configuration, EspWifi};
use esp_idf_svc::{eventloop::EspSystemEventLoop, nvs::EspDefaultNvsPartition};
use log::{info, warn};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use control::{Cmd, Controller};
use profile::{Phase, Profile};
use sensor::Max31855;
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

    // SSR on GPIO5, off before anything else can fail or wait
    let mut ssr = Ssr::new(PinDriver::output(peripherals.pins.gpio5)?, 2000);
    ssr.tick();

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
    while let Err(e) = connect(&mut wifi) {
        warn!("WiFi connection failed, retrying: {e}");
        thread::sleep(WIFI_RETRY);
    }
    unsafe { esp_idf_svc::sys::esp_wifi_set_ps(esp_idf_svc::sys::wifi_ps_type_t_WIFI_PS_NONE); }
    let ip = wifi.wifi().sta_netif().get_ip_info()?.ip;
    info!("WiFi connected, IP: {} (hostname: reflow-oven)", ip);
    status_led.update(Phase::Idle); // blue = connected
    // Own thread, because connecting blocks and must not delay the control loop.
    thread::Builder::new().name("wifi".into()).spawn(move || keep_connected(wifi))?;

    // Shared state
    let state: SharedState = Arc::new(Mutex::new(OvenState::default()));
    let history: SharedHistory = Arc::new(Mutex::new(History::new()));
    let cmd: Arc<Mutex<Option<Cmd>>> = Arc::new(Mutex::new(None));

    // Web server
    let updating = Arc::new(AtomicBool::new(false));
    let mut server = web::start_server(state.clone(), history.clone(), updating.clone())?;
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

    let mut controller = Controller::new();
    let mut last_phase = Phase::Idle;

    // Restart the controller, which switches the heater off, if the loop hangs
    // (CONFIG_ESP_TASK_WDT_TIMEOUT_S).
    esp_idf_svc::sys::esp!(unsafe { esp_idf_svc::sys::esp_task_wdt_add(std::ptr::null_mut()) })?;

    // Control loop (~4 Hz)
    let period = Duration::from_millis(250);
    let mut last_pass = Instant::now() - period;
    loop {
        let now = Instant::now();
        let dt = (now - last_pass).as_secs_f32();
        last_pass = now;
        // Not fatal here: without the reset, the watchdog restarts the controller.
        unsafe { esp_idf_svc::sys::esp_task_wdt_reset() };

        if let Some(c) = cmd.lock().unwrap().take() {
            if matches!(c, Cmd::Start) {
                history.lock().unwrap().clear();
            }
            controller.handle(c);
        }
        // Checked after the commands, so a start during an update has no effect.
        if updating.load(Ordering::SeqCst) {
            controller.stop();
        }

        let step = controller.step(|| real_sensor.read_celsius().map_err(|e| e.to_string()), dt);
        ssr.set_duty(step.heater_pct);
        ssr.tick();
        if let Some(reason) = step.cutoff {
            log::error!("SAFETY CUTOFF: {reason} ({:.0}°C, {:.0}s)", step.temp, controller.elapsed_s());
        }

        let phase = controller.phase();
        // Record history during active profile (once per second)
        if phase != Phase::Idle {
            let mut h = history.lock().unwrap();
            let last_t = h.points.last().map(|p| p.t).unwrap_or(-1.0);
            if controller.elapsed_s() - last_t >= 1.0 {
                h.push(controller.elapsed_s(), step.temp, controller.target(), phase);
            }
        }

        // Update shared state for web UI
        {
            let mut s = state.lock().unwrap();
            s.temperature = step.temp;
            s.internal_temp = if controller.simulating() { 25.0 } else { real_sensor.internal_celsius() };
            s.target = controller.target();
            s.duty_pct = step.duty_pct;
            s.phase = phase;
            s.simulating = controller.simulating();
            s.elapsed_s = controller.elapsed_s();
            s.open_door = controller.open_door();
            s.sensor_error = step.sensor_error;
        }

        // Update LED on phase change
        if phase != last_phase {
            status_led.update(phase);
            last_phase = phase;
        }

        thread::sleep(period.saturating_sub(now.elapsed()));
    }
}

const WIFI_RETRY: Duration = Duration::from_secs(5);

fn connect(wifi: &mut BlockingWifi<EspWifi<'static>>) -> Result<()> {
    if !wifi.is_connected()? {
        wifi.connect()?;
    }
    wifi.wait_netif_up()?;
    Ok(())
}

/// ESP-IDF does not reconnect on its own after a dropout.
fn keep_connected(mut wifi: BlockingWifi<EspWifi<'static>>) {
    loop {
        thread::sleep(WIFI_RETRY);
        if wifi.is_up().unwrap_or(false) {
            continue;
        }
        warn!("WiFi connection lost, reconnecting");
        match connect(&mut wifi) {
            Ok(()) => info!("WiFi reconnected"),
            Err(e) => warn!("WiFi reconnect failed: {e}"),
        }
    }
}
