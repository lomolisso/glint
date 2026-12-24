use std::time::{Duration, Instant};

use glint_core::device::Lighting;
use glint_core::recording::{Kind, Operation, Recording, Transfer, unhex};
use glint_core::testing::Fake;
use glint_core::testing::suite::{Fixture, Mark};
use glint_core::{Device, DeviceError, Rgb, TransportError};
use proptest::prelude::*;

use super::wire::{self, Access};
use super::{BLOCK_PAUSE, Bus, ID_PAUSE, Module, REFRESH};

const FILE: &str = include_str!("../../../../devices/corsair-dominator-platinum-ddr5.toml");
const RECORDING: &str = include_str!("../../../../recordings/corsair-dominator-platinum-ddr5.rec");
const LEDS: usize = 12;

/// iCUE traffic with a Dominator Platinum DDR5 module, from OpenRGB issue #3994.
const INFO: &str = "1c1b0106000104000501090030f0040c061989afca7e3860c01b00f50400ed2f";
const INFO_CRC: u8 = 0xec;

pub fn fixtures() -> Vec<Fixture> {
    vec![Fixture {
        file: FILE,
        device: module,
        mark,
        store: None,
    }]
}

/// Written apart from the driver's allowlist, so that a mistake there is noticed.
fn mark(t: &Transfer) -> Option<Mark> {
    match (t.kind, t.data.as_slice()) {
        (Kind::ReadByte, [0x30 | 0x40 | 0x42 | 0x43 | 0x44, ..])
        | (Kind::WriteByte, [0x21 | 0x61, 0]) => None,
        (Kind::WriteBlock, [0x31 | 0x32, ..]) => Some(Mark::Lighting),
        _ => Some(Mark::Persistent),
    }
}

fn info() -> [u8; 32] {
    unhex(INFO).unwrap().try_into().unwrap()
}

/// The information block with other bytes and a checksum that fits.
fn info_with(changes: &[(usize, u8)]) -> ([u8; 32], u8) {
    let mut info = info();
    for (at, value) in changes {
        info[*at] = *value;
    }
    (info, wire::crc8(&info))
}

fn module() -> Fake {
    module_with(info(), INFO_CRC)
}

fn module_with(info: [u8; 32], checksum: u8) -> Fake {
    let mut selected = false;
    let mut next = info.len();
    Fake::model(move |t| match (t.kind, t.data.as_slice()) {
        (Kind::ReadByte, [0x43]) => Some(vec![0x1b]),
        (Kind::ReadByte, [0x44]) => Some(vec![0x04]),
        (Kind::WriteByte, [0x61, 0]) => {
            selected = true;
            None
        }
        (Kind::WriteByte, [0x21, 0]) if selected => {
            next = 0;
            None
        }
        (Kind::ReadByte, [0x40]) => {
            let byte = info.get(next).copied();
            next += 1;
            byte.map(|b| vec![b])
        }
        (Kind::ReadByte, [0x42]) => Some(vec![checksum]),
        _ => None,
    })
}

fn start(fake: &Fake, file: &str) -> Module {
    let mut module = Module::new(Box::new(fake.clone()), file).unwrap();
    module.init().unwrap();
    module
}

/// Color blocks as register and data.
fn blocks(fake: &Fake) -> Vec<Vec<u8>> {
    let log = fake.log();
    let blocks = log.iter().filter(|t| t.kind == Kind::WriteBlock);
    blocks.map(|t| t.data.clone()).collect()
}

fn hex(text: &str) -> Vec<u8> {
    unhex(&text.replace(' ', "")).unwrap()
}

fn gradient(start: [u8; 3]) -> Vec<Rgb> {
    let [r, g, b] = start;
    (0..LEDS as u8)
        .map(|i| Rgb::new(r + i, g + i, b + i))
        .collect()
}

fn solid(r: u8, g: u8, b: u8) -> Vec<Rgb> {
    vec![Rgb::new(r, g, b); LEDS]
}

/// Shows one frame and compares both blocks.
fn check_frame(file: &str, leds: &[Rgb], first: &str, second: &str) {
    let fake = module();
    start(&fake, file).set_leds(leds).unwrap();
    let expected = [hex(&format!("31{first}")), hex(&format!("32{second}"))];
    assert_eq!(blocks(&fake), expected);
}

#[test]
fn checksum_has_the_known_check_value() {
    assert_eq!(wire::crc8(b"123456789"), 0xf4);
}

/// Vectors made with OpenLinkHub's code.
#[test]
fn frames_in_wire_order() {
    let file = FILE.replace("reversed = true", "reversed = false");
    let ff = "ff".repeat(31);
    let vectors = [
        (solid(0, 0, 0), format!("0c{}", "00".repeat(31)), "00 00 00 00 00 56"),
        (solid(0xff, 0, 0), format!("0c{}ff", "ff0000".repeat(10)), "00 00 ff 00 00 09"),
        (solid(0xff, 0xff, 0xff), format!("0c{ff}"), "ff ff ff ff ff 2e"),
        (solid(0x8c, 0x16, 0x25), format!("0c{}8c", "8c1625".repeat(10)), "16 25 8c 16 25 b4"),
        (
            gradient([0x10, 0x40, 0x80]),
            "0c 10 40 80 11 41 81 12 42 82 13 43 83 14 44 84 15 45 85 16 46 86 17 47 87 18 48 88 19 49 89 1a".into(),
            "4a 8a 1b 4b 8b f9",
        ),
    ];
    for (leds, first, second) in vectors {
        check_frame(&file, &leds, &first, second);
    }
}

/// Vectors made with OpenRGB's code.
#[test]
fn frames_in_reversed_order() {
    let mut first_led = solid(0, 0, 0);
    first_led[0] = Rgb::new(0xff, 0xff, 0xff);
    let dark = format!("0c{}", "00".repeat(31));
    let vectors = [
        (solid(0xff, 0, 0), format!("0c{}ff", "ff0000".repeat(10)), "00 00 ff 00 00 09"),
        (
            gradient([0, 0x10, 0x20]),
            "0c 0b 1b 2b 0a 1a 2a 09 19 29 08 18 28 07 17 27 06 16 26 05 15 25 04 14 24 03 13 23 02 12 22 01".into(),
            "11 21 00 10 20 05",
        ),
        (first_led, dark.clone(), "00 00 ff ff ff 59"),
        (solid(0, 0, 0), dark, "00 00 00 00 00 56"),
    ];
    for (leds, first, second) in vectors {
        check_frame(FILE, &leds, &first, second);
    }
}

#[test]
fn ten_leds_fit_in_one_block() {
    let fake = module();
    let file = FILE.replace("leds = 12", "leds = 10");
    let red = [Rgb::new(0xff, 0, 0); 10];
    start(&fake, &file).set_leds(&red).unwrap();
    let expected = hex(&format!("310a{}6c", "ff0000".repeat(10)));
    assert_eq!(blocks(&fake), [expected]);
}

#[test]
fn a_real_information_block_is_accepted() {
    let fake = module();
    let mut module = Module::new(Box::new(fake.clone()), FILE).unwrap();
    let info = module.init().unwrap();
    assert_eq!(info.firmware.as_deref(), Some("1.5.9"));
    assert_eq!(info.zones.iter().map(|z| z.leds).sum::<usize>(), LEDS);

    let log = fake.log();
    let sent: Vec<_> = log.iter().map(|t| (t.kind, t.data[0])).collect();
    let mut expected = vec![
        (Kind::ReadByte, 0x43),
        (Kind::ReadByte, 0x44),
        (Kind::WriteByte, 0x61),
        (Kind::WriteByte, 0x21),
    ];
    expected.extend([(Kind::ReadByte, 0x40); 32]);
    expected.push((Kind::ReadByte, 0x42));
    assert_eq!(sent, expected);
}

/// The frames that a person saw on the module, so a change of the order is noticed.
#[test]
fn the_recording_is_repeated() {
    let recording: Recording = RECORDING.parse().unwrap();
    let transfers = |op: &Operation| op.transfers().cloned().collect::<Vec<_>>();
    let identify = transfers(recording.named("identify").next().unwrap());
    let mut answers = identify.clone().into_iter();
    let fake = Fake::model(move |t| {
        let next = answers.next().filter(|_| t.kind != Kind::WriteBlock)?;
        (t.kind == Kind::ReadByte).then(|| vec![next.data[1]])
    });
    let mut module = start(&fake, FILE);
    let sent = |t: &Transfer| (t.kind, t.data[0]);
    let log: Vec<_> = fake.log().iter().map(sent).collect();
    assert_eq!(log, identify.iter().map(sent).collect::<Vec<_>>());

    let (red, blue) = (Rgb::new(255, 0, 0), Rgb::new(0, 0, 255));
    let first_red = |count| {
        let mut leds = vec![blue; LEDS];
        leds[..count].fill(red);
        leds
    };
    let shown = [solid(255, 0, 0), solid(0, 255, 0), solid(0, 0, 255)];
    let shown: Vec<_> = shown
        .into_iter()
        .chain([2, 4, 6, 8].map(first_red))
        .collect();
    let frames: Vec<_> = recording.named("frame").map(transfers).collect();
    assert_eq!(frames.len(), shown.len());
    for (leds, frame) in shown.iter().zip(frames) {
        let before = blocks(&fake).len();
        module.set_leds(leds).unwrap();
        let expected: Vec<_> = frame.into_iter().map(|t| t.data).collect();
        assert_eq!(blocks(&fake)[before..], expected);
    }
}

/// The module must be refused, and no color sent even if the caller goes on.
fn refused(fake: Fake, reason: &str) {
    let mut module = Module::new(Box::new(fake.clone()), FILE).unwrap();
    let error = module.init().unwrap_err().to_string();
    assert!(error.contains(reason), "{error}");
    assert!(module.set_leds(&solid(1, 2, 3)).is_err());
    assert_eq!(blocks(&fake), Vec::<Vec<u8>>::new());
}

#[test]
fn one_flipped_bit_refuses_the_module() {
    for bit in 0..256 {
        let mut damaged = info();
        damaged[bit / 8] ^= 1 << (bit % 8);
        refused(module_with(damaged, INFO_CRC), "damaged");
    }
    for bit in 0..8 {
        refused(module_with(info(), INFO_CRC ^ (1 << bit)), "damaged");
    }
}

#[test]
fn other_modules_are_refused() {
    let cases: [(&[_], _); 4] = [
        (&[(0, 0x1d)], "unknown module 1b1d:0601"),
        (&[(2, 0x02)], "unknown module 1b1c:0602"),
        (&[(2, 0), (3, 0)], "unknown module 1b1c:0000"),
        (&[(28, 3)], "protocol 3"),
    ];
    for (changes, reason) in cases {
        let (info, checksum) = info_with(changes);
        refused(module_with(info, checksum), reason);
    }
    let (info, checksum) = info_with(&[(2, 0x00), (28, 5)]);
    start(&module_with(info, checksum), FILE);
}

/// Anything else on the memory bus must not get a single write.
#[test]
fn only_known_controllers_are_accepted() {
    for a in 0..=u8::MAX {
        for b in 0..=u8::MAX {
            let known = [0x1a, 0x1b, 0x1c].contains(&a) && [0x01, 0x03, 0x04].contains(&b);
            assert_eq!(wire::is_controller([a, b]), known, "{a:02x} {b:02x}");
        }
    }
}

#[test]
fn identification_is_tried_three_times() {
    let fake = module().fail_at(0);
    start(&fake, FILE);
    assert_eq!(fake.pauses(), [ID_PAUSE]);

    let other_chip = Fake::model(|_| Some(vec![0x1b]));
    refused(other_chip.clone(), "identification: [1b, 1b]");
    assert_eq!(other_chip.calls(), 6, "nothing is written");
    assert_eq!(other_chip.pauses(), [ID_PAUSE; 2]);
}

#[test]
fn a_failed_first_block_skips_the_second() {
    let calls = {
        let fake = module();
        start(&fake, FILE);
        fake.calls()
    };
    let red = solid(0xff, 0, 0);
    for (failed, sent) in [(0, 0), (1, 1)] {
        let fake = module().fail_at(calls + failed);
        let mut module = start(&fake, FILE);
        let error = DeviceError::Transport(TransportError::Timeout);
        assert_eq!(module.set_leds(&red), Err(error));
        assert_eq!(blocks(&fake).len(), sent);
        // The same frame is sent in full, not taken for shown.
        module.set_leds(&red).unwrap();
        assert_eq!(blocks(&fake).len(), sent + 2);
    }
}

#[test]
fn whole_frames_are_cached() {
    let fake = module();
    let mut module = start(&fake, FILE);
    let now = Instant::now();
    let mut leds = solid(0, 0, 0);
    let show = |module: &mut Module, leds: &[Rgb], after| {
        module.show(leds, now + after).unwrap();
        blocks(&fake).len()
    };
    let soon = REFRESH - Duration::from_millis(1);
    assert_eq!(show(&mut module, &leds, Duration::ZERO), 2);
    assert_eq!(show(&mut module, &leds, soon), 2, "unchanged");
    assert_eq!(show(&mut module, &leds, REFRESH), 4, "refreshed");
    // Only the second block differs, but both are sent.
    leds[0] = Rgb::new(1, 1, 1);
    assert_eq!(show(&mut module, &leds, REFRESH), 6, "changed");
    module.init().unwrap();
    assert_eq!(show(&mut module, &leds, REFRESH), 8, "after a new start");
    assert_eq!(fake.pauses(), [BLOCK_PAUSE; 8]);
}

#[test]
fn only_listed_registers_are_reachable() {
    let fake = Fake::model(|_| Some(vec![0]));
    let mut bus = Bus(Box::new(fake.clone()));
    for register in 0..=0xff {
        let reads = matches!(register, 0x30 | 0x40 | 0x42 | 0x43 | 0x44);
        assert_eq!(bus.run(Access::Read(register)).is_ok(), reads);
        for value in 0..=0xff {
            let writes = matches!(register, 0x21 | 0x61) && value == 0;
            assert_eq!(bus.run(Access::Write(register, value)).is_ok(), writes);
        }
        let colors = matches!(register, 0x31 | 0x32);
        assert_eq!(bus.run(Access::Block(register, &[0; 32])).is_ok(), colors);
        assert!(bus.run(Access::Block(register, &[0; 33])).is_err());
        assert!(bus.run(Access::Block(register, &[])).is_err());
    }
    assert_eq!(fake.calls(), 5 + 2 + 2, "refused accesses never reach the bus");
}

proptest! {
    #[test]
    fn blocks_join_back_to_the_frame(
        colors in prop::collection::vec(any::<[u8; 3]>(), 1..=20),
        reversed: bool,
    ) {
        let fake = module();
        let file = FILE
            .replace("leds = 12", &format!("leds = {}", colors.len()))
            .replace("reversed = true", &format!("reversed = {reversed}"));
        let leds: Vec<_> = colors.iter().map(|[r, g, b]| Rgb::new(*r, *g, *b)).collect();
        start(&fake, &file).set_leds(&leds).unwrap();

        let sent = blocks(&fake);
        let registers: Vec<_> = sent.iter().map(|b| b[0]).collect();
        prop_assert_eq!(&registers, &[0x31, 0x32][..sent.len()]);
        let joined: Vec<u8> = sent.iter().flat_map(|b| b[1..].to_vec()).collect();
        let (checksum, body) = joined.split_last().unwrap();
        prop_assert_eq!(*checksum, wire::crc8(body));
        prop_assert_eq!(usize::from(body[0]), colors.len());
        let mut received = body[1..].as_chunks::<3>().0.to_vec();
        if reversed {
            received.reverse();
        }
        prop_assert_eq!(received, colors);
    }
}
