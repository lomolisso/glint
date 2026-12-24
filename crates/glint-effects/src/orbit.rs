//! Lines that circle the center of a screen, after the animated background of OpenLinkHub, but
//! drawn live in any colors.

use std::f32::consts::{PI, TAU};
use std::time::Duration;

use glint_core::{Area, Frame, Rgb};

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

/// The pixels near a track in one cell of the screen, as columns that the drawing reads one after
/// another.
#[derive(Debug)]
struct Spots {
    cell: Area,
    at: Vec<u32>,
    /// Share of the circle from the top, clockwise.
    turn: Vec<f32>,
    /// Light of the line and of its glow.
    line: Vec<f32>,
    glow: Vec<f32>,
}

#[derive(Debug)]
pub struct Orbit {
    width: u16,
    side: f32,
    /// By track.
    tracks: Vec<Vec<Spots>>,
    /// The colors around the circle, the last one runs back into the first. As floats, ready to mix.
    colors: Vec<[f32; 3]>,
}

/// Colors around the circle. An index fits a `u8`.
const COLORS: usize = 256;
const _: () = assert!(COLORS == 256);
/// Spots drawn as one piece.
const CHUNK: usize = 512;
/// Width and height of a cell. Drawing an area skips all cells outside of it.
const CELL: (u16, u16) = (80, 32);

impl Orbit {
    pub fn new(colors: &[Rgb], width: u16, height: u16) -> Self {
        let side = f32::from(width.min(height));
        let (cx, cy) = (f32::from(width) / 2.0, f32::from(height) / 2.0);
        let spots = |track: &Track, cell: Area| {
            let (radius, half) = (track.radius * side, track.width * side / 2.0);
            let reach = half * 2.0 * GLOW;
            let mut spots = Spots {
                cell,
                at: Vec::new(),
                turn: Vec::new(),
                line: Vec::new(),
                glow: Vec::new(),
            };
            for y in cell.y..height.min(cell.y + cell.height) {
                for x in cell.x..width.min(cell.x + cell.width) {
                    let (dx, dy) = (f32::from(x) + 0.5 - cx, f32::from(y) + 0.5 - cy);
                    let away = (dx.hypot(dy) - radius).abs();
                    if away < half + reach {
                        let fade = 1.0 - (away - half).max(0.0) / reach;
                        spots
                            .at
                            .push(u32::from(y) * u32::from(width) + u32::from(x));
                        spots.turn.push((dx.atan2(-dy) / TAU).rem_euclid(1.0));
                        spots.line.push((half - away + 0.5).clamp(0.0, 1.0));
                        spots.glow.push(fade * fade * GLOW_LIGHT);
                    }
                }
            }
            spots
        };
        let rows = (0..height).step_by(CELL.1.into());
        let cells = rows.flat_map(|y| {
            let columns = (0..width).step_by(CELL.0.into());
            columns.map(move |x| Area {
                x,
                y,
                width: CELL.0,
                height: CELL.1,
            })
        });
        let track = |track| {
            let cells = cells.clone().map(|cell| spots(track, cell));
            cells.filter(|spots| !spots.at.is_empty()).collect()
        };
        Self {
            width,
            side,
            tracks: TRACKS.iter().map(track).collect(),
            colors: around(colors)
                .iter()
                .map(|c| [c.r, c.g, c.b].map(f32::from))
                .collect(),
        }
    }

    /// Adds the lines to this area of a picture. `round` is how long one round takes.
    pub fn draw(&self, time: Duration, round: Duration, area: Area, frame: &mut Frame) {
        let whole_rows = (area.x, area.y, area.width) == (0, 0, self.width);
        let turns = time.as_secs_f64() / round.as_secs_f64().max(0.1);
        let (pixels, _) = frame.rgb.as_chunks_mut::<3>();
        // The colors circle too, so a line changes its color on the way.
        let shift = turns.fract() as f32;
        for (track, cells) in TRACKS.iter().zip(&self.tracks) {
            let moved = (turns * track.rounds).rem_euclid(1.0) as f32 + track.start;
            let pixels_long = track.length * TAU * track.radius * self.side;
            let per_reach = 1.0 / (track.width * self.side * GLOW);
            let ahead = (2.0 - moved) * track.lines;
            let per_line = 1.0 / (track.lines * track.length);
            let forward = track.rounds > 0.0;
            // A piece at a time: first the light and the color of each spot, without branches, so
            // that the compiler works on several spots at once; then the lit ones are mixed in.
            let (mut lights, mut colors) = ([0.0; CHUNK], [0; CHUNK]);
            let cells = cells.iter().filter(|spots| spots.cell.overlaps(area));
            let pieces = cells.flat_map(|spots| {
                let pieces = spots.turn.chunks(CHUNK).zip(spots.line.chunks(CHUNK));
                pieces
                    .zip(spots.glow.chunks(CHUNK))
                    .zip(spots.at.chunks(CHUNK))
            });
            for (((turns, lines), glows), ats) in pieces {
                let columns = turns.iter().zip(lines).zip(glows);
                for (light, ((&turn, &line), &glow)) in lights.iter_mut().zip(columns) {
                    // Where the spot is along its line, from the tail at 0 to the head at 1.
                    let place = fract(turn * track.lines + ahead) * per_line;
                    let place = if forward { place } else { 1.0 - place };
                    let tail = tail(place);
                    // Pixels to the head, where the line and its glow end softly.
                    let left = (1.0 - place) * pixels_long;
                    let lit = (line * (tail * (left * (1.0 / 1.5)).min(1.0)).max(REST))
                        .max(glow * (tail * (left * per_reach).min(1.0)));
                    // Off the lines only the circle shines. Most spots are glow, dark there.
                    *light = if (0.0..=1.0).contains(&place) {
                        lit
                    } else {
                        line * REST
                    };
                }
                for (color, &turn) in colors.iter_mut().zip(turns) {
                    *color = (fract(turn + shift) * COLORS as f32) as u8;
                }
                for ((&at, &color), &light) in ats.iter().zip(&colors).zip(&lights) {
                    if light <= 0.0 {
                        continue;
                    }
                    let place = match whole_rows {
                        true => Some(at as usize),
                        false => area.place(at as usize, self.width),
                    };
                    let pixel = place.and_then(|place| pixels.get_mut(place));
                    let (Some(pixel), Some(color)) = (pixel, self.colors.get(usize::from(color)))
                    else {
                        continue;
                    };
                    for (below, color) in pixel.iter_mut().zip(color) {
                        *below = (f32::from(*below) * (1.0 - light) + color * light) as u8;
                    }
                }
            }
        }
    }
}

/// [`f32::fract`] for values below 2^31, as all are here. Unlike `fract` on x86_64 processors that
/// may lack SSE4.1, it needs no library call and works on several values at once.
fn fract(x: f32) -> f32 {
    x - x as i32 as f32
}

/// Light along a line, from 0 at its start to 1 at its end: a tail that fades in to a bright head.
/// It is `(place * PI / 2).sin().powi(2)`, by a series that is much faster than the library's sine
/// and as exact as an f32 can be.
fn tail(place: f32) -> f32 {
    let x = place * (PI / 2.0);
    let x2 = x * x;
    let terms = [
        -1.0 / 39_916_800.0,
        1.0 / 362_880.0,
        -1.0 / 5040.0,
        1.0 / 120.0,
        -1.0 / 6.0,
    ];
    let sine = x + x * x2 * terms.iter().fold(0.0, |sum, term| sum * x2 + term);
    sine * sine
}

fn around(colors: &[Rgb]) -> Vec<Rgb> {
    // Without any colors all are white.
    let white = Rgb::new(255, 255, 255);
    (0..COLORS)
        .map(|i| {
            let place = i as f64 / COLORS as f64 * colors.len() as f64;
            let mut from = colors.iter().copied().cycle().skip(place as usize);
            let (a, b) = (from.next(), from.next());
            rgb(lerp_color(
                a.unwrap_or(white),
                b.unwrap_or(white),
                place.fract(),
            ))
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
        let all = Area::all((120, 120));
        orbit.draw(Duration::from_millis(millis), ROUND, all, &mut frame);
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
        let all = Area::all((120, 120));
        Orbit::new(&[RED], 120, 120).draw(ROUND, ROUND, all, &mut below);
        let center = (60 * 120 + 60) * 3;
        assert_eq!(below.rgb[center..center + 3], [1, 2, 3]);
        assert_eq!(below.rgb[..3], [1, 2, 3]);
    }

    /// The drawing as it was before it skipped work, to prove that the result is the same.
    /// A change of the look must be made here and in [`Orbit::draw`].
    fn reference(orbit: &Orbit, time: Duration, round: Duration, frame: &mut Frame) {
        let turns = time.as_secs_f64() / round.as_secs_f64().max(0.1);
        let (pixels, _) = frame.rgb.as_chunks_mut::<3>();
        for (track, cells) in TRACKS.iter().zip(&orbit.tracks) {
            let moved = (turns * track.rounds).rem_euclid(1.0) as f32 + track.start;
            let pixels_long = track.length * TAU * track.radius * orbit.side;
            let reach = track.width * orbit.side * GLOW;
            let shift = turns.fract() as f32;
            for (spots, i) in cells
                .iter()
                .flat_map(|s| (0..s.at.len()).map(move |i| (s, i)))
            {
                let (turn, glow) = (spots.turn[i], spots.glow[i]);
                let Some(pixel) = pixels.get_mut(spots.at[i] as usize) else {
                    continue;
                };
                let place = ((turn - moved + 2.0) * track.lines).fract() / track.lines;
                let place = place / track.length;
                let place = if track.rounds > 0.0 {
                    place
                } else {
                    1.0 - place
                };
                let tail = if (0.0..=1.0).contains(&place) {
                    (place * PI / 2.0).sin().powi(2)
                } else {
                    0.0
                };
                let left = (1.0 - place).max(0.0) * pixels_long;
                let line = (tail * (left / 1.5).min(1.0)).max(REST);
                let glow = glow * (tail * (left / reach).min(1.0));
                let light = (spots.line[i] * line).max(glow);
                if light <= 0.0 {
                    continue;
                }
                let at = (turn + shift).fract() * COLORS as f32;
                let color = orbit.colors[at as usize % COLORS];
                for (below, color) in pixel.iter_mut().zip(color) {
                    let mixed = f32::from(*below) * (1.0 - light) + color * light;
                    *below = mixed as u8;
                }
            }
        }
    }

    /// Every frame of a round on the cooler's screen, over a picture, looks the same as before: rounding may
    /// move a few colors by 1 of 255.
    #[test]
    fn same_pixels_as_the_reference() {
        let orbit = Orbit::new(&[RED, BLUE, Rgb::new(0, 200, 90)], 480, 480);
        let mut below = Frame::solid(480, 480, Rgb::BLACK);
        let (pixels, _) = below.rgb.as_chunks_mut::<3>();
        for (i, pixel) in pixels.iter_mut().enumerate() {
            *pixel = [(i % 251) as u8, (i % 241) as u8, (i % 239) as u8];
        }
        let round = Duration::from_secs(9);
        let (mut values, mut changed, mut most) = (0, 0, 0);
        for millis in (0..9_000).step_by(37) {
            let time = Duration::from_millis(millis);
            let (mut fast, mut slow) = (below.clone(), below.clone());
            orbit.draw(time, round, Area::all((480, 480)), &mut fast);
            reference(&orbit, time, round, &mut slow);
            for (a, b) in fast.rgb.iter().zip(&slow.rgb) {
                values += 1;
                changed += usize::from(a != b);
                most = most.max(a.abs_diff(*b));
            }
        }
        println!("{changed} of {values} color values differ, by at most {most}");
        assert!(most <= 1);
        assert!(changed * 10_000 < values, "more than 1 in 10,000");
    }

    /// No size or time may stop the daemon.
    #[test]
    fn odd_sizes_and_times_are_drawn() {
        for (width, height) in [(0, 0), (1, 1), (3, 500), (320, 170)] {
            let orbit = Orbit::new(&[], width, height);
            for (time, round) in [(Duration::MAX, Duration::ZERO), (Duration::ZERO, ROUND)] {
                let mut frame = Frame::solid(width, height, Rgb::BLACK);
                orbit.draw(time, round, Area::all((width, height)), &mut frame);
            }
            // A picture of another size is no panic either.
            let all = Area::all((width, height));
            orbit.draw(ROUND, ROUND, all, &mut Frame::solid(2, 2, Rgb::BLACK));
        }
    }
}
