use glint_core::recording::{Kind, Transfer};
use glint_core::testing::Fake;
use glint_core::testing::suite::{Fixture, Mark};
use glint_core::{Device, DeviceError, Rgb};
use proptest::prelude::*;

use super::open;
use super::wire::{self, Mode};

const FILE: &str = include_str!("../../../../devices/glorious-gmmk-pro-vial.toml");

/// Column, row and flags of all lights, from `keyboards/gmmk/pro/rev1/ansi/ansi.c`.
#[rustfmt::skip]
const LIGHTS: &[(u8, u8, u8)] = &[
    (0, 0, 4), (0, 15, 4), (4, 26, 4), (5, 38, 4), (9, 49, 4), (2, 61, 4), (18, 0, 4),
    (14, 15, 4), (22, 26, 4), (25, 38, 4), (33, 49, 4), (20, 61, 4), (33, 0, 4), (29, 15, 4),
    (36, 26, 4), (40, 38, 4), (47, 49, 4), (38, 61, 4), (47, 0, 4), (43, 15, 4), (51, 26, 4),
    (54, 38, 4), (61, 49, 4), (61, 0, 4), (58, 15, 4), (65, 26, 4), (69, 38, 4), (76, 49, 4),
    (79, 0, 4), (72, 15, 4), (79, 26, 4), (83, 38, 4), (90, 49, 4), (92, 61, 4), (94, 0, 4),
    (87, 15, 4), (94, 26, 4), (98, 38, 4), (105, 49, 4), (108, 0, 4), (101, 15, 4), (108, 26, 4),
    (112, 38, 4), (119, 49, 4), (123, 0, 4), (116, 15, 4), (123, 26, 4), (126, 38, 4), (134, 49, 4),
    (145, 61, 4), (141, 0, 4), (130, 15, 4), (137, 26, 4), (141, 38, 4), (148, 49, 4), (159, 61, 4),
    (155, 0, 4), (145, 15, 4), (152, 26, 4), (155, 38, 4), (163, 49, 4), (170, 0, 4), (159, 15, 4),
    (166, 26, 4), (170, 38, 4), (173, 61, 4), (184, 0, 4), (0, 8, 2), (224, 8, 2), (202, 0, 4),
    (0, 15, 2), (224, 15, 2), (224, 15, 4), (0, 21, 2), (224, 21, 2), (224, 26, 4), (0, 28, 2),
    (224, 28, 2), (173, 15, 4), (220, 64, 4), (0, 35, 2), (224, 35, 2), (224, 49, 4), (0, 42, 2),
    (224, 42, 2), (195, 15, 4), (224, 38, 4), (0, 48, 2), (224, 48, 2), (181, 26, 4), (182, 49, 4),
    (0, 55, 2), (224, 55, 2), (199, 26, 4), (206, 52, 4), (191, 64, 4), (193, 38, 4), (206, 64, 4),
];

/// An effect of the keyboard, with a made-up speed and color.
const EFFECT: [u8; 6] = [13, 0, 128, 10, 255, 200];

/// What the firmware does, `quantum/vialrgb.c` and `quantum/via.c`.
struct Model {
    mode: [u8; 6],
    /// Hue, saturation and brightness of each light.
    colors: Vec<[u8; 3]>,
}

impl Model {
    fn new() -> Self {
        Self {
            mode: EFFECT,
            colors: vec![[0; 3]; LIGHTS.len()],
        }
    }

    fn receive(&mut self, report: &[u8]) -> Vec<u8> {
        assert_eq!((report.len(), report[0]), (33, 0));
        let mut data = report[1..].to_vec();
        let number = u16::from_le_bytes([data[2], data[3]]);
        match (data[0], data[1]) {
            (7, 0x41) => self.mode.copy_from_slice(&data[2..8]),
            (7, 0x42) => {
                let count = usize::from(data[4]);
                assert!((1..=9).contains(&count));
                for (n, color) in data[5..5 + 3 * count].as_chunks::<3>().0.iter().enumerate() {
                    self.colors[usize::from(number) + n] = *color;
                }
            }
            (8, 0x40) => data[2..5].copy_from_slice(&[1, 0, 255]),
            (8, 0x41) => data[2..8].copy_from_slice(&self.mode),
            (8, 0x43) => data[2..4].copy_from_slice(&[LIGHTS.len() as u8, 0]),
            (8, 0x44) => {
                let (x, y, flags) = LIGHTS[usize::from(number)];
                data[2..7].copy_from_slice(&[x, y, flags, 0, 0]);
            }
            other => panic!("command {other:?}"),
        }
        data
    }
}

fn keyboard() -> Fake {
    let mut model = Model::new();
    Fake::model(move |t| Some(model.receive(&t.data)))
}

fn mark(t: &Transfer) -> Option<Mark> {
    match (t.kind, t.data.as_slice()) {
        (Kind::In, _) | (Kind::Out, [0, 8, 0x40..=0x44, ..]) => None,
        (Kind::Out, [0, 7, 0x41, 1, 0, ..]) => Some(Mark::SoftwareMode),
        (Kind::Out, [0, 7, 0x41, ..]) => Some(Mark::Release),
        (Kind::Out, [0, 7, 0x42, ..]) => Some(Mark::Lighting),
        // Also everything that glint has no business with.
        _ => Some(Mark::Persistent),
    }
}

/// Cases for the shared suite.
pub fn fixtures() -> Vec<Fixture> {
    vec![Fixture {
        file: FILE,
        device: keyboard,
        mark,
        store: None,
    }]
}

fn device(fake: &Fake) -> Box<dyn Device> {
    open(Box::new(fake.clone()), FILE).unwrap()
}

/// Requests of one kind, without the report number and the zeros at the end.
fn sent(fake: &Fake, command: [u8; 2]) -> Vec<Vec<u8>> {
    let log = fake.log().into_iter();
    let sent = log.filter(|t| t.kind == Kind::Out && t.data[1..3] == command);
    sent.map(|t| t.data[1..].to_vec()).collect()
}

/// `hsv_to_rgb_impl` in `quantum/color.c`.
fn firmware_color([h, s, v]: [u8; 3]) -> [u8; 3] {
    let [h, s, v16] = [h, s, v].map(u32::from);
    if s == 0 {
        return [v; 3];
    }
    let region = h * 6 / 255;
    let rest = u32::from(((h * 2).wrapping_sub(region * 85).wrapping_mul(3)) as u8);
    let p = ((v16 * (255 - s)) >> 8) as u8;
    let q = ((v16 * (255 - ((s * rest) >> 8))) >> 8) as u8;
    let t = ((v16 * (255 - ((s * (255 - rest)) >> 8))) >> 8) as u8;
    match region {
        0 | 6 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

fn shown(color: Rgb) -> [u8; 3] {
    let report = wire::colors(0, &[color]);
    firmware_color([report[6], report[7], report[8]])
}

#[test]
fn main_colors_are_exact() {
    for color in [
        "#000000", "#ffffff", "#808080", "#ff0000", "#0000ff", "#010101", "#00ff00",
    ] {
        let color = Rgb::try_from(color.to_string()).unwrap();
        let Rgb { r, g, b } = color;
        let shown = shown(color);
        let far = shown.iter().zip([r, g, b]).map(|(a, b)| a.abs_diff(b)).max();
        assert!(far <= Some(3), "{color:?} is {shown:?}");
    }
}

proptest! {
    /// The keyboard has only 256 hues, so this is as close as it gets.
    #[test]
    fn colors_come_out_as_they_went_in(r: u8, g: u8, b: u8) {
        let shown = shown(Rgb::new(r, g, b));
        for (shown, wanted) in shown.iter().zip([r, g, b]) {
            prop_assert!(shown.abs_diff(wanted) <= 5, "{:?} is {:?}", (r, g, b), shown);
        }
    }
}

#[test]
fn lights_go_from_left_to_right() {
    let fake = keyboard();
    let mut device = device(&fake);
    let info = device.init().unwrap();
    let zones: Vec<_> = info.zones.iter().map(|z| (z.name.as_str(), z.leds)).collect();
    assert_eq!(zones, [("keys", 82), ("underglow", 16)]);
    assert_eq!(info.zones[0].places[..2], [(0, 0), (0, 15)]);
    assert_eq!(info.zones[1].places[7], (0, LIGHTS.iter().filter(|l| l.2 == 2).map(|l| l.1).max().unwrap()));

    // Every light gets its place in the frame as brightness.
    let frame: Vec<_> = (0..98).map(|n| Rgb::new(n, n, n)).collect();
    device.lighting().unwrap().set_leds(&frame).unwrap();
    let mut places = [0; 98];
    for data in sent(&fake, [7, 0x42]) {
        for n in 0..usize::from(data[4]) {
            places[usize::from(data[2]) + n] = data[7 + 3 * n];
        }
    }
    let mut lights: Vec<_> = places.iter().zip(LIGHTS).collect();
    lights.sort();
    let (keys, others) = lights.split_at(82);
    assert!(keys.is_sorted_by_key(|(_, (x, y, _))| (x, y)));
    assert!(keys.iter().all(|(_, light)| light.2 != 2));
    assert!(others[..8].iter().all(|(_, light)| light.0 == 0));
    assert!(others[8..].iter().all(|(_, light)| light.0 == 224));
}

#[test]
fn only_what_changed_is_sent() {
    let fake = keyboard();
    let mut device = device(&fake);
    device.init().unwrap();
    let mut frame = vec![Rgb::new(255, 0, 0); 98];
    let lights = device.lighting().unwrap();
    lights.set_leds(&frame).unwrap();
    assert_eq!(sent(&fake, [7, 0x42]).len(), 11);
    lights.set_leds(&frame).unwrap();
    assert_eq!(sent(&fake, [7, 0x42]).len(), 11);
    frame[0] = Rgb::new(0, 0, 255);
    lights.set_leds(&frame).unwrap();
    assert_eq!(sent(&fake, [7, 0x42]).len(), 12);
}

#[test]
fn the_effect_of_the_keyboard_comes_back() {
    let fake = keyboard();
    let mut first = device(&fake);
    let effect = first.snapshot().unwrap();
    assert_eq!(effect.as_deref(), Some(EFFECT.as_slice()));
    first.init().unwrap();
    assert_eq!(first.snapshot().unwrap(), None);
    // As after a crash.
    device(&fake).release(effect.as_deref()).unwrap();
    let modes = sent(&fake, [7, 0x41]);
    assert_eq!(modes.len(), 2);
    assert_eq!(modes[0][2..8], [1, 0, 128, 10, 255, 200]);
    assert_eq!(modes[1][2..8], EFFECT);
}

/// Every open program sees all answers, so glint must not take one that was for the Vial app.
#[test]
fn answers_to_others_are_skipped() {
    let mut model = Model::new();
    let mut foreign = true;
    let fake = Fake::model(move |t| {
        let answer = model.receive(&t.data);
        foreign = !foreign;
        Some(if foreign { vec![0xfe, 0, 6, 0] } else { answer })
    });
    // The fake gives one answer per request, so the second request finds only the foreign one.
    let failed = device(&fake).snapshot().unwrap_err();
    assert!(matches!(failed, DeviceError::Transport(_)), "{failed}");
}

#[test]
fn other_firmware_is_refused() {
    let fake = Fake::model(|t| {
        let mut answer = t.data[1..].to_vec();
        answer[0] = 0xff;
        Some(answer)
    });
    let refused = device(&fake).snapshot().unwrap_err();
    assert!(refused.to_string().contains("no VialRGB"), "{refused}");

    let mut mode = Model::new();
    let fake = Fake::model(move |t| {
        let mut answer = mode.receive(&t.data);
        if answer[1] == 0x40 {
            answer[2] = 2;
        }
        Some(answer)
    });
    assert!(device(&fake).snapshot().is_err(), "a newer version");
}

#[test]
fn an_unplugged_keyboard_is_noticed() {
    let fake = keyboard();
    let mut device = device(&fake);
    device.init().unwrap();
    device.keepalive().unwrap();
    fake.unplug();
    assert!(device.keepalive().is_err());
}

#[test]
fn a_mode_keeps_its_other_values() {
    let mode = Mode(EFFECT);
    assert_eq!(mode.number(), 13);
    assert_eq!(mode.direct(), Mode([1, 0, 128, 10, 255, 200]));
}
