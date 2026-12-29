use anyhow::Result;
use esp_idf_svc::hal::spi::{SpiDeviceDriver, SpiDriver};

/// MAX31855 thermocouple-to-digital converter via hardware SPI.
pub struct Max31855<'a> {
    spi: SpiDeviceDriver<'a, SpiDriver<'a>>,
    internal: f32,
}

impl<'a> Max31855<'a> {
    pub fn new(spi: SpiDeviceDriver<'a, SpiDriver<'a>>) -> Self {
        Self { spi, internal: 0.0 }
    }

    pub fn read_celsius(&mut self) -> Result<f32> {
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

        crate::max31855::check_frame(raw).map_err(anyhow::Error::msg)?;

        // Thermocouple temp: bits 31..18 (14-bit signed, 0.25°C resolution)
        let tc_raw = (raw >> 18) as i16;
        let tc_signed = if tc_raw & 0x2000 != 0 {
            (tc_raw | !0x3FFF) as f32
        } else {
            tc_raw as f32
        };

        Ok(tc_signed * 0.25)
    }

    pub fn internal_celsius(&self) -> f32 {
        self.internal
    }
}
