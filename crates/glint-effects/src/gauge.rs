//! Live values for screens, drawn as rings with a number, after the arcs of OpenLinkHub.

use std::f32::consts::{PI, TAU};

use ab_glyph::{Font, FontRef, Glyph, PxScale, ScaleFont, VariableFont, point};
use glint_core::{Area, Frame, Rgb};

use crate::color::{lerp_color, rgb};

/// Teko by the Teko Project Authors, SIL Open Font License 1.1, see `font/OFL.txt`.
const FONT: &[u8] = include_bytes!("font/teko.ttf");
const WEIGHT: f32 = 500.0;
/// The part of a ring above the value.
const TRACK: Rgb = Rgb::new(38, 38, 38);
pub const MAX_GAUGES: usize = 2;

/// All lengths are shares of the shorter side of the screen.
const RADIUS: f32 = 0.435;
const HALF_WIDTH: f32 = 0.04;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Gauge {
    /// `None` if it cannot be read, shown as `--` with an empty ring.
    pub value: Option<u32>,
    /// The value that fills the ring.
    pub max: u32,
    /// Below the number.
    pub label: String,
    /// Along the ring, from 0 to `max`.
    pub colors: Vec<Rgb>,
    pub text: Rgb,
    /// Without a ring only number and label are shown.
    pub ring: bool,
}

/// Gauges on a transparent ground.
#[derive(Debug)]
pub struct Layer {
    width: u16,
    height: u16,
    /// Color and opacity of each pixel, while the gauges are drawn. Empty afterwards.
    pixels: Vec<(Rgb, f32)>,
    /// The pixels that are not transparent, by their place: a number in the middle covers only a
    /// small part of the screen, and a frame needs only these.
    lit: Vec<(usize, Rgb, f32)>,
    /// All of these are in here.
    area: Area,
}

impl Layer {
    /// One gauge fills a ring. Two take the left and the right half.
    pub fn new(gauges: &[Gauge], width: u16, height: u16) -> Self {
        let pixels = vec![(Rgb::BLACK, 0.0); usize::from(width) * usize::from(height)];
        let mut layer = Self {
            width,
            height,
            pixels,
            lit: Vec::new(),
            area: Area::all((width, height)),
        };
        match gauges {
            [] => {}
            [one] => {
                let ring = Ring {
                    start: PI / 6.0,
                    sweep: TAU - PI / 3.0,
                    mirrored: false,
                };
                layer.ring(one, &ring);
                layer.text(one, 0.0, 0.5, 0.6);
            }
            [left, right, ..] => {
                for (gauge, mirrored, x) in [(left, false, -0.185), (right, true, 0.185)] {
                    let ring = Ring {
                        start: PI / 12.0,
                        sweep: PI - PI / 6.0,
                        mirrored,
                    };
                    layer.ring(gauge, &ring);
                    layer.text(gauge, x, 0.32, 0.31);
                }
            }
        }
        let pixels = std::mem::take(&mut layer.pixels).into_iter().enumerate();
        let lit = pixels.filter(|(_, (_, opacity))| *opacity > 0.0);
        layer.lit = lit
            .map(|(at, (color, opacity))| (at, color, opacity))
            .collect();
        let across = usize::from(width).max(1);
        let pixel = |(at, _, _): &(usize, Rgb, f32)| Area {
            x: (at % across) as u16,
            y: (at / across) as u16,
            width: 1,
            height: 1,
        };
        let area = layer.lit.iter().map(pixel).reduce(Area::union);
        layer.area = area.unwrap_or(Area::all((0, 0)));
        layer
    }

    /// The part of the screen that the gauges cover.
    pub fn area(&self) -> Area {
        self.area
    }

    /// Draws the gauges onto this area of a picture.
    pub fn draw(&self, area: Area, frame: &mut Frame) {
        let (below, _) = frame.rgb.as_chunks_mut::<3>();
        for &(at, color, opacity) in &self.lit {
            let below = area.place(at, self.width).and_then(|at| below.get_mut(at));
            let Some(below) = below else {
                continue;
            };
            let [r, g, b] = *below;
            let mixed = mix(Rgb::new(r, g, b), color, opacity.into());
            *below = [mixed.r, mixed.g, mixed.b];
        }
    }

    fn side(&self) -> f32 {
        self.width.min(self.height).into()
    }

    fn center(&self) -> (f32, f32) {
        (f32::from(self.width) / 2.0, f32::from(self.height) / 2.0)
    }

    fn ring(&mut self, gauge: &Gauge, ring: &Ring) {
        if !gauge.ring {
            return;
        }
        let (side, (cx, cy)) = (self.side(), self.center());
        let (radius, half) = (RADIUS * side, HALF_WIDTH * side);
        let part = gauge.value.unwrap_or(0) as f32 / gauge.max.max(1) as f32;
        let filled = part.min(1.0) * ring.sweep;
        let width = usize::from(self.width);
        for (i, pixel) in self.pixels.iter_mut().enumerate() {
            let x = (i % width) as f32 + 0.5 - cx;
            let y = (i / width) as f32 + 0.5 - cy;
            let place = ring.place(x, y);
            let cover = |end: f32| (half - distance(place, radius, end) + 0.5).clamp(0.0, 1.0);
            let track = cover(ring.sweep);
            if track > 0.0 {
                let value = if filled > 0.0 { cover(filled) } else { 0.0 };
                let color = gradient(&gauge.colors, nearest(place.0, filled) / ring.sweep);
                *pixel = (mix(TRACK, color, value.into()), track);
            }
        }
    }

    /// The number around the height of the center and the label below. `x`, `size` and `widest` are
    /// shares of the side.
    fn text(&mut self, gauge: &Gauge, x: f32, size: f32, widest: f32) {
        let number = gauge.value.map_or("--".into(), |v| v.to_string());
        // The gap of a ring is at the bottom, so the text is a little lower there.
        let middle = if gauge.ring { 0.045 } else { 0.0 };
        self.line(&number, (x, middle), size, widest, gauge.text);
        let below = middle + size * 0.22 + 0.07;
        self.line(&gauge.label, (x, below), size * 0.24, widest, gauge.text);
    }

    /// Centered around `x`, with the middle of its digits at `y`. Long text is made smaller.
    fn line(&mut self, text: &str, (x, y): (f32, f32), size: f32, widest: f32, color: Rgb) {
        let Ok(mut font) = FontRef::try_from_slice(FONT) else {
            return;
        };
        font.set_variation(b"wght", WEIGHT);
        let side = self.side();
        let wide = |scale| layout(&font, text, scale).1;
        let mut scale = PxScale::from(size * side);
        let shrink = widest * side / wide(scale).max(1.0);
        if shrink < 1.0 {
            scale = PxScale::from(scale.y * shrink);
        }
        let (glyphs, length) = layout(&font, text, scale);
        let digit = font.glyph_id('0').with_scale(scale);
        let height = font
            .outline_glyph(digit)
            .map_or(0.0, |g| g.px_bounds().height());
        let (cx, cy) = self.center();
        let left = cx + x * side - length / 2.0;
        let base = cy + (y - 0.045) * side + height / 2.0;
        for mut glyph in glyphs {
            glyph.position.x += left;
            glyph.position.y = base;
            let Some(outline) = font.outline_glyph(glyph) else {
                continue;
            };
            let corner = outline.px_bounds().min;
            outline.draw(|dx, dy, opacity| {
                let (px, py) = (
                    corner.x as i64 + i64::from(dx),
                    corner.y as i64 + i64::from(dy),
                );
                self.dot(px, py, color, opacity);
            });
        }
    }

    fn dot(&mut self, x: i64, y: i64, color: Rgb, opacity: f32) {
        let (width, height) = (i64::from(self.width), i64::from(self.height));
        if (0..width).contains(&x) && (0..height).contains(&y) {
            // Neighbors may touch. Text and rings never do.
            if let Some(pixel) = self.pixels.get_mut((y * width + x) as usize)
                && opacity > pixel.1
            {
                *pixel = (color, opacity.min(1.0));
            }
        }
    }
}

fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    rgb(lerp_color(a, b, t))
}

struct Ring {
    /// Angles from the bottom, clockwise.
    start: f32,
    sweep: f32,
    /// Counterclockwise instead.
    mirrored: bool,
}

impl Ring {
    /// The angle of a point since the start of the ring, and its distance from the center.
    fn place(&self, x: f32, y: f32) -> (f32, f32) {
        let x = if self.mirrored { -x } else { x };
        let angle = (-x).atan2(y) - self.start;
        (angle.rem_euclid(TAU), x.hypot(y))
    }
}

/// The closest angle of an arc from 0 to `end`.
fn nearest(angle: f32, end: f32) -> f32 {
    if angle <= end {
        angle
    } else if angle - end < TAU - angle {
        end
    } else {
        0.0
    }
}

/// How far a point is from an arc, which makes round ends.
fn distance((angle, r): (f32, f32), radius: f32, end: f32) -> f32 {
    let aside = angle - nearest(angle, end);
    if aside == 0.0 {
        return (r - radius).abs();
    }
    (r * r + radius * radius - 2.0 * r * radius * aside.cos())
        .max(0.0)
        .sqrt()
}

fn gradient(colors: &[Rgb], at: f32) -> Rgb {
    let place = at.clamp(0.0, 1.0) * colors.len().saturating_sub(1) as f32;
    let first = place as usize;
    let mut from = colors.iter().copied().skip(first);
    let Some(a) = from.next() else {
        return Rgb::BLACK;
    };
    // The last color has no next one.
    let b = from.next().unwrap_or(a);
    mix(a, b, f64::from(place) - first as f64)
}

/// Glyphs side by side on one line, and their width.
fn layout(font: &FontRef<'_>, text: &str, scale: PxScale) -> (Vec<Glyph>, f32) {
    let scaled = font.as_scaled(scale);
    let mut x = 0.0;
    let mut glyphs = Vec::new();
    for letter in text.chars() {
        let id = font.glyph_id(letter);
        glyphs.push(id.with_scale_and_position(scale, point(x, 0.0)));
        x += scaled.h_advance(id);
    }
    (glyphs, x)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgb = Rgb::new(255, 0, 0);
    const BLUE: Rgb = Rgb::new(0, 0, 255);
    const WHITE: Rgb = Rgb::new(255, 255, 255);

    fn gauge(value: Option<u32>) -> Gauge {
        Gauge {
            value,
            max: 100,
            label: "CPU °C".into(),
            colors: vec![RED, BLUE],
            text: WHITE,
            ring: true,
        }
    }

    fn over(layer: &Layer, picture: &Frame) -> Frame {
        let mut frame = picture.clone();
        layer.draw(Area::all((frame.width, frame.height)), &mut frame);
        frame
    }

    fn drawn(gauges: &[Gauge], width: u16, height: u16) -> Frame {
        let black = Frame::solid(width, height, Rgb::BLACK);
        over(&Layer::new(gauges, width, height), &black)
    }

    /// The color on the middle of the ring, at an angle from the bottom, clockwise.
    fn on_ring(frame: &Frame, degrees: f32) -> Rgb {
        let side = f32::from(frame.width);
        let (sin, cos) = degrees.to_radians().sin_cos();
        let x = (side / 2.0 - sin * RADIUS * side) as usize;
        let y = (side / 2.0 + cos * RADIUS * side) as usize;
        let at = (y * usize::from(frame.width) + x) * 3;
        Rgb::new(frame.rgb[at], frame.rgb[at + 1], frame.rgb[at + 2])
    }

    fn whites(frame: &Frame) -> usize {
        frame
            .rgb
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|p| **p == [255; 3])
            .count()
    }

    #[test]
    fn a_ring_is_filled_up_to_the_value() {
        let frame = drawn(&[gauge(Some(50))], 480, 480);
        assert_eq!(on_ring(&frame, 0.0), Rgb::BLACK, "the gap");
        let start = on_ring(&frame, 35.0);
        assert!(start.r > 240 && start.b < 15, "{start:?}");
        assert_ne!(on_ring(&frame, 170.0), TRACK);
        assert_eq!(on_ring(&frame, 200.0), TRACK);
        assert!(whites(&frame) > 2000, "a number");
    }

    #[test]
    fn values_beyond_the_scale_fill_the_ring() {
        let full = drawn(&[gauge(Some(100))], 480, 480);
        let more = drawn(&[gauge(Some(4_000_000_000))], 480, 480);
        for degrees in [40.0, 180.0, 320.0] {
            assert_eq!(on_ring(&full, degrees), on_ring(&more, degrees));
            assert_ne!(on_ring(&full, degrees), TRACK);
        }
    }

    #[test]
    fn an_unknown_value_leaves_the_ring_empty() {
        let frame = drawn(&[gauge(None)], 480, 480);
        for degrees in [32.0, 180.0, 320.0] {
            assert_eq!(on_ring(&frame, degrees), TRACK);
        }
        assert!(whites(&frame) > 100, "two dashes");
    }

    #[test]
    fn two_gauges_share_the_ring() {
        let frame = drawn(&[gauge(Some(100)), gauge(Some(0))], 480, 480);
        assert_ne!(on_ring(&frame, 90.0), TRACK, "left");
        assert_eq!(on_ring(&frame, 270.0), TRACK, "right");
        assert_eq!(on_ring(&frame, 180.0), Rgb::BLACK, "between them");
    }

    #[test]
    fn a_gauge_without_a_ring_is_a_number() {
        let mut bare = gauge(Some(50));
        bare.ring = false;
        let frame = drawn(&[bare], 480, 480);
        assert!((0..36).all(|i| on_ring(&frame, i as f32 * 10.0) == Rgb::BLACK));
        assert!(whites(&frame) > 2000);
    }

    #[test]
    fn a_picture_stays_visible_behind() {
        let picture = Frame::solid(64, 32, Rgb::new(1, 2, 3));
        let frame = over(&Layer::new(&[gauge(Some(50))], 64, 32), &picture);
        assert_eq!(frame.rgb[..3], [1, 2, 3]);
        assert_ne!(frame, picture);
    }

    /// No size or text may stop the daemon.
    #[test]
    fn odd_sizes_and_texts_are_drawn() {
        let mut odd = gauge(Some(u32::MAX));
        odd.max = 0;
        odd.label = "\u{1f600}\n é".into();
        odd.colors.clear();
        for (width, height) in [(0, 0), (1, 1), (3, 500), (320, 170)] {
            let frame = drawn(&[odd.clone(), gauge(None)], width, height);
            assert_eq!(
                frame.rgb.len(),
                usize::from(width) * usize::from(height) * 3
            );
        }
    }
}
