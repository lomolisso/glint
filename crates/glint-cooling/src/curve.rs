//! Speed curves.

use glint_core::Celsius;
use serde::Deserialize;

/// Points of temperature and percent, linear in between and flat outside.
/// Can only be read from a valid list, so an empty or unsorted curve cannot exist.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(try_from = "Vec<(f64, f64)>")]
pub struct Curve(Vec<(f64, f64)>);

impl TryFrom<Vec<(f64, f64)>> for Curve {
    type Error = String;

    fn try_from(_points: Vec<(f64, f64)>) -> Result<Self, String> {
        Err("curves are not implemented yet".into())
    }
}

impl Curve {
    /// The requested percent. Limits are applied later, by the channel.
    pub fn at(&self, _temperature: Celsius) -> f64 {
        100.0
    }
}
