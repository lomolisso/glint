//! The 480x480 screen on Corsair Elite LCD coolers.
//!
//! Ported from OpenLinkHub (GPL-3.0-or-later), `src/devices/cc` and `src/devices/lcd`.

#[cfg(test)]
pub(crate) mod tests;
pub mod wire;

use glint_core::data;
use glint_core::transport::HidIo;
use glint_core::{Device, DeviceError, Driver, Open, Probe, ReleaseKind};

pub const DRIVER: Driver = Driver {
    protocol: "corsair-lcd",
    probe: Probe::Passive,
    release: ReleaseKind::Command,
    cooling: false,
    risk: None,
    open: Open::Hid(open),
    check: data::check::<Params>,
    schema: data::schema::<Params>,
};

#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Params {
    /// Width and height in pixels.
    pub size: u16,
}

impl data::Params for Params {
    fn validate(&self) -> Result<(), String> {
        match self.size {
            1..=1024 => Ok(()),
            other => Err(format!("`size` is {other}, expected 1 to 1024")),
        }
    }
}

fn open(_io: Box<dyn HidIo>, _file: &str) -> Result<Box<dyn Device>, DeviceError> {
    Err(DeviceError::NotImplemented)
}
