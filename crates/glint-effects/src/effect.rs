//! Effects over a run of LEDs.
//!
//! Formulas ported from OpenLinkHub (GPL-3.0-or-later), `src/rgb`.

use std::time::Duration;

use glint_core::{Celsius, Rgb};
use serde::{Deserialize, Serialize};

use crate::Error;

/// An effect and its settings, as written in the configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct EffectConfig {
    /// Name of the effect, such as `rainbow`.
    pub effect: String,
    #[serde(default)]
    pub colors: Vec<Rgb>,
    /// Seconds per cycle in most effects.
    pub speed: Option<f64>,
    /// 0 to 100.
    pub brightness: Option<u8>,
}

/// A running effect.
#[derive(Debug)]
pub struct Effect {}

impl Effect {
    /// `seed` drives the random effects, so tests can repeat them.
    pub fn new(_config: &EffectConfig, _seed: u64) -> Result<Self, Error> {
        Err(Error::NotImplemented)
    }

    /// Fills `leds` for the time since the effect started. `temperature` is for the effects that
    /// show one, and `None` while its source has failed.
    pub fn render(&mut self, _time: Duration, _temperature: Option<Celsius>, _leds: &mut [Rgb]) {}
}
