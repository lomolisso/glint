//! From temperatures to duties.

use std::collections::HashMap;
use std::time::Instant;

use glint_core::{Celsius, CoolingChannel, Duty};
use serde::Deserialize;

use crate::curve::Curve;
use crate::source::SourceId;

/// What drives a channel, as written in the configuration.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub enum Policy {
    Fixed(f64),
    /// The hottest result counts if there are several sources.
    Curve {
        curve: Curve,
        sources: Vec<SourceId>,
    },
}

/// Last result of each source, and when it was read.
pub type Readings = HashMap<SourceId, (Instant, Result<Celsius, String>)>;

/// Computes the duties of one device.
#[derive(Debug)]
pub struct Controller {
    channels: Vec<CoolingChannel>,
}

impl Controller {
    /// `policies` is keyed by channel. A channel without one runs at full speed.
    pub fn new(channels: Vec<CoolingChannel>, _policies: HashMap<u8, Policy>) -> Self {
        Self { channels }
    }

    /// One duty per channel. Full speed for every channel with a source that is missing, failed or
    /// older than [`glint_core::types::READING_MAX_AGE`], until it reads well for several periods.
    pub fn step(&mut self, _now: Instant, _readings: &Readings) -> Vec<Duty> {
        self.channels.iter().map(|c| Duty::full(c.id())).collect()
    }
}
