//! Speed curves.

use glint_core::Celsius;
use serde::Deserialize;

/// Points of temperature and percent, linear in between and flat outside.
/// Can only be read from a valid list: not empty, sorted, and never slower when it gets hotter.
/// Two points at the same temperature make a step.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(try_from = "Vec<(f64, f64)>")]
pub struct Curve(Vec<(f64, f64)>);

impl TryFrom<Vec<(f64, f64)>> for Curve {
    type Error = String;

    fn try_from(points: Vec<(f64, f64)>) -> Result<Self, String> {
        if points.is_empty() {
            return Err("a curve needs at least one point".into());
        }
        for (temperature, percent) in &points {
            if !temperature.is_finite() || !(0.0..=100.0).contains(percent) {
                return Err(format!(
                    "curve point ({temperature}, {percent}) needs a finite temperature and 0 to 100 percent"
                ));
            }
        }
        if !points.is_sorted_by(|a, b| a.0 <= b.0 && a.1 <= b.1) {
            return Err("curve temperatures must be sorted, and percents must not fall".into());
        }
        Ok(Self(points))
    }
}

impl Curve {
    /// The requested percent. Limits are applied later, by the channel.
    pub fn at(&self, temperature: Celsius) -> f64 {
        self.percent(temperature.get())
    }

    fn percent(&self, temperature: f64) -> f64 {
        let (below, above) = self
            .0
            .split_at(self.0.partition_point(|p| p.0 <= temperature));
        match (below.last(), above.first()) {
            (Some(a), Some(b)) => a.1 + (b.1 - a.1) * (temperature - a.0) / (b.0 - a.0),
            (Some(end), None) | (None, Some(end)) => end.1,
            (None, None) => 100.0,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use glint_core::TempKind;

    /// iCUE "Quiet" for the H150i Elite.
    pub(crate) fn quiet() -> Curve {
        let points = [
            (32.0, 22.0),
            (33.0, 33.0),
            (34.0, 45.0),
            (37.0, 57.0),
            (40.0, 72.0),
            (41.0, 85.0),
            (42.0, 100.0),
        ];
        Curve::try_from(points.to_vec()).unwrap()
    }

    #[test]
    fn icue_quiet() {
        // iCUE truncates to 64 and 92, glint rounds later.
        for (coolant, percent) in [
            (20.0, 22.0),
            (33.0, 33.0),
            (34.0, 45.0),
            (38.5, 64.5),
            (40.0, 72.0),
            (41.5, 92.5),
            (42.0, 100.0),
            (60.0, 100.0),
        ] {
            let coolant = Celsius::new(TempKind::Coolant, coolant).unwrap();
            assert_eq!(quiet().at(coolant), percent, "{coolant}");
        }
    }

    #[test]
    fn openlinkhub_normal_pump() {
        let points = [
            (0.0, 70.0),
            (40.0, 70.0),
            (50.0, 70.0),
            (60.0, 70.0),
            (70.0, 70.0),
            (80.0, 80.0),
            (90.0, 90.0),
            (200.0, 100.0),
        ];
        let normal = Curve::try_from(points.to_vec()).unwrap();
        for (temperature, percent) in [
            (0.0, 70.0),
            (75.0, 75.0),
            (85.0, 85.0),
            (95.0, 90.4545),
            (250.0, 100.0),
        ] {
            let got = normal.percent(temperature);
            assert!((got - percent).abs() < 1e-4, "{temperature}: {got}");
        }
    }

    #[test]
    fn bad_curves_are_refused() {
        for bad in [
            vec![],
            vec![(40.0, 50.0), (30.0, 60.0)],
            vec![(30.0, 60.0), (40.0, 50.0)],
            vec![(f64::NAN, 50.0)],
            vec![(30.0, 50.0), (f64::INFINITY, 60.0)],
            vec![(30.0, f64::NAN)],
            vec![(30.0, f64::INFINITY)],
            vec![(30.0, -1.0)],
            vec![(30.0, 101.0)],
        ] {
            assert!(Curve::try_from(bad.clone()).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn two_points_at_one_temperature_are_a_step() {
        let step = Curve::try_from(vec![(50.0, 40.0), (50.0, 80.0)]).unwrap();
        assert_eq!(step.percent(49.9), 40.0);
        assert_eq!(step.percent(50.0), 80.0);
    }
}
