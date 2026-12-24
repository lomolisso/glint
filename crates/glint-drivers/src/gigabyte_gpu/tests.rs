use std::time::Duration;

use glint_core::bus::Match;
use glint_core::recording::{Kind, Transfer};
use glint_core::testing::Fake;
use glint_core::testing::suite::{Fixture, Mark};
use glint_core::{Device, DeviceError, Rgb, TransportError};

use super::{open, wire};

const FILE: &str = include_str!("../../../../devices/gigabyte-aorus-rtx-4090-master.toml");

/// Reply of an RTX 4090 AORUS MASTER. The 4080 gives the same.
const REPLY: [u8; 4] = [0xab, 0x10, 0x52, 0x07];

pub fn fixtures() -> Vec<Fixture> {
    vec![Fixture {
        file: FILE,
        device: || card(REPLY),
        mark,
        store: None,
    }]
}

fn card(reply: [u8; 4]) -> Fake {
    Fake::model(move |t| (t.kind == Kind::RawRead).then(|| reply.to_vec()))
}

/// Only the probe, the fixed color mode and colors are allowed. Everything else counts as permanent:
/// `aa` saves, other `88` start effects, `ac` is unknown.
fn mark(transfer: &Transfer) -> Option<Mark> {
    match (transfer.kind, transfer.data.as_slice()) {
        (Kind::RawRead, _) | (Kind::RawWrite, [0xab, 0, 0, 0, 0, 0, 0, 0]) => None,
        (Kind::RawWrite, [0x40, _, _, _, 0, 0, 0, 0] | [0x88, 1, 5, 99, 0, 1..=6, 0, 0])
        | (Kind::RawWrite, [0xb0..=0xbb, 1, ..] | [0xbc..=0xbe, 0, _, _, _, 0, 0, 0]) => {
            Some(Mark::Lighting)
        }
        _ => Some(Mark::Persistent),
    }
}

fn device(fake: &Fake) -> Box<dyn Device> {
    open(Box::new(fake.clone()), FILE).unwrap()
}

fn show(device: &mut dyn Device, color: Rgb) -> Result<(), DeviceError> {
    device.lighting().unwrap().set_leds(&[color; LEDS])
}

/// Three rings and three areas.
const LEDS: usize = 27;

fn sent(fake: &Fake) -> Vec<String> {
    fake.log().iter().map(ToString::to_string).collect()
}

/// Traffic of the vendor's program on this card, from OpenRGB issue 2959: off, static red, green
/// and blue, then three steps of a pulse. That recording starts after the mode was set, so the
/// mode comes from the program itself.
#[test]
fn colors_match_the_vendor_program() {
    let fake = card(REPLY);
    let mut device = device(&fake);
    let info = device.init().unwrap();
    assert_eq!(info.firmware.as_deref(), Some("10.52.07"));
    for color in [
        Rgb::BLACK,
        Rgb::new(0xff, 0, 0),
        Rgb::new(0, 0xff, 0),
        Rgb::new(0, 0, 0xff),
        Rgb::new(0xe5, 0, 0),
        Rgb::new(0xcc, 0, 0),
        Rgb::new(0xb2, 0, 0),
    ] {
        show(device.as_mut(), color).unwrap();
    }
    assert_eq!(
        sent(&fake),
        [
            "raw-write 8 ab",
            "raw-read 4 ab 10 52 07",
            "raw-write 8 88 01 05 63 00 01",
            "raw-write 8 40",
            "raw-write 8 40 ff",
            "raw-write 8 40 00 ff",
            "raw-write 8 40 00 00 ff",
            "raw-write 8 40 e5",
            "raw-write 8 40 cc",
            "raw-write 8 40 b2",
        ]
    );
}

/// Replies listed in OpenRGB's detection code and in its issue 4024.
#[test]
fn known_controllers_are_accepted() {
    for reply in [
        [0xab, 0x10, 0x52, 0x07],
        [0xab, 0x11, 0x52, 0x03],
        [0xab, 0x10, 0x52, 0x03],
    ] {
        assert!(device(&card(reply)).init().is_ok(), "{reply:02x?}");
    }
}

#[test]
fn nothing_is_sent_after_a_bad_probe() {
    for reply in [[0; 4], [0xab; 4], [0x10, 0x52, 0x07, 0xab]] {
        let fake = card(reply);
        let mut device = device(&fake);
        assert_eq!(
            device.init(),
            Err(DeviceError::BadReply {
                command: "probe",
                got: reply.to_vec()
            })
        );
        assert!(show(device.as_mut(), Rgb::BLACK).is_err());
        assert!(device.init().is_err(), "no second probe");
        assert_eq!(fake.calls(), 2, "one write and one read");
    }
}

/// Call 0 is the probe, call 1 its reply, call 2 the mode, call 3 the first color.
#[test]
fn nothing_is_sent_after_a_failed_probe() {
    for failing in 0..2 {
        let fake = card(REPLY).fail_at(failing);
        let mut device = device(&fake);
        assert_eq!(device.init().err(), Some(TransportError::Timeout.into()));
        assert!(show(device.as_mut(), Rgb::new(1, 2, 3)).is_err());
        assert!(device.init().is_err());
        assert_eq!(fake.calls(), failing + 1);
    }
}

#[test]
fn a_packet_that_fails_once_is_sent_again() {
    for failing in 2..4 {
        let fake = card(REPLY).fail_at(failing);
        let mut device = device(&fake);
        device.init().unwrap();
        show(device.as_mut(), Rgb::new(1, 2, 3)).unwrap();
        assert_eq!(fake.calls(), 5, "one packet twice");
        assert!(fake.pauses().contains(&Duration::from_millis(10)));
        show(device.as_mut(), Rgb::new(4, 5, 6)).unwrap();
        assert_eq!(fake.calls(), 6, "and on as before");
    }
}

/// A controller that keeps failing gets two more tries of the packet, then nothing.
#[test]
fn nothing_is_sent_after_a_packet_fails_three_times() {
    for failing in 2..4 {
        let fake = card(REPLY).fail_from(failing);
        let mut device = device(&fake);
        let result = device
            .init()
            .and_then(|_| show(device.as_mut(), Rgb::new(1, 2, 3)));
        assert_eq!(result, Err(TransportError::Timeout.into()));
        assert_eq!(fake.calls(), failing + 3);
        assert!(show(device.as_mut(), Rgb::new(1, 2, 3)).is_err());
        assert!(device.init().is_err());
        assert_eq!(fake.calls(), failing + 3);
    }
}

#[test]
fn a_card_that_is_gone_gets_no_second_packet() {
    let fake = card(REPLY);
    let mut device = device(&fake);
    device.init().unwrap();
    fake.unplug();
    assert_eq!(
        show(device.as_mut(), Rgb::new(1, 2, 3)),
        Err(TransportError::Gone.into())
    );
    assert_eq!(fake.calls(), 3);
}

#[test]
fn an_unchanged_color_is_sent_once() {
    let fake = card(REPLY);
    let mut device = device(&fake);
    let red = Rgb::new(0xff, 0, 0);
    device.init().unwrap();
    show(device.as_mut(), red).unwrap();
    show(device.as_mut(), red).unwrap();
    assert_eq!(fake.calls(), 4);
    show(device.as_mut(), Rgb::new(0, 0xff, 0)).unwrap();
    assert_eq!(fake.calls(), 5, "the mode is set only once");

    // After a suspend the color and the mode of the card are unknown.
    device.init().unwrap();
    show(device.as_mut(), red).unwrap();
    assert_eq!(fake.calls(), 9);
}

#[test]
fn a_frame_of_the_wrong_size_changes_nothing() {
    let fake = card(REPLY);
    let mut device = device(&fake);
    device.init().unwrap();
    for leds in [&[][..], &[Rgb::BLACK; LEDS + 1]] {
        assert!(device.lighting().unwrap().set_leds(leds).is_err());
    }
    assert_eq!(fake.calls(), 2);
    show(device.as_mut(), Rgb::BLACK).unwrap();
}

#[test]
fn the_fixture_marks_forbidden_commands() {
    for command in [0xaa, 0x88, 0xac, 0xbf] {
        let transfer = Transfer::new(Kind::RawWrite, [command, 1, 0, 99, 0, 1, 0, 0]);
        assert_eq!(mark(&transfer), Some(Mark::Persistent), "{command:02x}");
    }
    for effect in 2..=0x10 {
        let mut mode = wire::fixed_color(wire::ALL);
        mode[1] = effect;
        let transfer = Transfer::new(Kind::RawWrite, mode);
        assert_eq!(mark(&transfer), Some(Mark::Persistent), "{effect:02x}");
    }
    let probe = Transfer::new(Kind::RawWrite, wire::PROBE);
    assert_eq!(mark(&probe), None);
}

/// The other chip on this adapter is the panel, which has commands that write flash.
#[test]
fn shipped_files_name_the_address_of_the_lights() {
    let catalog = crate::catalog().unwrap_or_else(|_| panic!("the data files are valid"));
    let lights = catalog
        .entries()
        .iter()
        .filter(|e| e.info.protocol == "gigabyte-gpu");
    for entry in lights {
        assert!(
            matches!(&entry.info.r#match, Match::GpuI2c(m) if m.address == 0x71),
            "{}",
            entry.info.id
        );
    }
}

/// The bytes follow the vendor's program, `GvLedLib.dll`, without its last command, which saves.
#[test]
fn rings_and_areas_have_their_own_colors() {
    let fake = card(REPLY);
    let mut device = device(&fake);
    let info = device.init().unwrap();
    let zones: Vec<_> = info.zones.iter().map(|z| (&*z.name, z.leds)).collect();
    let rings = [("Fan 1", 8), ("Fan 2", 8), ("Fan 3", 8)];
    assert_eq!(zones[..3], rings);
    assert_eq!(zones[3..], [("Front", 1), ("Side", 1), ("Back", 1)]);

    let mut leds: Vec<Rgb> = (1..=27).map(|n| Rgb::new(n, 0, 0xf0)).collect();
    let mut set = |leds: &[Rgb]| {
        let before = sent(&fake).len();
        device.lighting().unwrap().set_leds(leds).unwrap();
        sent(&fake).split_off(before)
    };
    let all = set(&leds);
    assert_eq!(all.len(), 1 + 12 + 2 + 3 + 2);
    assert_eq!(
        all[..3],
        [
            "raw-write 8 88 01 05 63 00 02",
            "raw-write 8 b0 01 01 00 f0 02 00 f0",
            "raw-write 8 b1 01 03 00 f0 04 00 f0",
        ]
    );
    assert_eq!(
        all[12..],
        [
            "raw-write 8 bb 01 17 00 f0 18 00 f0",
            "raw-write 8 88 01 05 63 00 03",
            "raw-write 8 bd 00 19 00 f0",
            "raw-write 8 88 01 05 63 00 05",
            "raw-write 8 bc 00 1a 00 f0",
            "raw-write 8 88 01 05 63 00 06",
            "raw-write 8 be 00 1b 00 f0",
            "raw-write 8 88 01 05 63 00 06",
        ]
    );

    assert!(set(&leds).is_empty(), "nothing changed");
    leds[25] = Rgb::new(9, 9, 9);
    let side = ["raw-write 8 88 01 05 63 00 05", "raw-write 8 bc 00 09 09 09"];
    assert_eq!(set(&leds), side);
    // The card does not go back to one color for all, so that modes do not alternate.
    assert_eq!(set(&[Rgb::BLACK; LEDS]).len(), 20);
}

#[test]
fn a_card_without_rings_has_one_color() {
    let file = FILE.split("rings = 3").next().unwrap();
    let mut device = open(Box::new(card(REPLY)), file).unwrap();
    let info = device.init().unwrap();
    assert_eq!((&*info.zones[0].name, info.zones[0].leds), ("Card", 1));
    assert_eq!(info.zones.len(), 1);
}

#[test]
fn mistakes_in_the_areas_are_found() {
    use glint_core::data::Params as _;
    let area = |id, name: &str| super::Area {
        id,
        name: name.into(),
    };
    for (rings, areas, problem) in [
        (4, vec![], "0 to 3"),
        (0, vec![area(3, "a")], "needs `rings`"),
        (3, vec![area(2, "a")], "use 3, 5 or 6"),
        (3, vec![area(3, "a"), area(3, "b")], "twice"),
        (3, vec![area(3, "a"), area(5, "a")], "twice"),
    ] {
        let error = super::Params { rings, areas }.validate().unwrap_err();
        assert!(error.contains(problem), "{error}");
    }
}
