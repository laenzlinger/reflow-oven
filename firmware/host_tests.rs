//! Crate root for `make test`: the modules without ESP dependencies.
#![allow(dead_code)]

#[path = "src/control.rs"]
mod control;
#[path = "src/max31855.rs"]
mod max31855;
#[path = "src/pid.rs"]
mod pid;
#[path = "src/profile.rs"]
mod profile;
#[path = "src/pwm.rs"]
mod pwm;
#[path = "src/simulator.rs"]
mod simulator;
