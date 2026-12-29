use esp_idf_svc::hal::gpio::{Output, PinDriver};
use std::time::Instant;

use crate::pwm::SlowPwm;

/// Slow PWM driver for SSR (period ~1-2s, suitable for thermal loads).
pub struct Ssr<'a> {
    pin: PinDriver<'a, Output>,
    pwm: SlowPwm,
    started: Instant,
}

impl<'a> Ssr<'a> {
    pub fn new(pin: PinDriver<'a, Output>, period_ms: u64) -> Self {
        Self { pin, pwm: SlowPwm::new(period_ms), started: Instant::now() }
    }

    pub fn set_duty(&mut self, pct: f32) {
        self.pwm.set_duty(pct);
    }

    /// Call this in the control loop to update SSR on/off state.
    pub fn tick(&mut self) {
        let _ = if self.pwm.is_on(self.started.elapsed().as_millis() as u64) {
            self.pin.set_high()
        } else {
            self.pin.set_low()
        };
    }
}
