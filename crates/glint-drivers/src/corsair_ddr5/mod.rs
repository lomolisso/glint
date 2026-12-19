//! Corsair DDR5 memory lighting.
//!
//! Ported from OpenRGB (GPL-2.0-or-later), `CorsairDRAMController`, and OpenLinkHub (GPL-3.0-or-later), `src/devices/memory`.

#[cfg(test)]
pub(crate) mod tests;
pub mod wire;

use glint_core::data;
use glint_core::transport::I2cIo;
use glint_core::{Device, DeviceError, Driver, Open, Probe, ReleaseKind};

pub const DRIVER: Driver = Driver {
    protocol: "corsair-ddr5",
    probe: Probe::Writes,
    release: ReleaseKind::None,
    cooling: false,
    risk: None,
    open: Open::I2c(open),
    check: data::check::<Params>,
    schema: data::schema::<Params>,
};

#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Params {
    pub leds: u8,
    /// Whether the first color on the wire belongs to the last LED.
    pub reversed: bool,
    /// Product numbers the module may report. Any other module is left alone.
    pub product_ids: Vec<u16>,
}

impl data::Params for Params {
    fn validate(&self) -> Result<(), String> {
        // Two blocks of 32 bytes hold the count, the colors and a checksum.
        if !(1..=20).contains(&self.leds) {
            return Err(format!("`leds` is {}, expected 1 to 20", self.leds));
        }
        if self.product_ids.is_empty() {
            return Err("`product-ids` is empty".into());
        }
        Ok(())
    }
}

fn open(_io: Box<dyn I2cIo>, _file: &str) -> Result<Box<dyn Device>, DeviceError> {
    Err(DeviceError::NotImplemented)
}
