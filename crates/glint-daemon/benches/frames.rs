//! Time per frame of the work the daemon repeats while a look runs: `cargo bench -p glint-daemon`.
//! Plain timing, no framework. Each line is the median of several rounds.

use std::hint::black_box;
use std::time::{Duration, Instant};

use glint_core::{Area, Frame, Rgb};
use glint_drivers::corsair_lcd::wire;
use glint_effects::effect::{Effect, EffectConfig, Stop};
use glint_effects::gauge::{Gauge, Layer};
use glint_effects::orbit::Orbit;

const SIDE: u16 = 480;
const ALL: Area = Area {
    x: 0,
    y: 0,
    width: SIDE,
    height: SIDE,
};
const ROUNDS: usize = 7;
const FRAMES: u32 = 90;
/// The cooler screen runs at 30 frames per second, so this many ms per frame is 1% of a core.
const ONE_PERCENT: f64 = 1000.0 / 30.0 / 100.0;

fn main() {
    let colors = [Rgb::new(0xe8, 0x00, 0x1c), Rgb::new(0x1c, 0x50, 0xe0)];
    let round = Duration::from_secs(9);
    let orbit = Orbit::new(&colors, SIDE, SIDE);
    let gauge = Gauge {
        value: Some(47),
        max: 100,
        label: "CPU".into(),
        colors: colors.to_vec(),
        text: Rgb::new(255, 255, 255),
        ring: false,
    };
    let layer = Layer::new(&[gauge], SIDE, SIDE);
    let at = |i: u32| Duration::from_millis(33) * i;

    time("black frame", |_| {
        black_box(Frame::solid(SIDE, SIDE, Rgb::BLACK));
    });
    let picture = Frame::solid(SIDE, SIDE, Rgb::new(9, 8, 7));
    time("picture copy", |_| {
        black_box(black_box(&picture).clone());
    });
    time("orbit draw", |i| {
        let mut frame = Frame::solid(SIDE, SIDE, Rgb::BLACK);
        orbit.draw(at(i), round, ALL, &mut frame);
        black_box(frame);
    });
    time("gauge layer draw", |_| {
        let mut frame = Frame::solid(SIDE, SIDE, Rgb::BLACK);
        layer.draw(ALL, &mut frame);
        black_box(frame);
    });
    let mut shown = Frame::solid(SIDE, SIDE, Rgb::BLACK);
    orbit.draw(at(40), round, ALL, &mut shown);
    layer.draw(ALL, &mut shown);
    time("jpeg encode", |_| {
        black_box(wire::jpeg(&shown.rgb, (SIDE, SIDE)).unwrap());
    });
    time("screen frame, all steps", |i| {
        let mut frame = Frame::solid(SIDE, SIDE, Rgb::BLACK);
        orbit.draw(at(i), round, ALL, &mut frame);
        layer.draw(ALL, &mut frame);
        let jpeg = wire::jpeg(&frame.rgb, (SIDE, SIDE)).unwrap();
        black_box(wire::packets(&jpeg).count());
    });

    let stop = |at, color| Stop { at, color };
    let config = EffectConfig {
        effect: "flow".into(),
        colors: vec![],
        stops: vec![
            stop(0.0, Rgb::new(255, 0, 0)),
            stop(0.5, Rgb::new(0, 0, 255)),
        ],
        speed: Some(5.0),
        brightness: None,
    };
    let mut effect = Effect::new(&config, 1).unwrap();
    let mut leds = vec![Rgb::BLACK; 200];
    time("flow, 200 LEDs", |i| {
        effect.render(at(i), None, &mut leds);
        black_box(&leds);
    });
}

fn time(name: &str, mut work: impl FnMut(u32)) {
    for i in 0..FRAMES / 3 {
        work(i);
    }
    let mut rounds: Vec<Duration> = (0..ROUNDS)
        .map(|_| {
            let start = Instant::now();
            for i in 0..FRAMES {
                work(i);
            }
            start.elapsed() / FRAMES
        })
        .collect();
    rounds.sort();
    let ms = rounds[ROUNDS / 2].as_secs_f64() * 1000.0;
    println!(
        "{name:26} {ms:8.3} ms/frame  {:6.1}% of a core at 30 fps",
        ms / ONE_PERCENT
    );
}
