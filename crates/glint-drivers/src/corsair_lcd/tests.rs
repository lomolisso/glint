use glint_core::recording::{Kind, Operation, Recording, Transfer};
use glint_core::testing::Fake;
use glint_core::testing::suite::{Fixture, Mark};
use glint_core::{Rgb, TransportError};
use proptest::prelude::*;

use super::*;

const FILE: &str = include_str!("../../../../devices/corsair-elite-lcd-cap.toml");
const RECORDING: &str = include_str!("../../../../recordings/corsair-elite-lcd-cap.rec");

/// Cases for the shared suite.
pub fn fixtures() -> Vec<Fixture> {
    vec![Fixture {
        file: FILE,
        device: silent,
        mark,
    }]
}

/// The screen never answers.
fn silent() -> Fake {
    Fake::model(|_| None)
}

fn mark(t: &Transfer) -> Option<Mark> {
    match (t.kind, t.data.as_slice()) {
        (Kind::Out, [0x02, 0x05, 0x00, ..]) if t.data.len() == 1024 => Some(Mark::Lighting),
        (Kind::SetFeature, [0x03, 0x0c, 0..=3, 0x01]) => Some(Mark::Lighting),
        (Kind::SetFeature, [0x03, 0x0b, 0x01 | 0x04 | 0x10, 0x01]) => Some(Mark::Lighting),
        // Full backlight is used by `init` and by the release, so it tells nothing.
        (Kind::SetFeature, [0x03, 0x0b, 0x40, 0x01]) => None,
        (Kind::SetFeature, [0x03, 0x1e, 0x01, 0x01] | [0x03, 0x1d, 0x00, 0x01]) => {
            Some(Mark::Release)
        }
        _ => Some(Mark::Persistent),
    }
}

fn lcd(fake: &Fake) -> Lcd {
    Lcd::new(Box::new(fake.clone()), FILE).unwrap()
}

fn operations(name: &str) -> Vec<Operation> {
    let recording: Recording = RECORDING.parse().unwrap();
    let found: Vec<_> = recording.named(name).cloned().collect();
    assert!(!found.is_empty(), "no `{name}` in the recording");
    found
}

fn sent(fake: &Fake) -> Vec<Vec<u8>> {
    fake.log().into_iter().map(|t| t.data).collect()
}

/// Joins the picture in recorded or generated packets.
fn join<'a>(packets: impl IntoIterator<Item = &'a Vec<u8>>) -> Vec<u8> {
    let payload = |p: &'a Vec<u8>| {
        let length = u16::from_le_bytes([p[6], p[7]]);
        &p[8..8 + usize::from(length)]
    };
    packets.into_iter().flat_map(payload).copied().collect()
}

fn recorded_jpegs() -> Vec<Vec<u8>> {
    let frames = operations("lcd-frame");
    let jpeg = |op: &Operation| join(op.transfers().map(|t| &t.data));
    frames.iter().map(jpeg).collect()
}

#[test]
fn backlight_levels() {
    for (percent, level) in [
        (100, 0x40),
        (83, 0x40),
        (82, 0x10),
        (66, 0x10),
        (50, 0x10),
        (49, 0x04),
        (33, 0x04),
        (17, 0x04),
        (16, 0x01),
        (0, 0x01),
    ] {
        assert_eq!(wire::backlight(percent), [0x03, 0x0b, level, 0x01]);
    }
}

/// The vectors of OpenLinkHub, except that a full last chunk has the final flag too.
#[test]
fn packet_vectors() {
    type Case<'a> = (usize, &'a [[u8; 8]], &'a [u8]);
    let cases: [Case; 6] = [
        (5, &[[2, 5, 0, 1, 0, 0, 5, 0]], &[0xff, 0xd8, 2, 3, 4, 0]),
        (1015, &[[2, 5, 0, 1, 0, 0, 0xf7, 3]], &[0xff, 0xd8, 2, 3]),
        (1016, &[[2, 5, 0, 1, 0, 0, 0xf8, 3]], &[0xff, 0xd8, 2, 3]),
        (
            1017,
            &[[2, 5, 0, 0, 0, 0, 0xf8, 3], [2, 5, 0, 1, 1, 0, 1, 0]],
            &[0xf8, 0],
        ),
        (
            2032,
            &[[2, 5, 0, 0, 0, 0, 0xf8, 3], [2, 5, 0, 1, 1, 0, 0xf8, 3]],
            &[0xf8, 0xf9],
        ),
        (
            2500,
            &[
                [2, 5, 0, 0, 0, 0, 0xf8, 3],
                [2, 5, 0, 0, 1, 0, 0xf8, 3],
                [2, 5, 0, 1, 2, 0, 0xd4, 1],
            ],
            &[0xf0, 0xf1, 0xf2],
        ),
    ];
    for (length, headers, last_payload) in cases {
        let mut jpeg: Vec<u8> = (0..length).map(|i| i as u8).collect();
        jpeg[..2].copy_from_slice(&[0xff, 0xd8]);
        let packets: Vec<_> = wire::packets(&jpeg).collect();
        assert_eq!(packets.len(), headers.len(), "{length}");
        for (packet, header) in packets.iter().zip(headers) {
            assert_eq!(packet.len(), 1024, "{length}");
            assert_eq!(packet[..8], *header, "{length}");
        }
        let last = packets.last().unwrap();
        assert!(last[8..].starts_with(last_payload), "{length}");
        assert_eq!(join(&packets), jpeg);
    }
}

proptest! {
    #[test]
    fn packets_join_back(jpeg in proptest::collection::vec(any::<u8>(), 1..6000)) {
        let packets: Vec<_> = wire::packets(&jpeg).collect();
        prop_assert_eq!(join(&packets), jpeg);
        for (i, packet) in packets.iter().enumerate() {
            prop_assert_eq!(packet.len(), 1024);
            prop_assert_eq!(usize::from(packet[4]), i);
            prop_assert_eq!(packet[3] == 1, i + 1 == packets.len());
        }
    }
}

#[test]
fn recorded_frame_replays() {
    for (operation, jpeg) in operations("lcd-frame").iter().zip(recorded_jpegs()) {
        let fake = Fake::replay(operation);
        lcd(&fake).send_jpeg(&jpeg).unwrap();
        fake.finish();
    }
}

#[test]
fn recorded_settings_replay() {
    let backlight = operations("lcd-backlight");
    for operation in &backlight {
        let fake = Fake::replay(operation);
        lcd(&fake).set_backlight().unwrap();
        fake.finish();
    }
    let rotations = operations("lcd-rotation");
    assert_eq!(rotations.len(), 2);
    for (operation, turns) in rotations.iter().zip([1, 0]) {
        let fake = Fake::replay(operation);
        let mut lcd = lcd(&fake);
        lcd.settings.rotation = turns;
        lcd.set_rotation().unwrap();
        fake.finish();
    }
}

#[test]
fn recorded_release_replays() {
    for operation in &operations("release") {
        let fake = Fake::replay(operation);
        lcd(&fake).release(None).unwrap();
        fake.finish();
    }
}

#[test]
fn a_failed_release_report_does_not_stop_the_others() {
    for n in 0..3 {
        let fake = silent().fail_at(n);
        assert_eq!(
            lcd(&fake).release(None),
            Err(TransportError::Timeout.into())
        );
        let mut expected = wire::RELEASE.to_vec();
        expected.remove(n);
        assert_eq!(sent(&fake), expected);
    }
}

#[test]
fn init_sends_the_last_settings() {
    let fake = silent();
    let mut lcd = lcd(&fake);
    let info = lcd.init().unwrap();
    assert_eq!(info.screen, Some((480, 480)));
    lcd.configure(ScreenSettings {
        brightness: 30,
        rotation: 2,
    })
    .unwrap();
    lcd.init().unwrap();
    let full = [[0x03, 0x0b, 0x40, 0x01], [0x03, 0x0c, 0x00, 0x01]];
    let changed = [[0x03, 0x0b, 0x04, 0x01], [0x03, 0x0c, 0x02, 0x01]];
    assert_eq!(sent(&fake), [full, changed, changed].concat());
}

#[test]
fn bad_requests_send_nothing() {
    let fake = silent();
    let mut lcd = lcd(&fake);
    for (brightness, rotation) in [(101, 0), (100, 4)] {
        let settings = ScreenSettings {
            brightness,
            rotation,
        };
        assert!(lcd.configure(settings).is_err());
    }
    let mut short = Frame::solid(480, 480, Rgb::BLACK);
    short.rgb.pop();
    for frame in [short, Frame::solid(480, 479, Rgb::BLACK)] {
        assert!(lcd.show(&frame, None).is_err());
    }
    assert!(lcd.send_jpeg(&vec![0; wire::MAX_JPEG + 1]).is_err());
    assert_eq!(fake.calls(), 0);

    lcd.send_jpeg(&vec![0; wire::MAX_JPEG]).unwrap();
    let packets = sent(&fake);
    assert_eq!(packets.len(), 256);
    assert_eq!(packets[255][..5], [0x02, 0x05, 0x00, 0x01, 0xff]);
}

/// Noise makes the largest pictures. The limit must not be in the way of a real one.
#[test]
fn any_picture_fits() {
    let mut random = 1_u32;
    let mut frame = Frame::solid(480, 480, Rgb::BLACK);
    frame.rgb.fill_with(|| {
        random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (random >> 24) as u8
    });
    let fake = silent();
    lcd(&fake).show(&frame, None).unwrap();
    assert_eq!(
        join(&sent(&fake)),
        wire::jpeg(&frame.rgb, 480).unwrap(),
        "what is sent is the whole picture"
    );
}

/// The contents of all segments with this marker, up to the scan header.
fn segments(jpeg: &[u8], marker: u8) -> Vec<u8> {
    let mut found = Vec::new();
    let mut rest = &jpeg[2..];
    loop {
        assert_eq!(rest[0], 0xff);
        let end = 2 + usize::from(u16::from_be_bytes([rest[2], rest[3]]));
        if rest[1] == marker {
            found.extend(&rest[4..end]);
        }
        if rest[1] == 0xda {
            return found;
        }
        rest = &rest[end..];
    }
}

#[test]
fn colors_survive_the_encoder() {
    for color in [[255, 0, 0], [0, 255, 0], [0, 0, 255], [40, 90, 200]] {
        let jpeg = wire::jpeg(&color.repeat(480 * 480), 480).unwrap();
        let picture = image::load_from_memory(&jpeg).unwrap().into_rgb8();
        let shown = picture.get_pixel(240, 240).0;
        let near = color.iter().zip(shown).all(|(a, b)| a.abs_diff(b) <= 3);
        assert!(near, "{color:?} became {shown:?}");
    }
}

/// Size, baseline, 4:2:0, quality 75, Huffman tables and no JFIF header.
/// The pixels differ, because the encoders round differently.
#[test]
fn jpeg_format_equals_the_recorded_one() {
    let frame = Frame::solid(480, 480, Rgb::new(255, 0, 0));
    let ours = wire::jpeg(&frame.rgb, 480).unwrap();
    assert!(ours.starts_with(&[0xff, 0xd8]) && ours.ends_with(&[0xff, 0xd9]));
    for recorded in recorded_jpegs() {
        for (marker, name) in [
            (0xc0, "frame header"),
            (0xdb, "quantization"),
            (0xc4, "Huffman"),
            (0xda, "scan header"),
            (0xe0, "JFIF"),
        ] {
            assert_eq!(
                segments(&ours, marker),
                segments(&recorded, marker),
                "{name}"
            );
        }
    }
    assert!(segments(&ours, 0xe0).is_empty());
    assert_eq!(segments(&ours, 0xc0)[7], 0x22, "4:2:0");
}

#[test]
fn a_picture_is_shown_again_with_the_same_bytes() {
    let red = Frame::solid(480, 480, Rgb::new(255, 0, 0));
    let blue = Frame::solid(480, 480, Rgb::new(0, 0, 255));
    let fake = silent();
    let mut lcd = lcd(&fake);
    assert!(!lcd.show_again(1).unwrap());
    lcd.show(&red, Some(1)).unwrap();
    lcd.show(&blue, None).unwrap();
    let before = sent(&fake).len();
    assert!(lcd.show_again(1).unwrap());
    let again = join(&sent(&fake)[before..]);
    assert_eq!(again, wire::jpeg(&red.rgb, 480).unwrap());
}
