//! The order of LEDs across devices.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use glint_core::Rgb;
use glint_core::device::Zone;

use crate::Error;

/// A run of LEDs in one zone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// Name of the device, as the scan reports it.
    pub device: String,
    pub zone: String,
    /// First and last LED, counted from 0. The whole zone if missing, backwards if first > last.
    pub leds: Option<(usize, usize)>,
}

/// LEDs of any devices in the order an effect runs over them.
#[derive(Debug)]
pub struct Layout {
    runs: Vec<Run>,
}

/// A segment with its LEDs counted from the start of the device's frame.
#[derive(Debug)]
struct Run {
    device: String,
    frame_len: usize,
    leds: Vec<usize>,
    /// Column and row of each LED, or empty if they are not known.
    places: Vec<(u8, u8)>,
}

impl Layout {
    /// `zones` holds the zones of every connected device. Missing devices are skipped, so one
    /// unplugged device does not stop the others. Unknown zones and LEDs are errors, and so are
    /// LEDs that are listed twice.
    pub fn new(order: &[Segment], zones: &BTreeMap<String, Vec<Zone>>) -> Result<Self, Error> {
        let mut runs = Vec::new();
        let mut seen = HashSet::new();
        for segment in order {
            let Segment { device, zone, leds } = segment;
            let Some(zones) = zones.get(device) else {
                continue;
            };
            let invalid = |problem| Error::Invalid(format!("`{device}`, zone `{zone}`: {problem}"));

            let found = zones
                .iter()
                .find(|z| z.name == *zone)
                .ok_or_else(|| invalid("no such zone".into()))?;
            let size = found.leds;
            let before = zones.iter().take_while(|z| z.name != *zone);
            let offset: usize = before.map(|z| z.leds).sum();
            let leds: Vec<usize> = match *leds {
                None => (0..size).collect(),
                Some((first, last)) if first.max(last) >= size => {
                    let problem = format!("LEDs {first} to {last} do not fit, it has {size}");
                    return Err(invalid(problem));
                }
                Some((first, last)) if first > last => (last..=first).rev().collect(),
                Some((first, last)) => (first..=last).collect(),
            };
            if let Some(led) = leds
                .iter()
                .find(|&&led| !seen.insert((device, offset + led)))
            {
                return Err(invalid(format!("LED {led} is listed twice")));
            }
            let places = leds.iter().filter_map(|led| found.places.get(*led));
            runs.push(Run {
                device: device.clone(),
                places: places.copied().collect(),
                frame_len: zones.iter().map(|z| z.leds).sum(),
                leds: leds.into_iter().map(|led| offset + led).collect(),
            });
        }
        Ok(Self { runs })
    }

    /// Number of LEDs an effect has to fill.
    pub fn len(&self) -> usize {
        self.runs.iter().map(|run| run.leds.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How far each LED is on the way over the device, from 0 to below 1. LEDs in one row are
    /// equally far, or in one column if the way goes `across`.
    pub fn places(&self, across: bool, backwards: bool) -> Result<Vec<f64>, Error> {
        if let Some(run) = self.runs.iter().find(|r| r.places.len() < r.leds.len()) {
            let device = &run.device;
            let problem =
                format!("`{device}` does not say where its LEDs are, so leave out `direction`");
            return Err(Error::Invalid(problem));
        }
        let places = self.runs.iter().flat_map(|run| &run.places);
        let steps: Vec<u8> = places.map(|&(x, y)| if across { x } else { y }).collect();
        let rows: BTreeSet<u8> = steps.iter().copied().collect();
        let (Some(&first), Some(&last)) = (rows.first(), rows.last()) else {
            return Ok(Vec::new());
        };
        // The end runs into the start, so the last row must not look like the first.
        let gaps = rows.len().max(2) - 1;
        let way = f64::from(last - first).max(1.0) * (1.0 + 1.0 / gaps as f64);
        let far = |step| if backwards { last - step } else { step - first };
        Ok(steps.into_iter().map(|s| f64::from(far(s)) / way).collect())
    }

    /// Writes the colors to the frame of each device. Other LEDs keep their color. A missing or
    /// short frame is filled up with black.
    pub fn apply(&self, leds: &[Rgb], frames: &mut BTreeMap<String, Vec<Rgb>>) {
        let mut colors = leds.iter();
        for run in &self.runs {
            let frame = frames.entry(run.device.clone()).or_default();
            if frame.len() < run.frame_len {
                frame.resize(run.frame_len, Rgb::BLACK);
            }
            for (&led, &color) in run.leds.iter().zip(&mut colors) {
                if let Some(place) = frame.get_mut(led) {
                    *place = color;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn zones() -> BTreeMap<String, Vec<Zone>> {
        let zone = |name: &str, leds| Zone::new(name, leds);
        BTreeMap::from([
            ("hub".into(), vec![zone("pump", 4), zone("fan", 3)]),
            ("ram".into(), vec![zone("bar", 2)]),
        ])
    }

    fn segment(device: &str, zone: &str, leds: Option<(usize, usize)>) -> Segment {
        Segment {
            device: device.into(),
            zone: zone.into(),
            leds,
        }
    }

    /// Colors 1, 2, 3 and so on, to see where each one lands.
    fn numbered(count: usize) -> Vec<Rgb> {
        (1..=count).map(|i| Rgb::new(i as u8, 0, 0)).collect()
    }

    fn reds(frame: &[Rgb]) -> Vec<u8> {
        frame.iter().map(|c| c.r).collect()
    }

    #[test]
    fn order_crosses_devices_and_runs_backwards() {
        let order = [
            segment("hub", "fan", Some((2, 0))),
            segment("ram", "bar", None),
            segment("hub", "pump", Some((1, 2))),
        ];
        let layout = Layout::new(&order, &zones()).unwrap();
        assert_eq!(layout.len(), 7);
        let mut frames = BTreeMap::from([("hub".to_string(), vec![Rgb::new(99, 0, 0); 7])]);
        layout.apply(&numbered(7), &mut frames);
        assert_eq!(reds(&frames["hub"]), [99, 6, 7, 99, 3, 2, 1]);
        assert_eq!(reds(&frames["ram"]), [4, 5]);
    }

    #[test]
    fn missing_device_is_skipped() {
        let order = [
            segment("gone", "any", Some((5, 9))),
            segment("ram", "bar", None),
        ];
        let layout = Layout::new(&order, &zones()).unwrap();
        let mut frames = BTreeMap::new();
        layout.apply(&numbered(layout.len()), &mut frames);
        assert_eq!(frames.len(), 1);
        assert_eq!(reds(&frames["ram"]), [1, 2]);
        assert!(Layout::new(&order[..1], &zones()).unwrap().is_empty());
    }

    #[test]
    fn leds_in_a_row_are_equally_far() {
        let mut zones = zones();
        let hub = zones.get_mut("hub").unwrap();
        hub[0].places = vec![(0, 10), (0, 30), (5, 10), (5, 20)];
        let places = |order: &[Segment], across, backwards| {
            Layout::new(order, &zones)
                .unwrap()
                .places(across, backwards)
        };
        let pump = [segment("hub", "pump", None)];
        let third = 1.0 / 3.0;
        for (across, backwards, wanted) in [
            (false, false, [0.0, 2.0 * third, 0.0, third]),
            (false, true, [2.0 * third, 0.0, 2.0 * third, third]),
            (true, false, [0.0, 0.0, 0.5, 0.5]),
            (true, true, [0.5, 0.5, 0.0, 0.0]),
        ] {
            let got = places(&pump, across, backwards).unwrap();
            let near = got.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 1e-9);
            assert!(near && got.len() == 4, "{got:?} instead of {wanted:?}");
        }
        let one = [segment("hub", "pump", Some((1, 1)))];
        assert_eq!(places(&one, false, false).unwrap(), [0.0]);
        let gone = [segment("gone", "any", None)];
        assert!(places(&gone, false, false).unwrap().is_empty());
        let error = places(&[segment("ram", "bar", None)], false, false).unwrap_err();
        assert!(error.to_string().contains("`ram` does not say"), "{error}");
    }

    #[test]
    fn mistakes_are_errors() {
        for (order, problem) in [
            (vec![segment("hub", "bar", None)], "no such zone"),
            (vec![segment("hub", "fan", Some((0, 3)))], "do not fit"),
            (vec![segment("hub", "fan", Some((3, 0)))], "do not fit"),
            (
                vec![
                    segment("hub", "fan", None),
                    segment("hub", "fan", Some((1, 1))),
                ],
                "listed twice",
            ),
        ] {
            let error = Layout::new(&order, &zones()).unwrap_err().to_string();
            assert!(error.contains(problem), "{error}");
        }
    }

    proptest! {
        /// Every zone once, in any order and direction: each color lands on exactly one LED.
        #[test]
        fn every_led_gets_one_color(
            sizes in prop::collection::vec((0usize..3, 1usize..20, any::<bool>()), 1..8),
            keys in prop::collection::vec(any::<u32>(), 8),
        ) {
            let mut zones: BTreeMap<String, Vec<Zone>> = BTreeMap::new();
            let mut order = Vec::new();
            for (i, &(device, leds, backwards)) in sizes.iter().enumerate() {
                let (device, name) = (format!("d{device}"), format!("z{i}"));
                let range = if backwards { (leds - 1, 0) } else { (0, leds - 1) };
                order.push((keys[i], segment(&device, &name, Some(range))));
                zones.entry(device).or_default().push(Zone::new(name, leds));
            }
            order.sort_by_key(|(key, _)| *key);
            let order: Vec<_> = order.into_iter().map(|(_, s)| s).collect();

            let layout = Layout::new(&order, &zones).unwrap();
            let total: usize = sizes.iter().map(|s| s.1).sum();
            prop_assert_eq!(layout.len(), total);
            let colors = numbered(total);
            let mut frames = BTreeMap::new();
            layout.apply(&colors, &mut frames);
            let mut landed: Vec<u8> = frames.values().flat_map(|f| reds(f)).collect();
            landed.sort_unstable();
            prop_assert_eq!(landed, reds(&colors));
        }

        #[test]
        fn wrong_number_of_colors_is_harmless(count in 0usize..20) {
            let layout = Layout::new(&[segment("hub", "fan", None)], &zones()).unwrap();
            let mut frames = BTreeMap::new();
            layout.apply(&numbered(count), &mut frames);
            prop_assert_eq!(frames["hub"].len(), 7);
        }
    }
}
