use crate::pid::Pid;
use crate::profile::{Phase, Profile, ProfileRunner};
use crate::simulator::SimulatedOven;

const MAX_SAFE_TEMP: f32 = 250.0;
const MIN_SANE_TEMP: f32 = -10.0;
const MAX_PROFILE_DURATION_S: f32 = 600.0; // 10 minutes
const LIQUIDUS_TEMP: f32 = 183.0; // Sn63/Pb37
const OPEN_DOOR_TIME_S: f32 = 50.0;

pub enum Cmd {
    Start,
    Stop,
    ToggleSimulate,
    SetProfile(Profile),
}

/// Result of one pass of the control loop.
pub struct Step {
    /// Last valid temperature (simulated while simulating).
    pub temp: f32,
    /// Duty the PID asks for, shown in the web UI.
    pub duty_pct: f32,
    /// Duty for the real heater. Always 0 while simulating.
    pub heater_pct: f32,
    pub sensor_error: Option<String>,
    /// Set in the pass where a safety limit ended the profile.
    pub cutoff: Option<&'static str>,
}

/// Decides about the heater. Has no ESP dependencies, so it is tested on the host.
pub struct Controller {
    runner: ProfileRunner,
    pid: Pid,
    oven: SimulatedOven,
    simulating: bool,
    temp: f32,
    elapsed_s: f32,
    time_above_liquidus: f32,
}

impl Controller {
    pub fn new() -> Self {
        Self {
            runner: ProfileRunner::new(Profile::default()),
            pid: Pid::new(1.5, 0.005, 15.0),
            oven: SimulatedOven::new(),
            simulating: false,
            temp: 0.0,
            elapsed_s: 0.0,
            time_above_liquidus: 0.0,
        }
    }

    pub fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Start => {
                self.runner.start();
                self.pid.reset();
                self.oven = SimulatedOven::new();
                self.elapsed_s = 0.0;
                self.time_above_liquidus = 0.0;
            }
            Cmd::Stop => self.stop(),
            Cmd::ToggleSimulate => {
                // Stop first, so a simulated run never continues on the real heater.
                self.stop();
                self.simulating = !self.simulating;
            }
            Cmd::SetProfile(p) => {
                self.stop();
                self.runner = ProfileRunner::new(p);
            }
        }
    }

    pub fn stop(&mut self) {
        self.runner.stop();
        self.pid.reset();
    }

    /// One pass of the control loop. `dt` is the real time since the last pass,
    /// so the profile timeout stays correct when a pass takes longer.
    /// `read_sensor` is not called while simulating.
    pub fn step(&mut self, read_sensor: impl FnOnce() -> Result<f32, String>, dt: f32) -> Step {
        let reading = if self.simulating {
            self.oven.tick(dt);
            Ok(self.oven.temperature())
        } else {
            read_sensor()
        };
        match reading {
            Ok(t) => self.temp = t,
            Err(e) => {
                // No reading means no heat.
                self.stop();
                return Step {
                    temp: self.temp,
                    duty_pct: 0.0,
                    heater_pct: 0.0,
                    sensor_error: Some(e),
                    cutoff: None,
                };
            }
        }

        self.runner.update(self.temp, dt);

        let cutoff = if self.temp > MAX_SAFE_TEMP {
            Some("over-temperature")
        } else if self.temp < MIN_SANE_TEMP {
            Some("temperature too low, sensor broken")
        } else if self.is_running() && self.elapsed_s > MAX_PROFILE_DURATION_S {
            Some("profile timeout")
        } else {
            None
        };
        if cutoff.is_some() {
            self.stop();
        }

        let duty_pct = if self.is_running() {
            self.pid.set_target(self.runner.target_temperature());
            self.pid.update(self.temp, dt)
        } else {
            0.0
        };
        self.oven.set_duty(duty_pct);

        if self.is_running() {
            self.elapsed_s += dt;
        }
        if self.temp >= LIQUIDUS_TEMP && self.phase() != Phase::Idle {
            self.time_above_liquidus += dt;
        }

        Step {
            temp: self.temp,
            duty_pct,
            heater_pct: if self.simulating { 0.0 } else { duty_pct },
            sensor_error: None,
            cutoff,
        }
    }

    pub fn is_running(&self) -> bool {
        self.phase().is_running()
    }

    pub fn phase(&self) -> Phase {
        self.runner.phase
    }

    pub fn target(&self) -> f32 {
        self.runner.target_temperature()
    }

    pub fn simulating(&self) -> bool {
        self.simulating
    }

    pub fn elapsed_s(&self) -> f32 {
        self.elapsed_s
    }

    pub fn open_door(&self) -> bool {
        self.time_above_liquidus >= OPEN_DOOR_TIME_S
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 0.25;

    /// A controller in Preheat that is heating the real oven.
    fn heating() -> Controller {
        let mut c = Controller::new();
        c.handle(Cmd::Start);
        for _ in 0..80 {
            c.step(|| Ok(25.0), DT);
        }
        assert!(c.step(|| Ok(25.0), DT).heater_pct > 0.0);
        c
    }

    fn assert_stays_off(c: &mut Controller) {
        for _ in 0..80 {
            assert_eq!(c.step(|| Ok(25.0), DT).heater_pct, 0.0);
        }
        assert_eq!(c.phase(), Phase::Idle);
    }

    #[test]
    fn heater_is_off_before_start() {
        assert_stays_off(&mut Controller::new());
    }

    #[test]
    fn stop_switches_off_in_the_same_pass() {
        let mut c = heating();
        c.handle(Cmd::Stop);
        assert_eq!(c.step(|| Ok(25.0), DT).heater_pct, 0.0);
        assert_stays_off(&mut c);
    }

    #[test]
    fn sensor_error_switches_off_and_does_not_resume() {
        let mut c = heating();
        let s = c.step(|| Err("fault".into()), DT);
        assert_eq!(s.heater_pct, 0.0);
        assert_eq!(s.sensor_error.as_deref(), Some("fault"));
        assert_eq!(s.temp, 25.0);
        assert_eq!(c.phase(), Phase::Idle);
        assert_stays_off(&mut c);
    }

    #[test]
    fn start_during_sensor_error_does_not_heat() {
        let mut c = Controller::new();
        c.handle(Cmd::Start);
        assert_eq!(c.step(|| Err("fault".into()), DT).heater_pct, 0.0);
        assert_stays_off(&mut c);
    }

    #[test]
    fn over_temperature_ends_the_profile() {
        let mut c = heating();
        assert!(c.step(|| Ok(250.0), DT).cutoff.is_none());
        let mut c = heating();
        let s = c.step(|| Ok(250.25), DT);
        assert_eq!(s.cutoff, Some("over-temperature"));
        assert_eq!(s.heater_pct, 0.0);
        assert_stays_off(&mut c);
    }

    #[test]
    fn too_low_temperature_ends_the_profile() {
        let mut c = heating();
        assert!(c.step(|| Ok(-10.0), DT).cutoff.is_none());
        let s = c.step(|| Ok(-10.25), DT);
        assert!(s.cutoff.is_some());
        assert_eq!(s.heater_pct, 0.0);
        assert_stays_off(&mut c);
    }

    #[test]
    fn profile_times_out_after_ten_minutes() {
        let mut c = Controller::new();
        c.handle(Cmd::Start);
        let mut t = 0.0;
        while c.step(|| Ok(25.0), DT).cutoff.is_none() {
            t += DT;
            assert!(t < 610.0, "no timeout");
        }
        assert!(t > 599.0, "timeout after {t} s");
        assert_stays_off(&mut c);
    }

    #[test]
    fn slow_passes_count_towards_the_timeout() {
        let mut c = Controller::new();
        c.handle(Cmd::Start);
        let mut passes = 0;
        while c.step(|| Ok(25.0), 5.0).cutoff.is_none() {
            passes += 1;
            assert!(passes < 130, "no timeout");
        }
        assert!(passes >= 120, "timeout after {passes} passes");
    }

    #[test]
    fn simulation_never_drives_the_heater() {
        let mut c = Controller::new();
        c.handle(Cmd::ToggleSimulate);
        c.handle(Cmd::Start);
        let mut asked_for_heat = false;
        for _ in 0..400 {
            let s = c.step(|| panic!("real sensor read while simulating"), DT);
            asked_for_heat |= s.duty_pct > 0.0;
            assert_eq!(s.heater_pct, 0.0);
        }
        assert!(asked_for_heat);
        assert!(c.step(|| unreachable!(), DT).temp > 50.0);
    }

    #[test]
    fn toggling_simulation_ends_the_run() {
        let mut c = heating();
        c.handle(Cmd::ToggleSimulate);
        assert_eq!(c.phase(), Phase::Idle);
        c.handle(Cmd::Start);
        c.step(|| unreachable!(), DT);
        c.handle(Cmd::ToggleSimulate);
        assert_stays_off(&mut c);
    }

    #[test]
    fn changing_the_profile_ends_the_run() {
        let mut c = heating();
        c.handle(Cmd::SetProfile(Profile::sac305()));
        assert_stays_off(&mut c);
    }

    #[test]
    fn no_heat_while_cooling() {
        let mut c = heating();
        c.step(|| Ok(150.0), DT); // Soak
        while c.phase() != Phase::Cooling {
            c.step(|| Ok(200.0), DT);
        }
        for t in (60..200).rev() {
            assert_eq!(c.step(|| Ok(t as f32), DT).heater_pct, 0.0);
        }
        assert_eq!(c.phase(), Phase::Cooling);
    }
}
