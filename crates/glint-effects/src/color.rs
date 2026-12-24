//! Color math of the effects. Ported from OpenLinkHub (GPL-3.0-or-later), `src/rgb`.
//!
//! Fractions are dropped, not rounded, and after the same steps as in the reference.

use glint_core::Rgb;

/// Components from 0 to 255 with their fraction.
pub type Floats = [f64; 3];

pub fn floats(c: Rgb) -> Floats {
    [c.r, c.g, c.b].map(f64::from)
}

/// Drops the fractions.
pub fn rgb([r, g, b]: Floats) -> Rgb {
    Rgb::new(r as u8, g as u8, b as u8)
}

pub fn scale(c: Floats, factor: f64) -> Rgb {
    rgb(c.map(|x| x * factor))
}

pub fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

pub fn lerp_color(a: Rgb, b: Rgb, t: f64) -> Floats {
    each(a, b, |a, b| lerp(a, b, t))
}

/// Like [`lerp_color`], but with the other rounding error that some effects have.
pub fn weigh_color(a: Rgb, b: Rgb, t: f64) -> Floats {
    each(a, b, |a, b| a * (1.0 - t) + b * t)
}

/// Joins two colors, one component at a time.
fn each(a: Rgb, b: Rgb, join: impl Fn(f64, f64) -> f64) -> Floats {
    [(a.r, b.r), (a.g, b.g), (a.b, b.b)].map(|(a, b)| join(a.into(), b.into()))
}

/// Mixes, drops the fractions, then dims.
pub fn mix(a: Rgb, b: Rgb, t: f64, brightness: f64) -> Rgb {
    scale(floats(rgb(weigh_color(a, b, t))), brightness)
}

/// `hue` in degrees.
pub fn hsv(hue: f64, saturation: f64, value: f64) -> Rgb {
    let sector = hue % 360.0 / 60.0;
    let c = value * saturation;
    let x = c * (1.0 - (sector % 2.0 - 1.0).abs());
    let m = value - c;
    let color = match sector as u8 {
        0 => [c, x, 0.0],
        1 => [x, c, 0.0],
        2 => [0.0, c, x],
        3 => [0.0, x, c],
        4 => [x, 0.0, c],
        _ => [c, 0.0, x],
    };
    rgb(color.map(|v| (v + m) * 255.0))
}

/// `hue` from 0 to 1. Keeps the fractions, for arc and rain.
pub fn hsv_floats(hue: f64, s: f64, v: f64) -> Floats {
    let sector = hue * 6.0;
    let f = sector.fract();
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    let color = match sector as u8 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    };
    color.map(|x| x * 255.0)
}

/// `position` runs through the colors once from 0 to 1, and repeats.
pub fn rainbow(position: f64) -> Rgb {
    let p = position % 1.0;
    let color = if p < 0.2 {
        [1.0, p / 0.2, 0.0]
    } else if p < 0.4 {
        [1.0 - (p - 0.2) / 0.2, 1.0, 0.0]
    } else if p < 0.6 {
        [0.0, 1.0, (p - 0.4) / 0.2]
    } else if p < 0.8 {
        [0.0, 1.0 - (p - 0.6) / 0.2, 1.0]
    } else {
        let f = (p - 0.8) / 0.2;
        [f, 0.0, 1.0 - f]
    };
    scale(color, 255.0)
}

const PASTEL: [Rgb; 20] = [
    Rgb::new(244, 253, 255),
    Rgb::new(255, 218, 247),
    Rgb::new(255, 140, 230),
    Rgb::new(254, 96, 219),
    Rgb::new(255, 17, 206),
    Rgb::new(254, 28, 206),
    Rgb::new(255, 106, 225),
    Rgb::new(255, 184, 241),
    Rgb::new(255, 230, 248),
    Rgb::new(255, 255, 203),
    Rgb::new(255, 255, 155),
    Rgb::new(255, 255, 80),
    Rgb::new(255, 255, 33),
    Rgb::new(216, 250, 52),
    Rgb::new(161, 244, 119),
    Rgb::new(105, 237, 185),
    Rgb::new(14, 208, 250),
    Rgb::new(37, 210, 255),
    Rgb::new(114, 227, 255),
    Rgb::new(159, 235, 253),
];

pub fn pastel_rainbow(position: f64) -> Rgb {
    let x = position % 1.0 * PASTEL.len() as f64;
    let i = x as usize;
    let (Some(&a), Some(&b)) = (PASTEL.get(i), PASTEL.get((i + 1) % PASTEL.len())) else {
        // Never: `x` is below the length.
        return Rgb::BLACK;
    };
    rgb(lerp_color(a, b, x.fract()))
}
