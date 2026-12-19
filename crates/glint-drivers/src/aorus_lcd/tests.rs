use glint_core::bus::Match;
use glint_core::device::{PanelSettings, PanelStats};
use glint_core::recording::{Kind, Transfer, unhex};
use glint_core::testing::Fake;
use glint_core::testing::suite::{Fixture, Mark};
use glint_core::{Device, DeviceError, TransportError};
use proptest::prelude::*;

use super::wire::{self, Packet, Query};
use super::open;

const FILE: &str = include_str!("../../../../devices/gigabyte-aorus-rtx-4090-master-lcd.toml");

/// Firmware F2.3, as on the RTX 3090 of aorus-rtx30-lcd. The version of the 4090 is not known yet.
const FIRMWARE: [u8; 4] = [0xd6, 0x23, 0, 0];
const IDLE: [u8; 4] = [0xd7, 0, 5, 2];

const SETTINGS: PanelSettings = PanelSettings {
    on: true,
    layout: 1,
    shown: [true, false, false, true, false, false, false, true],
    interval: 1,
};

const STATS: PanelStats = PanelStats {
    temperature: 55,
    core_mhz: 2520,
    core_load: 97,
    fan_rpm: 1450,
    memory_mhz: 1313,
    memory_load: 62,
    fps: 144,
    watts: 412,
};

pub fn fixtures() -> Vec<Fixture> {
    vec![Fixture {
        file: FILE,
        device: || panel(FIRMWARE, IDLE),
        mark,
    }]
}

/// A panel that remembers its settings.
fn panel(firmware: [u8; 4], upload: [u8; 4]) -> Fake {
    let mut layout = [0xde, 4, 1, 2];
    let mut shown = [0xdf, 0, 5, 2];
    let mut reply = None;
    Fake::model(move |t| {
        if t.kind == Kind::RawRead {
            return reply.take().map(Vec::from);
        }
        let args = &t.data[5..];
        match t.data[0] {
            0xd6 => reply = Some(firmware),
            0xd7 => reply = Some(upload),
            0xde => reply = Some(layout),
            0xdf => reply = Some(shown),
            0xe5 => layout[1] = args[0],
            0xe7 => layout[2] = args[0],
            0xe1 => {
                shown[1] = (0..8).map(|i| args[i] << i).sum();
                shown[2] = args[8];
            }
            _ => {}
        }
        None
    })
}

/// Only the known harmless commands pass, with nothing behind their parameters. Everything else
/// counts as permanent: `aa` saves, `f1` and `f2` upload, and a raw page is picture data.
fn mark(transfer: &Transfer) -> Option<Mark> {
    if transfer.kind == Kind::RawRead {
        return None;
    }
    let data = &transfer.data;
    if transfer.kind != Kind::RawWrite || data.len() != 256 || data[1..5] != [0xcb, 0x55, 0xac, 0x38]
    {
        return Some(Mark::Persistent);
    }
    let parameters = match data[0] {
        0xd6 | 0xd7 | 0xde | 0xdf => 0,
        0xe5 if [1, 2, 3, 7].contains(&data[5]) => 1,
        0xe7 if [1, 2].contains(&data[5]) => 1,
        0xe1 => 9,
        0xe3 => 13,
        _ => return Some(Mark::Persistent),
    };
    if data[5 + parameters..].iter().any(|b| *b != 0) {
        return Some(Mark::Persistent);
    }
    (parameters > 0).then_some(Mark::Lighting)
}

fn device(fake: &Fake) -> Box<dyn Device> {
    open(Box::new(fake.clone()), FILE).unwrap()
}

fn configure(device: &mut dyn Device, settings: PanelSettings) -> Result<(), DeviceError> {
    device.panel().unwrap().configure(&settings)
}

fn show(device: &mut dyn Device, stats: PanelStats) -> Result<(), DeviceError> {
    device.panel().unwrap().show_stats(&stats)
}

/// Opcodes written so far.
fn opcodes(fake: &Fake) -> Vec<u8> {
    let writes = fake.log().into_iter().filter(|t| t.kind == Kind::RawWrite);
    writes.map(|t| t.data[0]).collect()
}

/// Computed from the protocol description, not recorded.
#[test]
fn packets_match_the_test_vectors() {
    let vectors: [(Packet, &str); 12] = [
        (Query::Firmware.packet(), "d6cb55ac38"),
        (Query::Upload.packet(), "d7cb55ac38"),
        (Query::Layout.packet(), "decb55ac38"),
        (Query::Shown.packet(), "dfcb55ac38"),
        (wire::power(true), "e7cb55ac3801"),
        (wire::power(false), "e7cb55ac3802"),
        (wire::layout(1), "e5cb55ac3801"),
        (wire::layout(4), "e5cb55ac3804"),
        (wire::layout(6), "e5cb55ac3806"),
        (wire::layout(10), "e5cb55ac380a"),
        (
            wire::shown(SETTINGS.shown, SETTINGS.interval),
            "e1cb55ac38010000010000000101",
        ),
        (
            wire::stats(&STATS),
            "e3cb55ac383709d86105aa05213e0090019c",
        ),
    ];
    for (packet, hex) in vectors {
        let mut expected = unhex(hex).unwrap();
        expected.resize(256, 0);
        assert_eq!(packet.as_slice(), expected, "{hex}");
    }
}

#[test]
fn a_session_sends_only_the_expected_commands() {
    let fake = panel(FIRMWARE, IDLE);
    let mut device = device(&fake);
    let info = device.init().unwrap();
    assert_eq!(info.firmware.as_deref(), Some("F2.3"));
    assert_eq!(info.screen, None, "pictures would need uploads");
    configure(device.as_mut(), SETTINGS).unwrap();
    show(device.as_mut(), STATS).unwrap();
    assert!(device.screen().is_none());
    assert_eq!(
        opcodes(&fake),
        [0xd6, 0xd7, 0xe5, 0xe1, 0xe7, 0xde, 0xdf, 0xe3]
    );
    device.release(None).unwrap();
    assert_eq!(fake.log().len(), 12, "8 writes, 4 replies, no release");
}

#[test]
fn init_refuses_a_panel_without_firmware() {
    for reply in [[0xd6, 0, 0, 0], [0; 4], [0xff; 4]] {
        let fake = panel(reply, IDLE);
        assert_eq!(
            device(&fake).init(),
            Err(DeviceError::BadReply {
                command: "firmware query",
                got: reply.to_vec()
            })
        );
        assert_eq!(opcodes(&fake), [0xd6], "nothing is sent after the refusal");
    }
}

/// In upload mode newer panels answer every query like the firmware query.
#[test]
fn init_refuses_a_panel_in_an_upload() {
    for reply in [[0xd7, 1, 5, 2], FIRMWARE] {
        let fake = panel(FIRMWARE, reply);
        assert_eq!(
            device(&fake).init(),
            Err(DeviceError::BadReply {
                command: "upload query",
                got: reply.to_vec()
            })
        );
        assert_eq!(opcodes(&fake), [0xd6, 0xd7]);
    }
}

#[test]
fn only_built_in_layouts_are_accepted() {
    for layout in 0..=u8::MAX {
        let fake = panel(FIRMWARE, IDLE);
        let result = configure(device(&fake).as_mut(), PanelSettings { layout, ..SETTINGS });
        assert_eq!(result.is_ok(), [1, 2, 3, 7].contains(&layout), "{layout}");
        assert_eq!(fake.calls() == 0, result.is_err(), "{layout}");
    }
}

#[test]
fn an_interval_of_zero_is_refused() {
    let fake = panel(FIRMWARE, IDLE);
    let settings = PanelSettings {
        interval: 0,
        ..SETTINGS
    };
    assert!(configure(device(&fake).as_mut(), settings).is_err());
    assert_eq!(fake.calls(), 0);
}

#[test]
fn settings_are_read_back() {
    let fake = panel(FIRMWARE, IDLE);
    let mut device = device(&fake);
    for on in [true, false] {
        configure(device.as_mut(), PanelSettings { on, ..SETTINGS }).unwrap();
        let reads: Vec<[u8; 4]> = fake
            .log()
            .into_iter()
            .filter(|t| t.kind == Kind::RawRead)
            .map(|t| t.data.try_into().unwrap())
            .collect();
        let [.., layout, shown] = reads[..] else {
            panic!("two replies expected, got {reads:?}");
        };
        assert_eq!(wire::parse_layout(layout), (1, on));
        assert_eq!(wire::parse_shown(shown), (SETTINGS.shown, 1));
    }
}

/// Reply of an RTX 3090 that shows temperature, load and memory, from aorus-rtx30-lcd.
#[test]
fn recorded_replies_are_understood() {
    assert_eq!(wire::parse_layout([0xde, 1, 1, 2]), (1, true));
    let shown = [true, false, true, false, false, true, false, false];
    assert_eq!(wire::parse_shown([0xdf, 0x25, 5, 2]), (shown, 5));
    assert!(wire::idle(IDLE));
}

#[test]
fn values_that_restart_the_panel_are_not_sent() {
    let fake = panel(FIRMWARE, IDLE);
    let mut device = device(&fake);
    for stats in [
        PanelStats {
            temperature: 0x01,
            core_mhz: 0x81fe,
            core_load: 0x7e,
            ..STATS
        },
        PanelStats {
            core_load: 0x01,
            fan_rpm: 0x81fe,
            memory_mhz: 0x7e00,
            ..STATS
        },
        PanelStats {
            memory_load: 0x01,
            fps: 0x81fe,
            watts: 0x7e00,
            ..STATS
        },
    ] {
        assert!(show(device.as_mut(), stats).is_err(), "{stats:?}");
    }
    assert_eq!(fake.calls(), 0);
}

#[test]
fn a_bus_error_is_reported() {
    let fake = panel(FIRMWARE, IDLE).fail_at(0);
    let result = show(device(&fake).as_mut(), STATS);
    assert_eq!(result, Err(TransportError::Timeout.into()));
}

#[test]
fn the_fixture_marks_forbidden_traffic() {
    let allowed = [0xd6, 0xd7, 0xde, 0xdf, 0xe1, 0xe3, 0xe5, 0xe7];
    for opcode in 0..=u8::MAX {
        let mut data = wire::layout(1);
        data[0] = opcode;
        // Queries have no parameter.
        data[5] = u8::from(opcode >= 0xe0);
        let persistent = mark(&Transfer::new(Kind::RawWrite, data)) == Some(Mark::Persistent);
        assert_eq!(persistent, !allowed.contains(&opcode), "{opcode:02x}");
    }
    let persistent = |data: &[u8]| {
        mark(&Transfer::new(Kind::RawWrite, data)) == Some(Mark::Persistent)
    };
    assert!(persistent(&[0; 256]), "a raw page");
    assert!(persistent(&wire::power(true)[..8]), "a short command");
    assert!(persistent(&wire::layout(4)), "an uploaded picture");
}

/// The other chip on this adapter controls the lights.
#[test]
fn shipped_files_name_the_address_of_the_panel() {
    let catalog = crate::catalog().unwrap_or_else(|_| panic!("the data files are valid"));
    let panels = catalog
        .entries()
        .iter()
        .filter(|e| e.info.protocol == "aorus-lcd");
    for entry in panels {
        assert!(
            matches!(&entry.info.r#match, Match::GpuI2c(m) if m.address == 0x61),
            "{}",
            entry.info.id
        );
    }
}

proptest! {
    #[test]
    fn any_values_give_one_harmless_packet_or_an_error(bytes: [u8; 3], words: [u16; 5]) {
        let fake = panel(FIRMWARE, IDLE);
        let stats = PanelStats {
            temperature: bytes[0],
            core_mhz: words[0],
            core_load: bytes[1],
            fan_rpm: words[1],
            memory_mhz: words[2],
            memory_load: bytes[2],
            fps: words[3],
            watts: words[4],
        };
        let sent = show(device(&fake).as_mut(), stats).is_ok();
        let log = fake.log();
        prop_assert_eq!(log.len(), usize::from(sent));
        for transfer in log {
            prop_assert_eq!(mark(&transfer), Some(Mark::Lighting));
            prop_assert!(!transfer.data.windows(4).any(|w| w == [0x01, 0x81, 0xfe, 0x7e]));
        }
    }
}
