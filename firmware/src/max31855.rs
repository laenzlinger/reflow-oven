/// Checks a raw 32-bit MAX31855 frame before its temperature is used.
///
/// Bit 16 is the chip's own fault flag. An all-zero frame would decode to a
/// valid 0 °C, but in practice means that the chip has no power or its data
/// line is stuck low, so it must not reach the PID.
pub fn check_frame(raw: u32) -> Result<(), String> {
    if raw == 0 {
        return Err("MAX31855 not responding: all-zero frame".into());
    }
    if raw & 0x10000 != 0 {
        return Err(format!("MAX31855 fault: raw={:#010x} bits={:#x}", raw, raw & 0x07));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_zero_frame_is_an_error() {
        assert!(check_frame(0).is_err());
    }

    #[test]
    fn all_ones_frame_is_an_error() {
        assert!(check_frame(u32::MAX).is_err());
    }

    #[test]
    fn open_thermocouple_is_an_error() {
        assert!(check_frame(0x0001_1901).is_err());
    }

    #[test]
    fn room_temperature_is_ok() {
        // 25 °C thermocouple, 25 °C internal
        assert!(check_frame(0x0190_1900).is_ok());
    }

    #[test]
    fn zero_thermocouple_with_warm_chip_is_ok() {
        assert!(check_frame(0x0000_1900).is_ok());
    }
}
