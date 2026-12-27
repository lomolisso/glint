//! Effects over a run of LEDs.
//!
//! Formulas ported from OpenLinkHub (GPL-3.0-or-later), `src/rgb`, except `flow`.

use std::f64::consts::PI;
use std::time::Duration;

use glint_core::{Celsius, Rgb};

use crate::Error;
use crate::color::{
    floats, hsv, lerp, lerp_color, mix, pastel_rainbow, rainbow, scale, weigh_color,
};
use crate::random::{Random, seeded_color};

mod layered;
#[cfg(test)]
mod tests;

/// An effect and its settings. Missing settings get the defaults of the effect.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectConfig {
    /// Name of the effect, such as `rainbow`.
    pub effect: String,
    /// Start and end color, or the only one: as many as the defaults, or none. `arc`, `rain` and
    /// `sequential` pick changing colors if both are equal.
    pub colors: Vec<Rgb>,
    /// Colors of `gradient`, `flow` and the temperature effects.
    pub stops: Vec<Stop>,
    /// Seconds per cycle in most effects, so larger is slower. Limited to 0.1 to 10. For
    /// `gradient` and `flow` there is no upper limit, and 0 or less means 5.
    pub speed: Option<f64>,
    /// 0 to 100.
    pub brightness: Option<u8>,
}

/// A color at a place in the gradient from 0 to 1, or at a temperature in Celsius.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stop {
    pub at: f64,
    pub color: Rgb,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Solid,
    ColorPulse,
    ColorShift,
    ColorWarp,
    Gradient,
    /// The gradient laid along the LEDs, moving towards the last one.
    Flow,
    Temperature,
    /// `twist` is the number of rainbows on the LEDs.
    Rainbow {
        twist: f64,
    },
    /// `rate` is the number of turns in four times `speed` seconds.
    PastelRainbow {
        twist: f64,
        rate: f64,
    },
    Watercolor,
    Circle,
    Spinner,
    Wave,
    Marquee,
    Rotator,
    Sequential,
    RotaryStack,
    Storm,
    Flickering,
    Nebula,
    Arc,
    Rain,
    Visor,
}

const RED: Rgb = Rgb::new(255, 0, 0);
const GREEN: Rgb = Rgb::new(0, 255, 0);
const BLUE: Rgb = Rgb::new(0, 0, 255);
const YELLOW: Rgb = Rgb::new(255, 255, 0);
const ORANGE: Rgb = Rgb::new(255, 100, 0);
const CYAN: Rgb = Rgb::new(0, 255, 255);

type Defaults = (
    &'static str,
    Kind,
    f64,
    &'static [Rgb],
    &'static [(f64, Rgb)],
);

/// Every effect with its kind, speed, colors and stops, from `database/rgb.json` of OpenLinkHub.
/// The only list of the effects.
const EFFECTS: &[Defaults] = {
    use Kind::*;
    let spiral = PastelRainbow {
        twist: 5.0,
        rate: 2.0,
    };
    let pastel = PastelRainbow {
        twist: 1.0,
        rate: 4.0,
    };
    &[
        ("off", Solid, 4.0, &[], &[]),
        ("static", Solid, 4.0, &[CYAN], &[]),
        ("colorpulse", ColorPulse, 1.0, &[RED, Rgb::BLACK], &[]),
        ("colorshift", ColorShift, 4.0, &[RED, ORANGE], &[]),
        ("colorwarp", ColorWarp, 1.0, &[], &[]),
        (
            "gradient",
            Gradient,
            10.0,
            &[],
            &[(0.0, RED), (0.33, GREEN), (0.66, BLUE), (1.0, YELLOW)],
        ),
        ("flow", Flow, 8.0, &[], &[(0.0, RED), (0.5, BLUE)]),
        (
            "cpu-temperature",
            Temperature,
            4.0,
            &[],
            &[(20.0, GREEN), (50.0, YELLOW), (95.0, RED)],
        ),
        (
            "gpu-temperature",
            Temperature,
            4.0,
            &[],
            &[(20.0, GREEN), (50.0, YELLOW), (80.0, RED)],
        ),
        (
            "liquid-temperature",
            Temperature,
            4.0,
            &[],
            &[(20.0, GREEN), (40.0, YELLOW), (60.0, RED)],
        ),
        // The reference has no middle color here and mixes with black at 0 instead.
        (
            "probe-temperature",
            Temperature,
            4.0,
            &[],
            &[(0.0, GREEN), (0.0, Rgb::BLACK), (60.0, RED)],
        ),
        ("rainbow", Rainbow { twist: 1.0 }, 4.0, &[], &[]),
        ("spiralrainbow", Rainbow { twist: 3.0 }, 2.0, &[], &[]),
        ("pastelrainbow", pastel, 4.0, &[], &[]),
        ("pastelspiralrainbow", spiral, 2.0, &[], &[]),
        ("watercolor", Watercolor, 8.0, &[], &[]),
        ("circle", Circle, 1.0, &[RED, RED], &[]),
        ("circleshift", Circle, 5.0, &[RED, GREEN], &[]),
        ("spinner", Spinner, 1.0, &[RED, ORANGE], &[]),
        (
            "wave",
            Wave,
            5.0,
            &[Rgb::new(65, 143, 232), Rgb::new(130, 130, 130)],
            &[],
        ),
        ("marquee", Marquee, 5.0, &[CYAN, CYAN], &[]),
        ("rotator", Rotator, 5.0, &[Rgb::new(255, 100, 149)], &[]),
        ("sequential", Sequential, 5.0, &[CYAN, CYAN], &[]),
        ("rotarystack", RotaryStack, 5.0, &[CYAN, CYAN], &[]),
        (
            "storm",
            Storm,
            4.0,
            &[Rgb::new(32, 62, 77), Rgb::new(255, 255, 255)],
            &[],
        ),
        ("flickering", Flickering, 1.0, &[RED, ORANGE], &[]),
        ("nebula", Nebula, 5.0, &[], &[]),
        ("arc", Arc, 2.0, &[CYAN, CYAN], &[]),
        ("rain", Rain, 2.0, &[CYAN, CYAN], &[]),
        ("visor", Visor, 2.0, &[CYAN], &[]),
    ]
};

fn defaults(effect: &str) -> Option<Defaults> {
    EFFECTS.iter().find(|(name, ..)| *name == effect).copied()
}

/// The names of all effects.
pub fn names() -> impl Iterator<Item = &'static str> {
    EFFECTS.iter().map(|(name, ..)| *name)
}

/// Whether the effect shows a temperature, so [`Effect::render`] needs one.
pub fn shows_temperature(effect: &str) -> bool {
    matches!(defaults(effect), Some((_, Kind::Temperature, ..)))
}

/// A running effect.
#[derive(Debug)]
pub struct Effect {
    kind: Kind,
    speed: f64,
    /// 0 to 1.
    brightness: f64,
    start: Rgb,
    end: Rgb,
    /// Sorted, never empty for the effects that use them.
    stops: Vec<Stop>,
    places: Vec<f64>,
    random: Random,
    /// When the current stack of `rotarystack` began.
    stack_start: Duration,
    /// Cycle, start and end color of `colorwarp`.
    warp: Option<(u64, Rgb, Rgb)>,
}

impl Effect {
    /// `seed` drives the random effects, so tests can repeat them.
    pub fn new(config: &EffectConfig, seed: u64) -> Result<Self, Error> {
        let name = &config.effect;
        let invalid = |problem: String| Error::Invalid(format!("effect `{name}`: {problem}"));

        let (_, kind, speed, colors, stops) =
            defaults(name).ok_or_else(|| invalid("unknown name".into()))?;
        let colors = match config.colors.as_slice() {
            [] => colors,
            given if given.len() == colors.len() => given,
            given => {
                let (want, got) = (colors.len(), given.len());
                return Err(invalid(format!("takes {want} colors, not {got}")));
            }
        };
        let start = colors.first().copied().unwrap_or(Rgb::BLACK);
        let end = colors.last().copied().unwrap_or(Rgb::BLACK);

        let stops = if config.stops.is_empty() {
            let stop = |&(at, color): &(f64, Rgb)| Stop { at, color };
            stops.iter().map(stop).collect()
        } else {
            if stops.is_empty() {
                return Err(invalid("takes no stops".into()));
            }
            let range = match kind {
                Kind::Gradient | Kind::Flow => 0.0..=1.0,
                _ => f64::MIN..=f64::MAX,
            };
            if config.stops.len() < 2 || !config.stops.iter().all(|s| range.contains(&s.at)) {
                return Err(invalid(
                    "needs two or more stops, from 0 to 1 in `gradient` and `flow`".into(),
                ));
            }
            let mut stops = config.stops.clone();
            stops.sort_by(|a, b| a.at.total_cmp(&b.at));
            stops
        };

        let speed = config.speed.unwrap_or(speed);
        if !speed.is_finite() {
            return Err(invalid("speed is not a number".into()));
        }
        let speed = match kind {
            Kind::Gradient | Kind::Flow if speed <= 0.0 => 5.0,
            Kind::Gradient | Kind::Flow => speed.max(0.1),
            _ => speed.clamp(0.1, 10.0),
        };
        let brightness = config.brightness.unwrap_or(100);
        if brightness > 100 {
            return Err(invalid(format!("brightness {brightness} is above 100")));
        }
        Ok(Self {
            kind,
            speed,
            brightness: f64::from(brightness) / 100.0,
            start,
            end,
            stops,
            places: Vec::new(),
            random: Random(seed),
            stack_start: Duration::ZERO,
            warp: None,
        })
    }

    /// Where each LED is along `flow`, from 0 to 1. Without one it follows from the order.
    pub fn set_places(&mut self, places: Vec<f64>) {
        self.places = places;
    }

    /// Whether the picture changes with time alone.
    pub fn moves(&self) -> bool {
        !matches!(self.kind, Kind::Solid | Kind::Temperature)
    }

    /// Fills `leds` for the time since the effect started. `temperature` is for the effects that
    /// show one, and `None` while its source has failed, which shows the hottest color.
    pub fn render(&mut self, time: Duration, temperature: Option<Celsius>, leds: &mut [Rgb]) {
        if leds.is_empty() {
            return;
        }
        let Self {
            speed,
            brightness,
            start,
            end,
            ..
        } = *self;
        let count = leds.len() as f64;
        let place = |i: usize| i as f64 / count;
        // Some effects of the reference use whole milliseconds, the others float seconds.
        let seconds = time.as_secs_f64();
        let millis = time.as_millis() as f64;
        let cycles = millis / (speed * 1000.0);
        let (cycle, progress) = (cycles as u64, cycles % 1.0);

        match self.kind {
            Kind::Solid => leds.fill(scale(floats(start), brightness)),
            Kind::ColorPulse => leds.fill(mix(start, end, progress, brightness)),
            Kind::ColorShift => {
                let (from, to) = alternate(cycle, start, end);
                leds.fill(scale(lerp_color(from, to, progress), brightness));
            }
            Kind::ColorWarp => {
                let (from, to) = self.warp(cycle);
                leds.fill(scale(lerp_color(from, to, progress), brightness));
            }
            Kind::Gradient => leds.fill(scale(self.gradient(seconds / speed % 1.0), brightness)),
            Kind::Flow => {
                let turns = seconds / speed % 1.0;
                fill(leds, |i| {
                    let place = self.places.get(i).copied().unwrap_or_else(|| place(i));
                    let at = (turns + 1.0 - place) % 1.0;
                    scale(self.gradient(at), brightness)
                });
            }
            Kind::Temperature => {
                let color = self.heat(temperature.map_or(f64::INFINITY, Celsius::get));
                leds.fill(scale(color, brightness));
            }
            Kind::Rainbow { twist } => {
                let turns = seconds * (4.0 / speed) / 4.0;
                fill(leds, |i| {
                    let color = rainbow(i as f64 * twist / count + turns);
                    scale(floats(color), brightness)
                });
            }
            Kind::PastelRainbow { twist, rate } => {
                let turns = seconds * (rate / speed) / 4.0;
                fill(leds, |i| {
                    let color = pastel_rainbow(i as f64 * twist / count + turns);
                    scale(floats(color), brightness)
                });
            }
            Kind::Watercolor => {
                let turns = seconds / speed * 4.0;
                fill(leds, |i| {
                    let color = hsv((place(i) + turns) % 1.0 * 360.0, 0.4, 1.0);
                    scale(floats(color), brightness)
                });
            }
            Kind::Circle => fill(leds, |i| {
                let distance = layered::ring_distance(progress, place(i));
                let fade = (distance * PI * 6.0).cos().max(0.0);
                scale(floats(mix(start, end, place(i), brightness)), fade)
            }),
            Kind::Spinner => {
                let lit = (progress * count) as usize;
                leds.fill(Rgb::BLACK);
                // The reference mixes over 40 LEDs and runs out of range on longer runs.
                if let Some(led) = leds.get_mut(lit) {
                    *led = mix(start, end, (lit as f64 / 40.0).min(1.0), brightness);
                }
            }
            Kind::Wave => {
                let shift = millis / (speed * 100.0);
                fill(leds, |i| {
                    let wave = 0.5 * (1.0 + (2.0 * PI * ((shift + i as f64) / speed)).sin());
                    let color = scale(lerp_color(start, end, wave), brightness);
                    scale(floats(color), wave)
                });
            }
            Kind::Marquee => {
                let offset = (progress * 4.0) as usize;
                let t = 2.0 * progress.min(1.0 - progress);
                let color = mix(start, end, t, brightness);
                fill(leds, |i| match (i + offset) % 4 {
                    0 | 1 => color,
                    _ => Rgb::BLACK,
                });
            }
            Kind::Rotator => {
                let hue = (millis / speed / 2.0) as u64 % 360;
                fill(leds, |i| {
                    let hue = (hue + i as u64 * 5) % 360;
                    let color = floats(start).map(|c| rotator(hue, c));
                    scale(color, brightness)
                });
            }
            Kind::Sequential => {
                let (current, previous) = if start != end {
                    alternate(cycle, start, end)
                } else if cycle == 0 {
                    (seeded_color(0), Rgb::BLACK)
                } else {
                    (seeded_color(cycle), seeded_color(cycle - 1))
                };
                let step = (progress * count) as usize;
                fill(leds, |i| {
                    let color = if i <= step { current } else { previous };
                    scale(floats(color), brightness)
                });
            }
            Kind::RotaryStack => {
                let millis = time.saturating_sub(self.stack_start).as_millis() as f64;
                let cycles = millis / (speed * 1000.0);
                let free = leds.len().saturating_sub(cycles as usize);
                let moving = (cycles % 1.0 * free as f64) as usize;
                fill(leds, |i| {
                    let color = if i >= free {
                        end
                    } else if i <= moving {
                        start
                    } else {
                        Rgb::BLACK
                    };
                    scale(floats(color), brightness)
                });
                if free == 0 {
                    self.stack_start = time;
                }
            }
            Kind::Storm => fill(leds, |_| {
                let flash = self.random.unit() < 0.001;
                scale(floats(if flash { end } else { start }), brightness)
            }),
            Kind::Flickering => {
                // The reference panics on a speed below 1. A chance of 1 in 1 never flickers.
                let odds = count * speed.trunc().max(1.0);
                fill(leds, |i| {
                    if (self.random.unit() * odds) as u64 == 1 {
                        Rgb::BLACK
                    } else {
                        mix(start, end, place(i), brightness)
                    }
                });
            }
            Kind::Nebula => {
                let shift = millis / (speed * 5000.0) % 1.0;
                fill(leds, |i| {
                    if self.random.unit() < 0.001 {
                        hsv(self.random.unit() * 360.0, 0.8, brightness)
                    } else {
                        nebula(place(i) + shift, brightness)
                    }
                });
            }
            Kind::Arc => layered::arc(seconds * (10.0 / speed), start, end, brightness, leds),
            Kind::Rain => layered::rain(seconds, speed, start, end, brightness, leds),
            Kind::Visor => {
                let last = count - 1.0;
                // One LED has no way to go, and the reference divides by zero.
                let way = millis / 1000.0 * (10.0 / speed) % (2.0 * last).max(1.0);
                let center = way.min(2.0 * last - way).max(0.0);
                let color = floats(scale(floats(start), brightness));
                fill(leds, |i| {
                    let distance = (i as f64 - center).abs() / 3.0;
                    scale(color, (-0.5 * distance * distance).exp())
                });
            }
        }
    }

    /// The colors of this cycle. The end color of a cycle starts the next one.
    fn warp(&mut self, cycle: u64) -> (Rgb, Rgb) {
        let brightness = self.brightness;
        let mut pick = || scale(floats(self.random.color()), brightness);
        let (from, to) = match self.warp {
            None => (pick(), pick()),
            Some((last, from, to)) if last == cycle => (from, to),
            Some((_, _, to)) => (to, pick()),
        };
        self.warp = Some((cycle, from, to));
        (from, to)
    }

    /// `at` from 0 to 1. The last stop runs into the first one.
    fn gradient(&self, at: f64) -> [f64; 3] {
        let [first, .., last] = self.stops.as_slice() else {
            // `new` takes no single stop.
            return [0.0; 3];
        };
        let next = self.stops.partition_point(|s| s.at <= at);
        let (before, after) = self.stops.split_at(next);
        let (a, b, t) = match (before.last(), after.first()) {
            (Some(a), Some(b)) => (a, b, (at - a.at) / (b.at - a.at)),
            (Some(_), None) => (last, first, (at - last.at) / (1.0 - last.at + first.at)),
            // The reference shows black before the first stop.
            (None, _) => {
                let t = (at + 1.0 - last.at) / (1.0 - last.at + first.at);
                (last, first, t)
            }
        };
        if a.color == b.color {
            // Rounding would make a color flicker that stands still, and send it again each time.
            return floats(a.color);
        }
        weigh_color(a.color, b.color, t)
    }

    fn heat(&self, degrees: f64) -> [f64; 3] {
        let next = self.stops.partition_point(|s| s.at < degrees);
        let (below, above) = self.stops.split_at(next);
        match (below.last(), above.first()) {
            (Some(a), Some(b)) => lerp_color(a.color, b.color, (degrees - a.at) / (b.at - a.at)),
            (Some(end), None) | (None, Some(end)) => floats(end.color),
            // `new` takes no empty list.
            (None, None) => [0.0; 3],
        }
    }
}

fn fill(leds: &mut [Rgb], mut color: impl FnMut(usize) -> Rgb) {
    for (i, led) in leds.iter_mut().enumerate() {
        *led = color(i);
    }
}

fn alternate(cycle: u64, start: Rgb, end: Rgb) -> (Rgb, Rgb) {
    if cycle.is_multiple_of(2) {
        (start, end)
    } else {
        (end, start)
    }
}

/// The blue part of the reference's own HSV. It is no real HSV: `x` can be negative and wraps.
fn rotator(hue: u64, component: f64) -> f64 {
    let v = component / 255.0;
    let sector = hue / 60;
    let x = v * (1.0 - (hue as f64 / 60.0 - (sector * 2) as f64).abs());
    let blue = match sector {
        0 | 1 => 0.0,
        3 | 4 => v,
        _ => x,
    };
    f64::from((blue * 255.0) as i64 as u8)
}

fn nebula(position: f64, brightness: f64) -> Rgb {
    let t = ((position * PI * 2.0).sin() + 1.0) * 0.5;
    let (hue, value) = if t < 0.45 {
        (lerp(220.0, 300.0, t / 0.45), 0.4 + 0.5 * t)
    } else if t < 0.75 {
        (lerp(300.0, 180.0, (t - 0.45) / 0.30), 0.6)
    } else {
        (lerp(180.0, 220.0, (t - 0.75) / 0.25), 0.5)
    };
    hsv(hue, 0.9, value * brightness * 0.6)
}
