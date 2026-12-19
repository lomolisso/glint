//! The order of LEDs across devices.

use std::collections::BTreeMap;

use glint_core::Rgb;
use glint_core::device::Zone;
use serde::{Deserialize, Serialize};

use crate::Error;

/// A run of LEDs in one zone, as written in the configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Segment {
    /// Name of the device, as the scan reports it.
    pub device: String,
    pub zone: String,
    /// First and last LED, counted from 0. The whole zone if missing, backwards if first > last.
    pub leds: Option<(usize, usize)>,
}

/// LEDs of any devices in the order an effect runs over them.
#[derive(Debug)]
pub struct Layout {}

impl Layout {
    /// `zones` holds the zones of every connected device. Missing devices are skipped, so one
    /// unplugged device does not stop the others. Unknown zones and LEDs are errors.
    pub fn new(_order: &[Segment], _zones: &BTreeMap<String, Vec<Zone>>) -> Result<Self, Error> {
        Err(Error::NotImplemented)
    }

    /// Number of LEDs an effect has to fill.
    pub fn len(&self) -> usize {
        0
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Writes the colors to the frame of each device. Other LEDs keep their color.
    pub fn apply(&self, _leds: &[Rgb], _frames: &mut BTreeMap<String, Vec<Rgb>>) {}
}
