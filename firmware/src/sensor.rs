use anyhow::Result;
use esp_idf_svc::hal::spi::{SpiDeviceDriver, SpiDriver};

pub trait TemperatureSensor {
    fn read_celsius(&mut self) -> Result<f32>;
    fn internal_celsius(&self) -> f32;
}

/// MAX31855 thermocouple-to-digital converter via hardware SPI.
pub struct Max31855<'a> {
    spi: SpiDeviceDriver<'a, SpiDriver<'a>>,
    internal: f32,
}

impl<'a> Max31855<'a> {
    pub fn new(spi: SpiDeviceDriver<'a, SpiDriver<'a>>) -> Self {
        Self { spi, internal: 0.0 }
    }
}

impl<'a> TemperatureSensor for Max31855<'a> {
    fn read_celsius(&mut self) -> Result<f32> {
        let mut buf = [0u8; 4];
        self.spi.read(&mut buf)?;
        let raw = u32::from_be_bytes(buf);

        // Internal temp: bits 15..4 (12-bit signed, 0.0625°C resolution)
        let int_raw = ((raw >> 4) & 0xFFF) as i16;
        self.internal = if int_raw & 0x800 != 0 {
            (int_raw | !0xFFF) as f32
        } else {
            int_raw as f32
        } * 0.0625;

        // Bit 16 = fault flag
        if raw & 0x10000 != 0 {
            anyhow::bail!("MAX31855 fault: raw={:#010x} bits={:#x}", raw, raw & 0x07);
        }

        // Thermocouple temp: bits 31..18 (14-bit signed, 0.25°C resolution)
        let tc_raw = (raw >> 18) as i16;
        let tc_signed = if tc_raw & 0x2000 != 0 {
            (tc_raw | !0x3FFF) as f32
        } else {
            tc_raw as f32
        };

        Ok(tc_signed * 0.25)
    }

    fn internal_celsius(&self) -> f32 {
        self.internal
    }
}

/// Simulated oven sensor for testing without hardware.
pub struct SimulatedSensor {
    temperature: f32,
    ambient: f32,
    duty_pct: f32,
}

impl SimulatedSensor {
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
}

impl TemperatureSensor for SimulatedSensor {
    fn read_celsius(&mut self) -> Result<f32> {
        Ok(self.temperature)
    }

    fn internal_celsius(&self) -> f32 {
        self.ambient
    }
}
