//! MSI Mystic Light boards with 185-byte reports.
//!
//! Ported from OpenRGB (GPL-2.0-or-later), `MSIMotherboard185Controller`.

#[cfg(test)]
pub(crate) mod tests;
pub mod wire;

use glint_core::data;
use glint_core::transport::HidIo;
use glint_core::{Device, DeviceError, Driver, Open, Probe, ReleaseKind};

pub const DRIVER: Driver = Driver {
    protocol: "msi-mystic-185",
    probe: Probe::Read,
    release: ReleaseKind::Snapshot,
    cooling: false,
    risk: None,
    open: Open::Hid(open),
    check: data::check::<Params>,
    schema: data::schema::<Params>,
};

#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Params {
    /// LEDs on the board itself.
    pub onboard_leds: u8,
    /// Position of the 12 V header in the onboard color packet, if the board has one.
    pub jrgb_slot: Option<u8>,
    /// Addressable headers.
    pub headers: Vec<Header>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Header {
    Jrainbow1,
    Jrainbow2,
    Jrainbow3,
}

impl data::Params for Params {
    fn validate(&self) -> Result<(), String> {
        if self.onboard_leds > 10 {
            return Err(format!("`onboard-leds` is {}, at most 10", self.onboard_leds));
        }
        if self.jrgb_slot.is_some_and(|slot| slot > 10) {
            return Err("`jrgb-slot` must be 0 to 10".into());
        }
        let unique: std::collections::HashSet<_> = self.headers.iter().collect();
        if unique.len() != self.headers.len() {
            return Err("`headers` lists a header twice".into());
        }
        Ok(())
    }
}

fn open(_io: Box<dyn HidIo>, _file: &str) -> Result<Box<dyn Device>, DeviceError> {
    Err(DeviceError::NotImplemented)
}
