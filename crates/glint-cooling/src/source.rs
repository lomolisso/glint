//! Temperature sources of the computer. Device sensors reach the controller from their drivers.

use glint_core::{Celsius, TempKind};
use serde::{Deserialize, Serialize};

/// Where a temperature comes from, as written in the configuration.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub enum SourceId {
    /// A sensor of a glint device.
    Device { device: String, sensor: u8 },
    /// A sensor of the kernel, by driver name and label.
    Hwmon {
        driver: String,
        label: String,
        kind: TempKind,
    },
    /// An NVIDIA graphics card, by index.
    Nvidia { index: u32 },
}

/// Reads hwmon and NVIDIA sources. Blocks, so only the cooling thread uses it.
#[derive(Debug, Default)]
pub struct Reader {}

impl Reader {
    /// A missing sensor, a read error and an implausible value are all errors.
    pub fn read(&mut self, _source: &SourceId) -> Result<Celsius, String> {
        Err("temperature sources are not implemented yet".into())
    }
}
