//! Gigabyte graphics card lights (RGB Fusion 2). One color for the whole card.
//!
//! Ported from OpenRGB (GPL-2.0-or-later), `GigabyteRGBFusion2GPUController`.

#[cfg(test)]
pub(crate) mod tests;
pub mod wire;

use glint_core::data;
use glint_core::transport::I2cIo;
use glint_core::{Device, DeviceError, Driver, Open, Probe, ReleaseKind};

pub const DRIVER: Driver = Driver {
    protocol: "gigabyte-gpu",
    probe: Probe::Writes,
    release: ReleaseKind::None,
    cooling: false,
    risk: Some(
        "The light controller of similar cards has stopped answering after light changes from \
         Linux, once for good.",
    ),
    open: Open::I2c(open),
    check: data::check::<Params>,
    schema: data::schema::<Params>,
};

#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Params {}

impl data::Params for Params {}

fn open(_io: Box<dyn I2cIo>, _file: &str) -> Result<Box<dyn Device>, DeviceError> {
    Err(DeviceError::NotImplemented)
}
