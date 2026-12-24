use std::sync::{Arc, Mutex};
use std::time::Duration;

use glint_core::bus::Match;
use glint_core::device::{Overlay, PanelSettings, PanelStats, Progress, Upload};
use glint_core::recording::{Kind, Transfer, unhex};
use glint_core::testing::Fake;
use glint_core::testing::suite::{Fixture, Mark};
use glint_core::transport::I2cIo;
use glint_core::{Device, DeviceError, Rgb, TransportError};
use proptest::prelude::*;

use super::picture::{self, tests::frame};
use super::wire::{self, Packet, Query};
use super::{RESYNC, open};

const FILE: &str = include_str!("../../../../devices/gigabyte-aorus-rtx-4090-master-lcd.toml");

/// Firmware F2.3, as on the RTX 3090 of aorus-rtx30-lcd. The version of the 4090 is not known yet.
const FIRMWARE: [u8; 4] = [0xd6, 0x23, 0, 0];
const IDLE: [u8; 4] = [0xd7, 0, 5, 2];

const SETTINGS: PanelSettings = PanelSettings {
    on: true,
    layout: 1,
    shown: [true, false, false, true, false, false, false, true],
    interval: 1,
    cycle: [0; 7],
    cycle_interval: 0,
    overlay: None,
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
        store: None,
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
        0xe5 if (1..=7).contains(&data[5]) || data[5] == 10 => 1,
        0xe7 if [1, 2].contains(&data[5]) => 1,
        0xe1 => 9,
        0xea if [1, 2].contains(&data[5]) => 13,
        0xf3 => 8,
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

/// Calls of a successful `init`: two queries and their answers.
const INIT: usize = 4;

fn started(fake: &Fake) -> Box<dyn Device> {
    let mut device = device(fake);
    device.init().unwrap();
    assert_eq!(fake.calls(), INIT);
    device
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
        [0xd6, 0xd7, 0xe5, 0xe1, 0xe7, 0xde, 0xdf, 0xe7, 0xe3]
    );
    device.release(None).unwrap();
    assert_eq!(fake.log().len(), 13, "9 writes, 4 replies, no release");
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
fn only_known_layouts_are_accepted() {
    for layout in 0..=u8::MAX {
        let fake = panel(FIRMWARE, IDLE);
        let result = configure(started(&fake).as_mut(), PanelSettings { layout, ..SETTINGS });
        assert_eq!(result.is_ok(), (1..=7).contains(&layout), "{layout}");
        assert_eq!(fake.calls() == INIT, result.is_err(), "{layout}");
    }
}

#[test]
fn an_interval_of_zero_is_refused() {
    let fake = panel(FIRMWARE, IDLE);
    let settings = PanelSettings {
        interval: 0,
        ..SETTINGS
    };
    assert!(configure(started(&fake).as_mut(), settings).is_err());
    assert_eq!(fake.calls(), INIT);
}

#[test]
fn settings_are_read_back() {
    let fake = panel(FIRMWARE, IDLE);
    let mut device = started(&fake);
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
    let mut device = started(&fake);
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
    assert_eq!(fake.calls(), INIT);
}

#[test]
fn after_a_bus_error_nothing_is_sent_until_a_new_start() {
    let fake = panel(FIRMWARE, IDLE).fail_at(INIT);
    let mut device = started(&fake);
    let result = show(device.as_mut(), STATS);
    assert_eq!(result, Err(TransportError::Timeout.into()));
    assert!(show(device.as_mut(), STATS).is_err());
    assert!(configure(device.as_mut(), SETTINGS).is_err());
    assert_eq!(fake.calls(), INIT + 1);
    device.init().unwrap();
    show(device.as_mut(), STATS).unwrap();
    assert_eq!(fake.pauses(), [RESYNC; 2]);
}

#[test]
fn the_fixture_marks_forbidden_traffic() {
    let allowed = [0xd6, 0xd7, 0xde, 0xdf, 0xe1, 0xe3, 0xe5, 0xe7, 0xea, 0xf3];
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
    assert!(persistent(&wire::layout(8)), "an unknown layout");
    assert!(persistent(&wire::upload(true)), "an upload");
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
        let sent = show(started(&fake).as_mut(), stats).is_ok();
        let log = fake.log().split_off(INIT);
        prop_assert_eq!(log.len(), usize::from(sent));
        for transfer in log {
            prop_assert_eq!(mark(&transfer), Some(Mark::Lighting));
            prop_assert!(!transfer.data.windows(4).any(|w| w == [0x01, 0x81, 0xfe, 0x7e]));
        }
    }
}

fn still() -> Upload {
    let picture = frame(|i| [i as u8, 7, 9]);
    picture::encode(&[picture], Duration::ZERO).unwrap()
}

fn animation() -> Upload {
    let frames = [frame(|i| [(i / 99) as u8, 0, 0]), frame(|_| [0, 0, 250])];
    picture::encode(&frames, Duration::from_millis(80)).unwrap()
}

/// All steps of an upload. Returns the pauses between them.
fn store(device: &mut dyn Device, upload: Upload) -> Result<Vec<Duration>, DeviceError> {
    let panel = device.panel().unwrap();
    panel.start_upload(upload)?;
    let mut pauses = Vec::new();
    let mut before = 0;
    while let Progress::Busy { percent, wait } = panel.upload_step()? {
        assert!((before..=100).contains(&percent));
        before = percent;
        pauses.push(wait);
    }
    Ok(pauses)
}

/// From the analysis of the vendor software, the second one for a file that comes with it.
#[test]
fn upload_headers_match_the_test_vectors() {
    let vendor = Upload {
        data: vec![0; 3_029_880],
        frames: 32,
        delay_ms: 100,
    };
    for (upload, hex, seconds) in [
        (still(), "f1cb55ac3801f2580001000001aa0000000200", 5),
        (vendor, "f1cb55ac38000000000200002e3c0020640200", 95),
    ] {
        let mut expected = unhex(hex).unwrap();
        expected.resize(256, 0);
        assert_eq!(wire::upload_header(&upload).as_slice(), expected);
        assert_eq!(wire::erase_time(&upload), Duration::from_secs(seconds));
    }
    assert_eq!(wire::upload(true)[..7], [0xf2, 0xcb, 0x55, 0xac, 0x38, 1, 0]);
    assert_eq!(wire::upload(false)[..7], [0xf2, 0xcb, 0x55, 0xac, 0x38, 2, 0]);
}

#[test]
fn an_upload_sends_every_page_once_between_its_marks() {
    for (upload, layout) in [(still(), 4), (animation(), 6)] {
        let fake = panel(FIRMWARE, IDLE);
        let mut device = started(&fake);
        let pauses = store(device.as_mut(), upload.clone()).unwrap();
        assert!(pauses.contains(&wire::erase_time(&upload)));
        let log = fake.log().split_off(INIT);
        let writes: Vec<_> = log.iter().filter(|t| t.kind == Kind::RawWrite).collect();
        let data = |t: &&Transfer| t.data.clone();
        let mut expected = vec![Query::Upload.packet()];
        expected.extend((layout == 6).then(|| wire::layout(6)));
        expected.push(wire::upload(true));
        expected.push(wire::upload_header(&upload));
        let pages = picture::page_count(&upload);
        expected.extend((0..pages).map(|n| picture::page(&upload, n)));
        expected.push(wire::upload(false));
        expected.push(Query::Upload.packet());
        expected.extend([wire::layout(1), wire::layout(layout)]);
        assert!(writes.iter().map(data).eq(expected), "layout {layout}");
        show(device.as_mut(), STATS).unwrap();
    }
}

#[test]
fn nothing_else_is_sent_during_an_upload() {
    let fake = panel(FIRMWARE, IDLE);
    let mut device = started(&fake);
    let panel = device.panel().unwrap();
    panel.start_upload(still()).unwrap();
    for _ in 0..10 {
        panel.upload_step().unwrap();
    }
    let calls = fake.calls();
    assert!(panel.start_upload(still()).is_err());
    assert!(panel.show_stats(&STATS).is_err());
    assert!(panel.configure(&SETTINGS).is_err());
    // Nothing tells the panel to stop, it ends the upload itself.
    device.release(None).unwrap();
    assert!(show(device.as_mut(), STATS).is_err());
    assert_eq!(fake.calls(), calls);
}

#[test]
fn an_upload_stops_at_the_first_error() {
    // Two for the question, then begin, header and the pages, or the question at the end.
    let pages = picture::page_count(&still());
    for at in [0, 1, 2, 3, 4, 100, 3 + pages, 4 + pages, 5 + pages, 8 + pages] {
        let fake = panel(FIRMWARE, IDLE).fail_at(INIT + at);
        let mut device = started(&fake);
        assert!(store(device.as_mut(), still()).is_err(), "{at}");
        let calls = fake.calls();
        assert_eq!(calls, INIT + at + 1);
        let panel = device.panel().unwrap();
        assert_eq!(panel.upload_step(), Ok(Progress::Done));
        assert!(panel.show_stats(&STATS).is_err());
        assert!(store(device.as_mut(), still()).is_err());
        assert_eq!(fake.calls(), calls, "{at}");
    }
}

/// Collects bytes to packets of 256 across writes, as the firmware does.
#[derive(Default)]
struct Assembler {
    buffer: Vec<u8>,
    commands: Vec<u8>,
    reply: [u8; 4],
    /// The write that breaks off, and after how many bytes.
    breaks: Option<(usize, usize)>,
    writes: usize,
    /// Whether an incomplete packet is dropped after a pause. Not known for every card.
    watchdog: bool,
}

#[derive(Clone)]
struct Wire(Arc<Mutex<Assembler>>);

impl I2cIo for Wire {
    fn read_byte(&mut self, _: u8) -> Result<u8, TransportError> {
        unreachable!()
    }
    fn write_byte(&mut self, _: u8, _: u8) -> Result<(), TransportError> {
        unreachable!()
    }
    fn write_block(&mut self, _: u8, _: &[u8]) -> Result<(), TransportError> {
        unreachable!()
    }
    fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        let mut panel = self.0.lock().unwrap();
        let broken = panel.breaks.filter(|(n, _)| *n == panel.writes);
        panel.writes += 1;
        let arrived = broken.map_or(data.len(), |(_, bytes)| bytes);
        panel.buffer.extend(&data[..arrived]);
        if panel.buffer.len() >= 256 {
            let packet: Vec<u8> = panel.buffer.drain(..256).collect();
            panel.commands.push(packet[0]);
            panel.reply = match packet[0] {
                0xd6 => FIRMWARE,
                0xd7 => IDLE,
                other => [other, 0, 0, 0],
            };
        }
        broken.map_or(Ok(()), |_| Err(TransportError::Timeout))
    }
    fn read(&mut self, buf: &mut [u8]) -> Result<(), TransportError> {
        buf.copy_from_slice(&self.0.lock().unwrap().reply);
        Ok(())
    }
    fn pause(&mut self, time: Duration) {
        let mut panel = self.0.lock().unwrap();
        if panel.watchdog && time >= Duration::from_secs(1) {
            panel.buffer.clear();
        }
    }
}

/// A caller that ignores errors and keeps going must not get values read as commands.
#[test]
fn a_broken_write_never_turns_values_into_commands() {
    // Every value holds the number of a command that saves or erases.
    let stats = PanelStats {
        temperature: 0xaa,
        core_mhz: 0xf1f1,
        core_load: 0xf2,
        fan_rpm: 0xaaaa,
        memory_mhz: 0xf1aa,
        memory_load: 0xaa,
        fps: 0xf2f1,
        watts: 0xaaf2,
    };
    for watchdog in [true, false] {
        for write in 0..8 {
            for bytes in 0..=256 {
                let panel = Wire(Arc::new(Mutex::new(Assembler {
                    breaks: Some((write, bytes)),
                    watchdog,
                    ..Assembler::default()
                })));
                let mut device = open(Box::new(panel.clone()), FILE).unwrap();
                for _ in 0..4 {
                    if device.init().is_ok() {
                        let _ = configure(device.as_mut(), SETTINGS);
                    }
                    for _ in 0..3 {
                        let _ = show(device.as_mut(), stats);
                    }
                }
                let recovered = device.init().is_ok() && show(device.as_mut(), stats).is_ok();
                let commands = &panel.0.lock().unwrap().commands;
                let harmful = commands.iter().any(|c| [0xaa, 0xf1, 0xf2].contains(c));
                assert!(!harmful, "write {write}, {bytes} bytes: {commands:02x?}");
                assert!(recovered || !watchdog, "write {write}, {bytes} bytes");
            }
        }
    }
}

/// Bytes as in the vendor's program, `GvLcdApi.SetLoop`.
#[test]
fn layouts_take_turns() {
    let packet = wire::cycle([1, 2, 0, 0, 0, 0, 0], 5);
    assert_eq!(packet[..9], [0xf3, 0xcb, 0x55, 0xac, 0x38, 5, 1, 2, 0]);

    let fake = panel(FIRMWARE, IDLE);
    let settings = PanelSettings {
        cycle: [1, 6, 7, 0, 0, 0, 0],
        cycle_interval: 10,
        ..SETTINGS
    };
    configure(started(&fake).as_mut(), settings).unwrap();
    let sent: Vec<_> = fake.log().into_iter().skip(INIT).collect();
    assert_eq!(sent[0].data[..9], [0xf3, 0xcb, 0x55, 0xac, 0x38, 10, 1, 6, 7]);
    assert_eq!(sent[1].data[..6], [0xe5, 0xcb, 0x55, 0xac, 0x38, 10]);

    for (cycle, cycle_interval) in [
        ([1, 8, 0, 0, 0, 0, 0], 5),
        ([1, 0, 2, 0, 0, 0, 0], 5),
        ([0, 1, 0, 0, 0, 0, 0], 5),
        ([1, 2, 0, 0, 0, 0, 0], 0),
    ] {
        let fake = panel(FIRMWARE, IDLE);
        let settings = PanelSettings {
            cycle,
            cycle_interval,
            ..SETTINGS
        };
        assert!(configure(started(&fake).as_mut(), settings).is_err());
        assert_eq!(fake.calls(), INIT, "{cycle:?}");
    }
}

/// Bytes as in the vendor's program, `GvLcdApi.SetImageTpl`.
#[test]
fn values_are_drawn_over_the_animation_until_a_look_without_them() {
    let over = Overlay {
        color: Rgb::new(0xff, 0x10, 0x20),
        x: 300,
        y: 64,
    };
    let fake = panel(FIRMWARE, IDLE);
    let mut device = started(&fake);
    let overlays = || -> Vec<Vec<u8>> {
        let log = fake.log().into_iter().filter(|t| t.data[0] == 0xea);
        log.map(|t| t.data[5..18].to_vec()).collect()
    };
    let animation = PanelSettings {
        layout: 6,
        ..SETTINGS
    };
    configure(device.as_mut(), animation).unwrap();
    assert!(overlays().is_empty(), "only a look with an overlay sends it");
    let with = PanelSettings {
        overlay: Some(over),
        ..animation
    };
    configure(device.as_mut(), with).unwrap();
    let on = vec![1, 0xff, 0x10, 0x20, 0, 0, 1, 64, 1, 44, 0, 64, 1];
    assert_eq!(overlays(), [on]);
    configure(device.as_mut(), SETTINGS).unwrap();
    configure(device.as_mut(), SETTINGS).unwrap();
    assert_eq!(overlays().len(), 2, "it is ended once");
    assert_eq!(overlays()[1][12], 0);

    for (x, y) in [(320, 0), (0, 170)] {
        let calls = fake.calls();
        let overlay = Some(Overlay { x, y, ..over });
        let outside = PanelSettings { overlay, ..with };
        assert!(configure(device.as_mut(), outside).is_err());
        assert_eq!(fake.calls(), calls);
    }
}
