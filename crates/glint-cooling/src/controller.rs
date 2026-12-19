//! From temperatures to duties.

use std::collections::HashMap;
use std::time::Instant;

use glint_core::types::READING_MAX_AGE;
use glint_core::{Celsius, CoolingChannel, Duty};
use serde::Deserialize;

use crate::curve::Curve;
use crate::source::{SourceId, hottest};

/// Good readings in a row after which a failed source is trusted again.
pub const GOOD_READINGS: u32 = 3;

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

/// How far a source can be trusted.
#[derive(Debug, Default)]
struct Trust {
    /// Good readings still needed after a failure.
    needed: u32,
    last: Option<Instant>,
}

impl Trust {
    /// The temperature, if the source can be trusted.
    fn check(
        &mut self,
        now: Instant,
        source: &SourceId,
        reading: Option<&(Instant, Result<Celsius, String>)>,
    ) -> Option<Celsius> {
        let error = match reading {
            None => "no reading",
            Some((at, _)) if now.saturating_duration_since(*at) > READING_MAX_AGE => "too old",
            Some((_, Err(e))) => e,
            Some((at, Ok(temperature))) => {
                // The same reading counts only once.
                if self.needed > 0 && self.last != Some(*at) {
                    self.needed -= 1;
                    if self.needed == 0 {
                        tracing::info!(?source, "the temperature source works again");
                    }
                }
                self.last = Some(*at);
                return (self.needed == 0).then_some(*temperature);
            }
        };
        if self.needed == 0 {
            tracing::warn!(?source, "temperature source failed, full speed: {error}");
        }
        self.needed = GOOD_READINGS;
        None
    }
}

/// Computes the duties of one device.
#[derive(Debug)]
pub struct Controller {
    channels: Vec<CoolingChannel>,
    policies: HashMap<u8, Policy>,
    sources: HashMap<SourceId, Trust>,
}

impl Controller {
    /// `policies` is keyed by channel. A channel without one runs at full speed.
    pub fn new(channels: Vec<CoolingChannel>, policies: HashMap<u8, Policy>) -> Self {
        let used = policies.values().flat_map(|policy| match policy {
            Policy::Fixed(_) => &[],
            Policy::Curve { sources, .. } => sources.as_slice(),
        });
        let sources = used.map(|s| (s.clone(), Trust::default())).collect();
        Self {
            channels,
            policies,
            sources,
        }
    }

    /// One duty per channel. Full speed for every channel with a source that is missing, failed or
    /// older than [`READING_MAX_AGE`], until it gave [`GOOD_READINGS`] good readings in a row.
    pub fn step(&mut self, now: Instant, readings: &Readings) -> Vec<Duty> {
        let trusted: HashMap<_, _> = self
            .sources
            .iter_mut()
            .filter_map(|(id, trust)| Some((id, trust.check(now, id, readings.get(id))?)))
            .collect();
        let duty = |channel: &CoolingChannel| {
            let percent = match self.policies.get(&channel.id())? {
                Policy::Fixed(percent) => *percent,
                Policy::Curve { curve, sources } => {
                    let all: Option<Vec<_>> =
                        sources.iter().map(|s| trusted.get(s).copied()).collect();
                    curve.at(hottest(all?)?)
                }
            };
            Some(channel.duty(percent))
        };
        self.channels
            .iter()
            .map(|c| duty(c).unwrap_or(Duty::full(c.id())))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve::tests::quiet;
    use crate::test_channels;
    use glint_core::TempKind;
    use glint_core::types::{CONTROL_PERIOD, FAN_FLOOR, PUMP_FLOOR};
    use proptest::prelude::*;
    use std::time::Duration;

    const CPU: SourceId = SourceId::Nvidia { index: 0 };
    const GPU: SourceId = SourceId::Nvidia { index: 1 };

    fn curve(points: &[(f64, f64)], sources: &[SourceId]) -> Policy {
        Policy::Curve {
            curve: Curve::try_from(points.to_vec()).unwrap(),
            sources: sources.to_vec(),
        }
    }

    fn controller(policies: impl IntoIterator<Item = (u8, Policy)>) -> Controller {
        Controller::new(test_channels(), policies.into_iter().collect())
    }

    fn good(at: Instant, value: f64) -> (Instant, Result<Celsius, String>) {
        (at, Ok(Celsius::new(TempKind::Cpu, value).unwrap()))
    }

    fn percents(duties: &[Duty]) -> Vec<u8> {
        duties.iter().map(|d| d.percent()).collect()
    }

    #[test]
    fn limits_and_missing_policies() {
        let mut fixed = controller([(0, Policy::Fixed(0.0)), (1, Policy::Fixed(0.0))]);
        let duties = fixed.step(Instant::now(), &Readings::new());
        assert_eq!(percents(&duties), [50, 20, 100]);
        let mut odd = controller([
            (0, Policy::Fixed(f64::NAN)),
            (1, curve(&[(20.0, 30.0)], &[])),
            (2, Policy::Fixed(0.0)),
        ]);
        let duties = odd.step(Instant::now(), &Readings::new());
        assert_eq!(percents(&duties), [100, 100, 0]);
    }

    #[test]
    fn percents_are_rounded_and_the_hottest_source_counts() {
        let now = Instant::now();
        let mut c = controller([
            (
                0,
                curve(&[(0.0, 70.0), (90.0, 90.0), (200.0, 100.0)], &[CPU]),
            ),
            (
                1,
                Policy::Curve {
                    curve: quiet(),
                    sources: vec![CPU, GPU],
                },
            ),
        ]);
        let readings = Readings::from([(CPU, good(now, 38.5)), (GPU, good(now, 34.0))]);
        assert_eq!(c.step(now, &readings)[1].percent(), 65);
        let readings = Readings::from([(CPU, good(now, 95.0)), (GPU, good(now, 34.0))]);
        assert_eq!(percents(&c.step(now, &readings)), [90, 100, 100]);
    }

    /// iCUE assumes 60 C and gives 27 percent with the last curve.
    #[test]
    fn a_lost_sensor_gives_full_speed_with_every_curve() {
        let zero_rpm = [(50.0, 0.0), (60.0, 27.0), (95.0, 100.0)];
        let quiet = Policy::Curve {
            curve: quiet(),
            sources: vec![CPU],
        };
        let mut c = controller([
            (0, quiet),
            (1, curve(&[(20.0, 20.0)], &[CPU])),
            (2, curve(&zero_rpm, &[CPU])),
        ]);
        let start = Instant::now();
        let cool = Readings::from([(CPU, good(start, 30.0))]);
        assert_eq!(percents(&c.step(start, &cool)), [50, 20, 0]);
        assert_eq!(percents(&c.step(start, &Readings::new())), [100; 3]);
    }

    #[test]
    fn a_failed_source_must_read_well_three_times() {
        let start = Instant::now();
        let at = |period| start + CONTROL_PERIOD * period;
        let mut c = controller([(1, curve(&[(20.0, 30.0)], &[CPU]))]);
        let mut step = |now, reading| c.step(now, &Readings::from([(CPU, reading)]))[1].percent();

        assert_eq!(step(at(0), good(at(0), 40.0)), 30, "trusted from the start");
        assert_eq!(step(at(3), good(at(0), 40.0)), 30, "just fresh enough");
        assert_eq!(step(at(4), good(at(0), 40.0)), 100, "too old");
        assert_eq!(step(at(5), good(at(5), 40.0)), 100);
        assert_eq!(step(at(6), good(at(5), 40.0)), 100, "not a new reading");
        assert_eq!(step(at(7), good(at(7), 40.0)), 100);
        assert_eq!(step(at(8), (at(8), Err("broken".into()))), 100, "again");
        assert_eq!(step(at(9), good(at(9), 40.0)), 100);
        assert_eq!(step(at(10), good(at(10), 40.0)), 100);
        assert_eq!(step(at(11), good(at(11), 40.0)), 30);
    }

    #[test]
    fn policies_are_read_from_toml() {
        let text = r#"
            0 = { fixed = 75 }
            [1.curve]
            curve = [[30, 20.5], [42, 100]]
            sources = [
                { device = { device = "hub", sensor = 0 } },
                { hwmon = { driver = "coretemp", label = "Package id 0", kind = "cpu" } },
                { nvidia = { index = 0 } },
            ]
        "#;
        let policies: HashMap<String, Policy> = toml::from_str(text).unwrap();
        assert_eq!(policies["0"], Policy::Fixed(75.0));
        assert!(matches!(&policies["1"], Policy::Curve { sources, .. } if sources.len() == 3));
        for points in ["[]", "[[40, 50], [30, 60]]", "[[30, nan]]", "[[inf, 50]]"] {
            let text = format!("curve = {{ curve = {points}, sources = [] }}");
            assert!(toml::from_str::<Policy>(&text).is_err(), "{points}");
        }
    }

    fn any_policy() -> impl Strategy<Value = Policy> {
        let points = prop::collection::vec((-50.0..200.0, 0.0..=100.0), 1..6);
        let sources = prop::sample::subsequence(vec![CPU, GPU], 1..=2);
        prop_oneof![
            any::<u64>().prop_map(|bits| Policy::Fixed(f64::from_bits(bits))),
            (points, sources).prop_map(|(points, sources)| {
                let (mut x, mut y): (Vec<f64>, Vec<f64>) = points.into_iter().unzip();
                x.sort_by(f64::total_cmp);
                y.sort_by(f64::total_cmp);
                let points: Vec<_> = x.into_iter().zip(y).collect();
                curve(&points, &sources)
            }),
        ]
    }

    /// Age in milliseconds and value. Values outside 1 to 120 are errors.
    fn any_reading() -> impl Strategy<Value = Option<(u64, f64)>> {
        prop::option::weighted(0.9, (0u64..4000, -10.0..140.0))
    }

    proptest! {
        #[test]
        fn never_under_the_floor_and_full_speed_without_a_good_reading(
            policies in prop::collection::hash_map(0u8..4, any_policy(), 0..4),
            periods in prop::collection::vec((any_reading(), any_reading()), 1..12),
        ) {
            let mut c = controller(policies.clone());
            let start = Instant::now() + Duration::from_secs(60);
            // Periods since each source was bad.
            let mut since_bad = HashMap::from([(CPU, GOOD_READINGS), (GPU, GOOD_READINGS)]);
            for (period, (cpu, gpu)) in (0u32..).zip(periods) {
                let now = start + CONTROL_PERIOD * period;
                let mut readings = Readings::new();
                for (id, reading) in [(CPU, cpu), (GPU, gpu)] {
                    let mut bad = true;
                    if let Some((age, value)) = reading {
                        let value = Celsius::new(TempKind::Cpu, value).map_err(|e| e.to_string());
                        let age = Duration::from_millis(age);
                        bad = value.is_err() || age > READING_MAX_AGE;
                        readings.insert(id.clone(), (now - age, value));
                    }
                    let periods = since_bad.get_mut(&id).unwrap();
                    *periods = if bad { 0 } else { *periods + 1 };
                }
                let duties = c.step(now, &readings);
                prop_assert_eq!(duties.len(), 3);
                for (duty, floor) in duties.iter().zip([PUMP_FLOOR, FAN_FLOOR, 0]) {
                    prop_assert!((floor..=100).contains(&duty.percent()));
                    let full = match policies.get(&duty.channel()) {
                        None => true,
                        Some(Policy::Fixed(_)) => false,
                        Some(Policy::Curve { sources, .. }) =>
                            sources.iter().any(|s| since_bad[s] < GOOD_READINGS),
                    };
                    prop_assert!(!full || duty.percent() == 100);
                }
            }
        }
    }
}
