/// Simple oven model for testing without hardware.
pub struct SimulatedOven {
    temperature: f32,
    ambient: f32,
    duty_pct: f32,
}

impl SimulatedOven {
    pub fn new() -> Self {
        Self { temperature: 25.0, ambient: 25.0, duty_pct: 0.0 }
    }

    pub fn set_duty(&mut self, duty: f32) {
        self.duty_pct = duty;
    }

    pub fn tick(&mut self, dt: f32) {
        let heat_rate = self.duty_pct / 100.0 * 3.0;
        let cool_rate = (self.temperature - self.ambient) * 0.005;
        self.temperature += (heat_rate - cool_rate) * dt;
    }

    pub fn temperature(&self) -> f32 {
        self.temperature
    }
}
