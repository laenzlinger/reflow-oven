/// Slow PWM timing for the SSR, without the pin, so it is tested on the host.
pub struct SlowPwm {
    period_ms: u64,
    duty_pct: f32,
    cycle_start_ms: u64,
}

impl SlowPwm {
    pub fn new(period_ms: u64) -> Self {
        Self { period_ms, duty_pct: 0.0, cycle_start_ms: 0 }
    }

    pub fn set_duty(&mut self, pct: f32) {
        self.duty_pct = pct.clamp(0.0, 100.0);
    }

    /// Whether the output is on at `now_ms`. Starts a new cycle when one is over.
    pub fn is_on(&mut self, now_ms: u64) -> bool {
        if now_ms - self.cycle_start_ms >= self.period_ms {
            self.cycle_start_ms = now_ms;
        }
        let on_ms = (self.duty_pct / 100.0 * self.period_ms as f32) as u64;
        now_ms - self.cycle_start_ms < on_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Passes of 250 ms with the output on, out of 80 (ten cycles of 2 s).
    fn on_passes(duty: f32) -> usize {
        let mut pwm = SlowPwm::new(2000);
        pwm.set_duty(duty);
        (0..80).filter(|i| pwm.is_on(i * 250)).count()
    }

    #[test]
    fn duty_sets_the_on_time() {
        assert_eq!(on_passes(0.0), 0);
        assert_eq!(on_passes(50.0), 40);
        assert_eq!(on_passes(100.0), 80);
    }

    #[test]
    fn duty_is_clamped() {
        assert_eq!(on_passes(-20.0), 0);
        assert_eq!(on_passes(500.0), 80);
    }

    #[test]
    fn zero_duty_switches_off_within_a_cycle() {
        let mut pwm = SlowPwm::new(2000);
        pwm.set_duty(100.0);
        assert!(pwm.is_on(250));
        pwm.set_duty(0.0);
        assert!(!pwm.is_on(250));
    }
}
