//! The effects that add up rings or drops.
//!
//! Formulas ported from OpenLinkHub (GPL-3.0-or-later), `arc.go` and `rain.go`.

use std::f64::consts::PI;

use glint_core::Rgb;

use super::fill;
use crate::color::{floats, hsv_floats, lerp_color, scale};
use crate::random::hash01;

/// Distance of two places on a ring with a length of 1.
pub fn ring_distance(a: f64, b: f64) -> f64 {
    let d = (a - b).abs();
    if d > 0.5 { 1.0 - d } else { d }
}

/// A light that turns on an outer ring of 24 LEDs and on an inner one with the rest. Runs of
/// less than 16 LEDs are one ring.
pub fn arc(elapsed: f64, start: Rgb, end: Rgb, brightness: f64, leds: &mut [Rgb]) {
    let count = leds.len();
    let outer = if count < 16 { count } else { 24 };
    let turns = elapsed / 10.0;
    fill(leds, |i| {
        let (place, center, width, hue, phase) = if i < outer {
            (i as f64 / outer as f64, turns % 1.0, 0.23, 0.0, 0.0)
        } else {
            let place = (i - outer) as f64 / (count - outer) as f64;
            (place, (0.18 + turns) % 1.0, 0.36, 0.38, 0.18)
        };
        let distance = ring_distance(place, center);
        let light = if distance < width {
            0.5 * (1.0 + (PI * (distance / width)).cos())
        } else {
            0.0
        };
        let color = if start == end {
            hsv_floats((elapsed / 40.0 + hue + place * 0.3) % 1.0, 0.92, 1.0)
        } else {
            let angle = 2.0 * PI * elapsed / 40.0 + 2.0 * PI * (place + phase);
            lerp_color(start, end, 0.5 + 0.5 * angle.sin())
        };
        let light = (0.02 + light).min(1.0);
        scale(color.map(|x| x.round() * light), brightness)
    });
}

/// Drops that light up on random LEDs and fade. The brightest of the last six wins.
pub fn rain(seconds: f64, speed: f64, start: Rgb, end: Rgb, brightness: f64, leds: &mut [Rgb]) {
    // Only these three speeds exist in the reference. All others rain at full rate.
    let rate = match speed {
        1.0 => 0.5,
        2.0 => 0.3,
        3.0 => 0.1,
        _ => 1.0,
    };
    let interval = 0.115 / rate;
    let life = 0.55 / f64::sqrt(rate);
    let chance = 0.18 + (rate - 1.0) * 0.035;
    let newest = (seconds / interval).floor();

    fill(leds, |i| {
        let led = (i + 1) as f64;
        let mut brightest = 0.0;
        let mut color = [0.0; 3];
        for back in 0..6 {
            let slot = newest - f64::from(back);
            if slot < 0.0 || hash01([slot, led, 10.0]) > chance {
                continue;
            }
            let age = seconds - (slot * interval + hash01([slot, led, 20.0]) * interval);
            if !(0.0..=life).contains(&age) {
                continue;
            }
            let age = age / life;
            let light = (1.0 - age).powf(1.9) * (0.78 + 0.22 * hash01([slot, led, 30.0]));
            if light > brightest {
                brightest = light;
                let base = if start == end {
                    hsv_floats(
                        hash01([slot, led, 1.0]) % 1.0,
                        0.85 + 0.15 * hash01([slot, led, 2.0]),
                        0.90 + 0.10 * hash01([slot, led, 3.0]),
                    )
                } else {
                    floats(if age < 0.5 { start } else { end })
                };
                color = base.map(|x| x * light);
            }
        }
        scale(color, brightness)
    });
}
