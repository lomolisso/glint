//! Corsair Commander Core and Commander Core XT: fans, pump, LEDs and temperatures.
//!
//! Ported from OpenLinkHub (GPL-3.0-or-later), `src/devices/cc` and `src/devices/ccxt`.

#[cfg(test)]
pub(crate) mod tests;
pub mod wire;

use glint_core::data;
use glint_core::transport::HidIo;
use glint_core::{Device, DeviceError, Driver, Open, Probe, ReleaseKind};

pub const DRIVER: Driver = Driver {
    protocol: "corsair-hub",
    probe: Probe::Writes,
    release: ReleaseKind::Command,
    cooling: true,
    risk: None,
    open: Open::Hid(open),
    check: data::check::<Params>,
    schema: data::schema::<Params>,
};

#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Params {
    /// Report size without the report number: 64 or 384.
    pub packet_size: u16,
    /// What the first LED record describes.
    pub first_led_port: FirstLedPort,
    /// Whether the hub knows its pump version and radiator size.
    pub cooler_info: bool,
    /// Whether the LED ports must be started again after their types are set.
    pub restart_led_ports: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum FirstLedPort {
    Pump,
    /// The header for strips and other accessories.
    External,
}

impl data::Params for Params {
    fn validate(&self) -> Result<(), String> {
        match self.packet_size {
            64 | 384 => Ok(()),
            other => Err(format!("`packet-size` is {other}, expected 64 or 384")),
        }
    }
}

fn open(_io: Box<dyn HidIo>, _file: &str) -> Result<Box<dyn Device>, DeviceError> {
    Err(DeviceError::NotImplemented)
}
