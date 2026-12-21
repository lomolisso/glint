//! Lines that circle the center of a screen, after the animated background of OpenLinkHub, but
//! drawn live in any colors.

use std::f32::consts::{PI, TAU};
use std::time::Duration;

use glint_core::{Frame, Rgb};

use crate::color::{lerp_color, rgb};

/// Lines at one distance from the center.
struct Track {
    /// Shares of the shorter side of the screen.
    radius: f32,
    width: f32,
    /// How many lines, and the share of the circle that each one covers.
    lines: f32,
    length: f32,
    /// Rounds in the time of one round. Whole numbers, so the animation has no jump. Negative is
    /// counterclockwise.
    rounds: f64,
    /// Where the first line starts, as a share of the circle.
    start: f32,
}

const fn track(radius: f32, width: f32, lines: f32, length: f32, rounds: f64, start: f32) -> Track {
    Track {
        radius,
        width,
        lines,
        length,
        rounds,
        start,
    }
}

const TRACKS: [Track; 6] = [
    track(0.310, 0.009, 2.0, 0.34, 2.0, 0.10),
    track(0.342, 0.014, 1.0, 0.62, -1.0, 0.35),
    track(0.374, 0.009, 3.0, 0.22, 3.0, 0.00),
    track(0.407, 0.019, 2.0, 0.32, 1.0, 0.55),
    track(0.441, 0.009, 3.0, 0.24, -2.0, 0.20),
    track(0.473, 0.014, 1.0, 0.70, 1.0, 0.80),
];
/// How far the glow of a line reaches, in widths of the line.
const GLOW: f32 = 2.2;
const GLOW_LIGHT: f32 = 0.28;
/// Light of the circle that a line runs on.
const REST: f32 = 0.07;

/// A pixel near a track.
struct Spot {
    at: usize,
    /// Share of the circle from the top, clockwise.
    turn: f32,
    /// Light of the line and of its glow.
    line: f32,
    glow: f32,
}

pub struct Orbit {
    side: f32,
    tracks: Vec<Vec<Spot>>,
    /// The colors around the circle, the last one runs back into the first.
    colors: Vec<Rgb>,
}

const COLORS: usize = 256;

impl Orbit {
    pub fn new(colors: &[Rgb], width: u16, height: u16) -> Self {
        let side = f32::from(width.min(height));
        let (cx, cy) = (f32::from(width) / 2.0, f32::from(height) / 2.0);
        let spots = |track: &Track| {
            let (radius, half) = (track.radius * side, track.width * side / 2.0);
            let reach = half * 2.0 * GLOW;
            let mut spots = Vec::new();
            for y in 0..height {
                for x in 0..width {
                    let (dx, dy) = (f32::from(x) + 0.5 - cx, f32::from(y) + 0.5 - cy);
                    let away = (dx.hypot(dy) - radius).abs();
                    if away < half + reach {
                        let fade = 1.0 - (away - half).max(0.0) / reach;
                        spots.push(Spot {
                            at: usize::from(y) * usize::from(width) + usize::from(x),
                            turn: (dx.atan2(-dy) / TAU).rem_euclid(1.0),
                            line: (half - away + 0.5).clamp(0.0, 1.0),
                            glow: fade * fade * GLOW_LIGHT,
                        });
                    }
                }
            }
            spots
        };
        Self {
            side,
            tracks: TRACKS.iter().map(spots).collect(),
            colors: around(colors),
        }
    }

    /// Adds the lines to a picture of the same size. `turns` counts the rounds since the start.
    pub fn draw(&self, time: Duration, round: Duration, frame: &mut Frame) {
        let turns = time.as_secs_f64() / round.as_secs_f64().max(0.1);
        let (pixels, _) = frame.rgb.as_chunks_mut::<3>();
        for (track, spots) in TRACKS.iter().zip(&self.tracks) {
            let moved = (turns * track.rounds).rem_euclid(1.0) as f32 + track.start;
            let pixels_long = track.length * TAU * track.radius * self.side;
            let reach = track.width * self.side * GLOW;
            // The colors circle too, so a line changes its color on the way.
            let shift = turns.fract() as f32;
            for spot in spots {
                let Some(pixel) = pixels.get_mut(spot.at) else {
                    continue;
                };
                let place = ((spot.turn - moved + 2.0) * track.lines).fract() / track.lines;
                let place = place / track.length;
                let place = if track.rounds > 0.0 {
                    place
                } else {
                    1.0 - place
                };
                // Off the lines `tail` is 0 and only the circle shines, which the full formula below
                // gives too, without its sine. Most spots are glow and stay dark there.
                let light = if (0.0..=1.0).contains(&place) {
                    let tail = tail(place);
                    // Pixels to the head, where the line and its glow end softly.
                    let left = (1.0 - place).max(0.0) * pixels_long;
                    let line = (tail * (left / 1.5).min(1.0)).max(REST);
                    let glow = tail * (left / reach).min(1.0);
                    (spot.line * line).max(spot.glow * glow)
                } else {
                    spot.line * REST
                };
                if light <= 0.0 {
                    continue;
                }
                let at = (spot.turn + shift).fract() * COLORS as f32;
                let color = self.colors[at as usize % COLORS];
                for (below, color) in pixel.iter_mut().zip([color.r, color.g, color.b]) {
                    let mixed = f32::from(*below) * (1.0 - light) + f32::from(color) * light;
                    *below = mixed as u8;
                }
            }
        }
    }
}

/// Light along a line, from 0 at its start to 1 at its end: a tail that fades in to a bright head.
fn tail(place: f32) -> f32 {
    if (0.0..=1.0).contains(&place) {
        (place * PI / 2.0).sin().powi(2)
    } else {
        0.0
    }
}

fn around(colors: &[Rgb]) -> Vec<Rgb> {
    let white = [Rgb::new(255, 255, 255)];
    let colors = if colors.is_empty() { &white } else { colors };
    (0..COLORS)
        .map(|i| {
            let place = i as f64 / COLORS as f64 * colors.len() as f64;
            let first = place as usize % colors.len();
            let second = (first + 1) % colors.len();
            rgb(lerp_color(colors[first], colors[second], place.fract()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgb = Rgb::new(255, 0, 0);
    const BLUE: Rgb = Rgb::new(0, 0, 255);
    const ROUND: Duration = Duration::from_secs(10);

    fn frame(colors: &[Rgb], millis: u64) -> Frame {
        let mut frame = Frame::solid(120, 120, Rgb::BLACK);
        let orbit = Orbit::new(colors, 120, 120);
        orbit.draw(Duration::from_millis(millis), ROUND, &mut frame);
        frame
    }

    fn sum(frame: &Frame, channel: usize) -> u32 {
        let (pixels, _) = frame.rgb.as_chunks::<3>();
        pixels.iter().map(|p| u32::from(p[channel])).sum()
    }

    #[test]
    fn lines_have_only_the_given_colors_and_always_shine() {
        for millis in (0..10_000).step_by(333) {
            let both = frame(&[RED, BLUE], millis);
            assert!(sum(&both, 0) > 20_000 && sum(&both, 2) > 20_000);
            assert_eq!(sum(&both, 1), 0);
            let red = frame(&[RED], millis);
            assert!(sum(&red, 0) > 50_000);
            assert_eq!(sum(&red, 1) + sum(&red, 2), 0);
        }
    }

    #[test]
    fn lines_move_and_come_back_without_a_jump() {
        assert_ne!(frame(&[RED], 0), frame(&[RED], 100));
        assert_eq!(frame(&[RED, BLUE], 0), frame(&[RED, BLUE], 10_000));
        let (before, after) = (frame(&[RED, BLUE], 9_999), frame(&[RED, BLUE], 10_000));
        let changed = before.rgb.iter().zip(&after.rgb);
        assert!(changed.filter(|(a, b)| a.abs_diff(**b) > 40).count() < 20);
    }

    #[test]
    fn the_center_stays_free_and_the_picture_visible() {
        let mut below = Frame::solid(120, 120, Rgb::new(1, 2, 3));
        Orbit::new(&[RED], 120, 120).draw(ROUND, ROUND, &mut below);
        let center = (60 * 120 + 60) * 3;
        assert_eq!(below.rgb[center..center + 3], [1, 2, 3]);
        assert_eq!(below.rgb[..3], [1, 2, 3]);
    }

    /// The drawing as it was before it skipped work, to prove that the result is the same.
    fn reference(orbit: &Orbit, time: Duration, round: Duration, frame: &mut Frame) {
        let turns = time.as_secs_f64() / round.as_secs_f64().max(0.1);
        let (pixels, _) = frame.rgb.as_chunks_mut::<3>();
        for (track, spots) in TRACKS.iter().zip(&orbit.tracks) {
            let moved = (turns * track.rounds).rem_euclid(1.0) as f32 + track.start;
            let pixels_long = track.length * TAU * track.radius * orbit.side;
            let reach = track.width * orbit.side * GLOW;
            // The colors circle too, so a line changes its color on the way.
            let shift = turns.fract() as f32;
            for spot in spots {
                let Some(pixel) = pixels.get_mut(spot.at) else {
                    continue;
                };
                let place = ((spot.turn - moved + 2.0) * track.lines).fract() / track.lines;
                let place = place / track.length;
                let place = if track.rounds > 0.0 {
                    place
                } else {
                    1.0 - place
                };
                let tail = tail(place);
                // Pixels to the head, where the line and its glow end softly.
                let left = (1.0 - place).max(0.0) * pixels_long;
                let line = (tail * (left / 1.5).min(1.0)).max(REST);
                let glow = tail * (left / reach).min(1.0);
                let light = (spot.line * line).max(spot.glow * glow);
                if light <= 0.0 {
                    continue;
                }
                let at = (spot.turn + shift).fract() * COLORS as f32;
                let color = orbit.colors[at as usize % COLORS];
                for (below, color) in pixel.iter_mut().zip([color.r, color.g, color.b]) {
                    let mixed = f32::from(*below) * (1.0 - light) + f32::from(color) * light;
                    *below = mixed as u8;
                }
            }
        }
    }

    /// Every frame of a round on the cooler's screen, over a picture, is the same as before.
    #[test]
    fn same_pixels_as_the_reference() {
        let orbit = Orbit::new(&[RED, BLUE, Rgb::new(0, 200, 90)], 480, 480);
        let mut below = Frame::solid(480, 480, Rgb::BLACK);
        let (pixels, _) = below.rgb.as_chunks_mut::<3>();
        for (i, pixel) in pixels.iter_mut().enumerate() {
            *pixel = [(i % 251) as u8, (i % 241) as u8, (i % 239) as u8];
        }
        let round = Duration::from_secs(9);
        for millis in (0..9_000).step_by(37) {
            let time = Duration::from_millis(millis);
            let (mut fast, mut slow) = (below.clone(), below.clone());
            orbit.draw(time, round, &mut fast);
            reference(&orbit, time, round, &mut slow);
            assert!(fast == slow, "the frame at {millis} ms differs");
        }
    }

    /// No size or time may stop the daemon.
    #[test]
    fn odd_sizes_and_times_are_drawn() {
        for (width, height) in [(0, 0), (1, 1), (3, 500), (320, 170)] {
            let orbit = Orbit::new(&[], width, height);
            for (time, round) in [(Duration::MAX, Duration::ZERO), (Duration::ZERO, ROUND)] {
                let mut frame = Frame::solid(width, height, Rgb::BLACK);
                orbit.draw(time, round, &mut frame);
            }
            // A picture of another size is no panic either.
            orbit.draw(ROUND, ROUND, &mut Frame::solid(2, 2, Rgb::BLACK));
        }
    }
}
