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
    }]
}

fn card(reply: [u8; 4]) -> Fake {
    Fake::model(move |t| (t.kind == Kind::RawRead).then(|| reply.to_vec()))
}

/// Only the probe, the fixed color mode and the color of the whole card are allowed. Everything else
/// counts as permanent: `aa` saves, other `88`, `b0` and `b1` set effects and zones, `ac` is unknown.
fn mark(transfer: &Transfer) -> Option<Mark> {
    match (transfer.kind, transfer.data.as_slice()) {
        (Kind::RawRead, _) | (Kind::RawWrite, [0xab, 0, 0, 0, 0, 0, 0, 0]) => None,
        (Kind::RawWrite, [0x40, _, _, _, 0, 0, 0, 0] | [0x88, 1, 5, 99, 0, 1, 0, 0]) => {
            Some(Mark::Lighting)
        }
        _ => Some(Mark::Persistent),
    }
}

fn device(fake: &Fake) -> Box<dyn Device> {
    open(Box::new(fake.clone()), FILE).unwrap()
}

fn show(device: &mut dyn Device, color: Rgb) -> Result<(), DeviceError> {
    device.lighting().unwrap().set_leds(&[color])
}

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
fn nothing_is_sent_after_a_failed_call() {
    for failing in 0..4 {
        let fake = card(REPLY).fail_at(failing);
        let mut device = device(&fake);
        let result = device
            .init()
            .and_then(|_| show(device.as_mut(), Rgb::new(1, 2, 3)));
        assert_eq!(result, Err(TransportError::Timeout.into()));
        assert!(show(device.as_mut(), Rgb::new(1, 2, 3)).is_err());
        assert!(device.init().is_err());
        assert_eq!(fake.calls(), failing + 1);
    }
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
    for leds in [&[][..], &[Rgb::BLACK; 2]] {
        assert!(device.lighting().unwrap().set_leds(leds).is_err());
    }
    assert_eq!(fake.calls(), 2);
    show(device.as_mut(), Rgb::BLACK).unwrap();
}

#[test]
fn the_fixture_marks_forbidden_commands() {
    for command in [0xaa, 0x88, 0xb0, 0xb1, 0xac] {
        let transfer = Transfer::new(Kind::RawWrite, [command, 1, 0, 99, 0, 1, 0, 0]);
        assert_eq!(mark(&transfer), Some(Mark::Persistent), "{command:02x}");
    }
    for effect in 2..=0x10 {
        let mut mode = wire::FIXED_COLOR;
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
