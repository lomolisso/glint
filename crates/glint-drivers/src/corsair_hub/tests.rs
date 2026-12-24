use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use glint_core::Role;
use glint_core::data;
use glint_core::recording::{Kind, Operation, Recording, Transfer};
use glint_core::testing::Fake;
use glint_core::testing::suite::{Fixture, Mark};
use proptest::prelude::*;

use super::*;

const CORE: &str = include_str!("../../../../devices/corsair-commander-core.toml");
const XT: &str = include_str!("../../../../devices/corsair-commander-core-xt.toml");
const CORE_RECORDING: &str = include_str!("../../../../recordings/corsair-commander-core.rec");
const XT_RECORDING: &str = include_str!("../../../../recordings/corsair-commander-core-xt.rec");

// Recorded replies, without the zeros at the end.
const CORE_PORTS: &str = "00 08 00 0f 00 07 02 03 18 00 02 00 08 00 02 00 08 00 02 00 08 00 02 00 08 00 03 00 00 00 03";
const XT_PORTS: &str = "00 08 00 0f 00 07 00 00 00 00 02 00 08 00 02 00 08 00 02 00 08 00 02 00 08 00 02 00 08 00 02 00 08";
const CORE_CHANNELS: &str = "00 08 00 09 00 07 07 07 07 07 07 01 01";
const XT_CHANNELS: &str = "00 08 00 09 00 06 07 07 07 07 07 07";
const CORE_SPEEDS: &str = "00 08 00 06 00 07 d4 06 3d 02 66 02 72 02 8e 02";
const XT_SPEEDS: &str = "00 08 00 06 00 06 89 07 7b 07 3c 07 3d 07 4b 07 55 07";
const CORE_TEMPERATURES: &str = "00 08 00 10 00 02 00 15 01 01";
const XT_TEMPERATURES: &str = "00 08 00 10 00 02 01 00 00 01";

/// Bytes from hex, filled up with zeros.
fn bytes(hex: &str, length: usize) -> Vec<u8> {
    let byte = |word| u8::from_str_radix(word, 16).unwrap();
    let mut bytes: Vec<_> = hex.split_whitespace().map(byte).collect();
    assert!(bytes.len() <= length);
    bytes.resize(length, 0);
    bytes
}

/// A hub that keeps the rules of the protocol: endpoints must be open, and nothing but `02` and a
/// mode change works outside software mode.
struct Model {
    size: usize,
    /// Replies to `READ`. The data type in them says which endpoint they belong to.
    replies: Vec<String>,
    software: bool,
    /// The open endpoint of each handle.
    open: [Option<u8>; 2],
    /// Data of the last read, which the Core XT repeats in every other reply.
    stale: Vec<u8>,
    /// Answer 03 to mode and firmware commands too, outside of software mode.
    strict: bool,
    /// What the hub says about its channels later, one reply per read.
    later: VecDeque<&'static str>,
}

impl Model {
    fn new(size: usize, replies: [&str; 4]) -> Self {
        Self {
            size,
            replies: replies.map(String::from).to_vec(),
            software: false,
            open: [None; 2],
            stale: Vec::new(),
            strict: false,
            later: VecDeque::new(),
        }
    }

    fn core() -> Self {
        let replies = [
            CORE_PORTS,
            CORE_CHANNELS,
            CORE_SPEEDS,
            CORE_TEMPERATURES,
        ];
        Self::new(64, replies)
    }

    fn xt() -> Self {
        Self::new(384, [XT_PORTS, XT_CHANNELS, XT_SPEEDS, XT_TEMPERATURES])
    }

    fn with(mut self, reply: &str) -> Self {
        self.replace(reply);
        self
    }

    /// Replaces the reply with the same data type.
    fn replace(&mut self, reply: &str) {
        let kind = |r: &str| bytes(r, 384)[3];
        let old = self.replies.iter_mut().find(|r| kind(r) == kind(reply));
        *old.unwrap() = reply.into();
    }

    fn read(&self, id: u8) -> Vec<u8> {
        let endpoints = [
            wire::LED_PORTS,
            wire::CHANNELS,
            wire::SPEEDS,
            wire::TEMPERATURES,
        ];
        let endpoint = endpoints.iter().find(|e| e.id == id).unwrap();
        let mut replies = self.replies.iter().map(|r| bytes(r, self.size));
        replies.find(|r| r[3] == endpoint.data_type).unwrap()
    }

    fn answer(&mut self, request: &Transfer) -> Option<Vec<u8>> {
        assert_eq!(request.data.len(), self.size + 1);
        let [0, 8, command @ ..] = request.data.as_slice() else {
            panic!("not a request: {request}");
        };
        let mut ok = true;
        let software = self.software;
        let mut answer = vec![0; self.size];
        if self.size == 384 && !self.stale.is_empty() {
            answer[3..].copy_from_slice(&self.stale);
        }
        match *command {
            [0x02, 0x13, ..] if self.size == 64 => answer = bytes("00 02 00 02 00 13", 64),
            [0x02, 0x13, ..] => answer = bytes("00 02 00 01 04 3e", 384),
            [0x02, 0x57, ..] => answer = bytes("00 02 00 05", self.size),
            [0x02, 0x58, ..] => answer = bytes("00 02 00 68 01", self.size),
            [0x01, 0x03, 0, mode, ..] => self.software = mode == 2,
            [0x05, 0x01, 0x01, ..] => self.open[1] = None,
            [0x0d, handle, id, ..] => self.open[usize::from(handle)] = Some(id),
            [0x08, 0x01, id, ..] => {
                ok = self.open[1] == Some(id);
                answer = self.read(id);
                self.stale = answer[3..].to_vec();
                if id == wire::CHANNELS.id
                    && let Some(next) = self.later.pop_front()
                {
                    self.replace(next);
                }
            }
            [0x06, 0x01, ..] => ok = matches!(self.open[1], Some(0x18 | 0x1e)),
            [0x06 | 0x07, 0x00, ..] => ok = self.open[0] == Some(0x22),
            [0x14, ..] | [0x15, 0x01, ..] => {}
            _ => panic!("unknown request: {request}"),
        }
        // What a hub answers to these after a silence was never recorded, so both are tested.
        let always = matches!(command[0], 0x01 | 0x02) && !self.strict;
        answer[1] = command[0];
        answer[2] = if ok && (software || always) { 0 } else { 3 };
        Some(answer)
    }

    fn fake(mut self) -> Fake {
        Fake::model(move |request| self.answer(request))
    }
}

/// Cases for the shared suite.
pub fn fixtures() -> Vec<Fixture> {
    vec![
        Fixture {
            file: CORE,
            device: || Model::core().fake(),
            mark,
            store: None,
        },
        Fixture {
            file: XT,
            device: || Model::xt().fake(),
            mark,
            store: None,
        },
    ]
}

fn mark(transfer: &Transfer) -> Option<Mark> {
    let [0, 8, command @ ..] = transfer.data.as_slice() else {
        return None;
    };
    if transfer.kind != Kind::Out {
        return None;
    }
    match *command {
        [0x01, 0x03, 0, 2, ..] => Some(Mark::SoftwareMode),
        [0x01, 0x03, 0, 1, ..] => Some(Mark::Release),
        [0x06, 0x01, _, _, 0, 0, 0x07, 0, count, ref records @ ..] => {
            let records = &records.as_chunks::<4>().0[..count.into()];
            let duty = |r: &[u8; 4]| {
                assert_eq!((r[1], r[3]), (0, 0), "speeds must be in percent");
                (r[0], r[2])
            };
            Some(Mark::Duties(records.iter().map(duty).collect()))
        }
        [0x06, 0x01, _, _, 0, 0, 0x0d, 0, ..]
        | [0x06 | 0x07, 0x00, ..]
        | [0x14 | 0x15, ..]
        | [0x05, 0x01, 0x01, 0x22, 0, ..]
        | [0x0d, 0x00, 0x22, 0, ..] => Some(Mark::Lighting),
        [0x02, 0x13 | 0x57 | 0x58, ..]
        | [0x05, 0x01, 0x01, 0x17..=0x21, 0, ..]
        | [0x0d | 0x08, 0x01, 0x17..=0x21, 0, ..] => None,
        // Endpoints 60 6d, 61 6d and 62 6d change what the hub stores. So may anything unknown.
        _ => Some(Mark::Persistent),
    }
}

fn hub(file: &str, fake: &Fake) -> Hub {
    Hub::new(Box::new(fake.clone()), data::params(file).unwrap())
}

/// A hub after `init`.
fn started(file: &str, fake: &Fake) -> (Hub, Info) {
    let mut hub = hub(file, fake);
    let info = hub.init().unwrap();
    (hub, info)
}

/// Duties made the same way as in a session, with a fan on every port that has to be asked about.
fn duties(file: &str, requested: &[(u8, u8)]) -> Vec<Duty> {
    let catalog = crate::catalog().unwrap();
    let entry = catalog.entries().iter().find(|e| e.text == file).unwrap();
    let ids: Vec<_> = requested.iter().map(|(id, _)| *id).collect();
    let roles = ids.iter().map(|id| (*id, Role::Fan)).collect();
    let channels = data::channels(&entry.info.cooling, &ids, &roles);
    let requests = channels.iter().zip(requested);
    requests.map(|(c, (_, p))| c.duty((*p).into())).collect()
}

fn written(fake: &Fake) -> Vec<Vec<u8>> {
    let log = fake.log().into_iter().filter(|t| t.kind == Kind::Out);
    log.map(|t| t.data).collect()
}

/// Compares packets with the bytes in the notes.
fn assert_packets(fake: &Fake, expected: &[&str]) {
    let sent = written(fake);
    assert_eq!(sent.len(), expected.len());
    for (sent, expected) in sent.iter().zip(expected) {
        assert_eq!(*sent, bytes(expected, sent.len()), "{expected}");
    }
}

/// A fake that accepts every request.
fn accepts_all(size: usize) -> Fake {
    Fake::model(move |t| {
        let mut reply = vec![0; size];
        reply[1] = t.data[2];
        Some(reply)
    })
}

mod vectors {
    use super::*;

    fn packet(size: usize, command: &[u8], data: &[u8]) -> Vec<u8> {
        wire::packet(size, command, data).unwrap()
    }

    #[test]
    fn simple_requests() {
        for size in [64, 384] {
            for (command, data, expected) in [
                (wire::FIRMWARE, &[][..], "00 08 02 13"),
                (wire::SOFTWARE_MODE, &[], "00 08 01 03 00 02"),
                (wire::HARDWARE_MODE, &[], "00 08 01 03 00 01"),
                (wire::START_LED_PORT, &[3, 1], "00 08 14 03 01"),
                (wire::RESTART_LED_PORTS, &[], "00 08 15 01"),
            ] {
                assert_eq!(packet(size, command, data), bytes(expected, size + 1));
            }
        }
    }

    #[test]
    fn transactions() {
        let fake = Model::xt().fake();
        let (mut hub, _) = started(XT, &fake);
        let before = written(&fake).len();
        hub.temperatures().unwrap();
        hub.open_colors().unwrap();
        let expected = [
            "00 08 05 01 01 21",
            "00 08 0d 01 21",
            "00 08 08 01 21",
            "00 08 05 01 01 21",
            "00 08 05 01 01 22",
            "00 08 0d 00 22",
        ];
        let sent = &written(&fake)[before..];
        assert_eq!(sent, expected.map(|e| bytes(e, 385)));
    }

    #[test]
    fn speeds() {
        let all = |count: u8| (0..count).map(|id| (id, 50)).collect::<Vec<_>>();
        for (file, size, requested, expected) in [
            (
                CORE,
                64,
                all(5),
                "00 08 06 01 17 00 00 00 07 00 05 00 00 32 00 01 00 32 00 02 00 32 00 03 00 32 00 04 00 32",
            ),
            (
                XT,
                384,
                all(6),
                "00 08 06 01 1b 00 00 00 07 00 06 00 00 32 00 01 00 32 00 02 00 32 00 03 00 32 00 04 00 32 00 05 00 32",
            ),
            (
                XT,
                384,
                vec![(2, 75)],
                "00 08 06 01 07 00 00 00 07 00 01 02 00 4b",
            ),
            (
                CORE,
                64,
                vec![(0, 70)],
                "00 08 06 01 07 00 00 00 07 00 01 00 00 46",
            ),
        ] {
            let fake = accepts_all(size);
            let mut requested = duties(file, &requested);
            requested.reverse();
            hub(file, &fake).set_duties(&requested).unwrap();
            let (close, open) = ("00 08 05 01 01 18", "00 08 0d 01 18");
            assert_packets(&fake, &[close, open, expected, close]);
        }
    }

    #[test]
    fn led_port_types() {
        let fan = Some(8);
        for (file, size, ports, expected) in [
            (
                CORE,
                64,
                [Some(24), fan, fan, fan, fan, None, None],
                "00 08 06 01 0f 00 00 00 0d 00 07 01 08 01 05 01 05 01 05 01 05",
            ),
            (
                XT,
                384,
                [None, fan, fan, fan, fan, fan, fan],
                "00 08 06 01 10 00 00 00 0d 00 07 00 01 05 01 05 01 05 01 05 01 05 01 05",
            ),
            (
                CORE,
                64,
                [Some(24), fan, Some(34), Some(10), None, None, None],
                "00 08 06 01 0e 00 00 00 0d 00 07 01 08 01 05 01 06 01 01",
            ),
        ] {
            let fake = accepts_all(size);
            hub(file, &fake).set_led_port_types(&ports).unwrap();
            assert_eq!(written(&fake)[2], bytes(expected, size + 1));
        }
    }

    /// glint does not set up the external header. Only the encoding is checked.
    #[test]
    fn external_header() {
        let fan = &[5][..];
        let ports = wire::led_port_types(&[&[4, 4], fan, fan, fan, &[], &[], &[]]);
        assert_eq!(
            packet(384, wire::WRITE, &wire::frame(0x0d, &ports)),
            bytes(
                "00 08 06 01 0f 00 00 00 0d 00 07 02 04 04 01 05 01 05 01 05",
                385
            )
        );
        let mut kit = vec![7, 26];
        kit.resize(15, 0);
        assert_eq!(
            packet(384, wire::WRITE, &wire::frame(0x0c, &kit)),
            bytes("00 08 06 01 11 00 00 00 0c 00 07 1a", 385)
        );
    }

    fn colors(file: &str, size: usize, leds: &[Rgb]) -> Fake {
        let fake = accepts_all(size);
        let mut hub = hub(file, &fake);
        hub.leds = leds.len();
        hub.set_leds(leds).unwrap();
        fake
    }

    fn ramp(leds: u8) -> Vec<Rgb> {
        let led = |i: u8| Rgb::new(0x10 + i, 0x40 + i, 0x80_u8.wrapping_add(i));
        (0..leds).map(led).collect()
    }

    #[test]
    fn color_frames() {
        let two = [Rgb::new(255, 0, 0), Rgb::new(0, 255, 0)];
        let expected = "00 08 06 00 08 00 00 00 12 00 ff 00 00 00 ff 00";
        assert_packets(&colors(CORE, 64, &two), &[expected]);
        assert_packets(&colors(XT, 384, &two), &[expected]);
        assert_packets(
            &colors(CORE, 64, &ramp(24)),
            &[
                "00 08 06 00 4a 00 00 00 12 00 10 40 80 11 41 81 12 42 82 13 43 83 14 44 84 15 45 85 16 46 86 17 \
                 47 87 18 48 88 19 49 89 1a 4a 8a 1b 4b 8b 1c 4c 8c 1d 4d 8d 1e 4e 8e 1f 4f 8f 20 50 90 21 51 91 22",
                "00 08 07 00 52 92 23 53 93 24 54 94 25 55 95 26 56 96 27 57 97",
            ],
        );
    }

    #[test]
    fn color_frames_at_the_packet_edge() {
        let packets = |file, size, leds| written(&colors(file, size, &ramp(leds)));
        assert_eq!(packets(CORE, 64, 18).len(), 1);
        assert_eq!(packets(XT, 384, 125).len(), 1);
        let core = packets(CORE, 64, 19);
        assert_eq!(core[1..], [bytes("00 08 07 00 52 92", 65)]);
        let xt = packets(XT, 384, 126);
        assert_eq!(xt[1..], [bytes("00 08 07 00 8d bd fd", 385)]);
        let machine = packets(CORE, 64, 56);
        assert_eq!(machine.len(), 3);
        assert_eq!(machine[0][4..6], [0xaa, 0]);
    }

    #[test]
    fn replies() {
        let reply = |hex| bytes(hex, 64);
        let firmware = |hex| wire::firmware(&reply(hex)).unwrap();
        assert_eq!(firmware("00 02 00 02 00 13"), "2.0.19");
        assert_eq!(firmware("00 02 00 01 04 3e"), "1.4.62");
        assert_eq!(wire::pump_version(&reply("00 02 00 05")), Some(5));
        assert_eq!(wire::radiator_size(&reply("00 02 00 68 01")), Some(360));

        let fan = Some(8);
        assert_eq!(
            wire::led_ports(&reply(CORE_PORTS)).unwrap(),
            [Some(24), fan, fan, fan, fan, None, None]
        );
        assert_eq!(
            wire::led_ports(&reply(XT_PORTS)).unwrap(),
            [None, fan, fan, fan, fan, fan, fan]
        );
        assert_eq!(
            wire::connected(&wire::channels(&reply(CORE_CHANNELS)).unwrap()),
            [0, 1, 2, 3, 4]
        );
        assert_eq!(
            wire::speeds(&reply(CORE_SPEEDS)).unwrap(),
            [1748, 573, 614, 626, 654, 0, 0]
        );
        assert_eq!(
            wire::speeds(&reply(XT_SPEEDS)).unwrap(),
            [1929, 1915, 1852, 1853, 1867, 1877]
        );
        assert_eq!(
            wire::temperatures(&reply(CORE_TEMPERATURES)).unwrap(),
            [Some(27.7), None]
        );
        assert_eq!(
            wire::temperatures(&reply(XT_TEMPERATURES)).unwrap(),
            [None, None]
        );
        // The end of a transaction with stale data.
        let stale = reply("00 05 00 0f 00 07 00 00 00 00 02 00 08");
        assert!(wire::accepted(&stale, wire::CLOSE));
        assert!(!wire::accepted(&stale, wire::READ));
    }
}

mod recorded {
    use std::collections::BTreeSet;

    use super::*;

    /// Data of all color packets in a row, without the frame header.
    fn colors(operation: &Operation) -> Vec<Rgb> {
        let packets = operation.transfers().filter(|t| t.kind == Kind::Out);
        let data: Vec<u8> = packets.flat_map(|t| t.data[4..].to_vec()).collect();
        let length = usize::from(u16::from_le_bytes([data[0], data[1]])) + 4;
        let leds = data[6..length].as_chunks::<3>().0;
        leds.iter().map(|[r, g, b]| Rgb::new(*r, *g, *b)).collect()
    }

    fn solid(leds: &[Rgb]) -> Option<(u8, u8, u8)> {
        let first = leds[0];
        let same = leds.iter().all(|led| *led == first);
        same.then_some((first.r, first.g, first.b))
    }

    /// Repeats one operation. Any byte that differs panics.
    fn replay(file: &str, recorded: &Operation) {
        let mut operation = recorded.clone();
        let core = file == CORE;
        if operation.name == "release" {
            // OpenLinkHub does not wait for this reply. glint does.
            let reply = Transfer::new(Kind::In, bytes("00 01", if core { 64 } else { 384 }));
            operation.transfers.push((0.0, reply));
        }
        let fake = Fake::replay(&operation);
        let mut hub = hub(file, &fake);
        let fan = Some(8);
        match operation.name.as_str() {
            "firmware" => {
                let firmware = hub.query("", wire::FIRMWARE, wire::firmware);
                assert_eq!(firmware.unwrap(), if core { "2.0.19" } else { "1.4.62" });
            }
            "software-mode" => drop(hub.request("", wire::SOFTWARE_MODE, &[]).unwrap()),
            "start-led-ports" => {
                hub.start_led_ports().unwrap();
                assert_eq!(fake.pauses(), [Duration::from_millis(500)]);
            }
            "restart-led-ports" => drop(hub.request("", wire::RESTART_LED_PORTS, &[]).unwrap()),
            "pump-version" => {
                let version = hub.query("", wire::PUMP_VERSION, wire::pump_version);
                assert_eq!(version, Ok(5));
            }
            "radiator-size" => {
                let size = hub.query("", wire::RADIATOR_SIZE, wire::radiator_size);
                assert_eq!(size, Ok(360));
            }
            "read-led-ports" => {
                let (first, last) = if core { (Some(24), None) } else { (None, fan) };
                let ports = hub.read(wire::LED_PORTS, wire::led_ports).unwrap();
                assert_eq!(ports, [first, fan, fan, fan, fan, last, last]);
            }
            "read-channels" => {
                let status = hub.read(wire::CHANNELS, wire::channels).unwrap();
                let channels = wire::connected(&status);
                assert_eq!(channels, (0..if core { 5 } else { 6 }).collect::<Vec<_>>());
            }
            "read-speeds" => {
                hub.channels = (0..if core { 5 } else { 6 }).collect();
                let speeds = hub.speeds().unwrap();
                assert_eq!(speeds.len(), hub.channels.len());
                assert!(speeds.iter().all(|s| (500..3000).contains(&s.rpm)));
            }
            "read-temperatures" => {
                hub.sensors = if core { vec![hub.sensor(0)] } else { vec![] };
                for reading in hub.temperatures().unwrap() {
                    let coolant = reading.value.unwrap().get();
                    assert!((27.0..29.0).contains(&coolant), "{coolant}");
                }
            }
            "open-colors" => hub.open_colors().unwrap(),
            "led-port-types" => {
                let (first, last) = if core { (Some(24), None) } else { (None, fan) };
                let ports = [first, fan, fan, fan, fan, last, last];
                let zones = hub.set_led_port_types(&ports).unwrap();
                let leds: usize = zones.iter().map(|z| z.leds).sum();
                assert_eq!(leds, if core { 56 } else { 48 });
            }
            "set-speed" => {
                let write = operation.transfers().nth(4).unwrap();
                let Some(Mark::Duties(recorded)) = mark(write) else {
                    panic!("not a speed: {write}");
                };
                hub.set_duties(&duties(file, &recorded)).unwrap();
            }
            "color-frame" => {
                let leds = colors(&operation);
                hub.leds = leds.len();
                hub.set_leds(&leds).unwrap();
            }
            "release" => hub.release(None).unwrap(),
            other => panic!("no test for `{other}`"),
        }
        fake.finish();
    }

    fn replay_all(file: &str, recording: &str) {
        let recording: Recording = recording.parse().unwrap();
        for operation in &recording.operations {
            replay(file, operation);
        }
        // The colors that were asked for, so the packets do not only agree with themselves.
        let frames = recording.named("color-frame").map(colors);
        let seen: BTreeSet<_> = frames.filter_map(|leds| solid(&leds)).collect();
        let asked = [(0, 0, 0), (255, 0, 0), (0, 255, 0), (0, 0, 255), (1, 2, 3)];
        assert!(asked.iter().all(|color| seen.contains(color)), "{seen:?}");
    }

    #[test]
    fn commander_core() {
        replay_all(CORE, CORE_RECORDING);
    }

    #[test]
    fn commander_core_xt() {
        replay_all(XT, XT_RECORDING);
    }
}

mod behavior {
    use super::*;

    #[test]
    fn init_reports_this_hardware() {
        let (mut core, info) = started(CORE, &Model::core().fake());
        let zones: Vec<_> = info.zones.iter().map(|z| (&*z.name, z.leds)).collect();
        assert_eq!(
            zones,
            [
                ("pump", 24),
                ("port 1", 8),
                ("port 2", 8),
                ("port 3", 8),
                ("port 4", 8)
            ]
        );
        assert_eq!(info.firmware.as_deref(), Some("2.0.19"));
        assert_eq!(info.cooling, [0, 1, 2, 3, 4]);
        let sensors: Vec<_> = info.sensors.iter().map(|s| (&*s.name, s.kind)).collect();
        assert_eq!(sensors, [("coolant", TempKind::Coolant)]);
        let coolant = core.temperatures().unwrap()[0].value;
        assert_eq!(coolant.unwrap().get(), 27.7);
        let pump = core.speeds().unwrap()[0];
        assert_eq!((pump.channel, pump.rpm), (0, 1748));

        let (_, info) = started(XT, &Model::xt().fake());
        let leds: usize = info.zones.iter().map(|z| z.leds).sum();
        assert_eq!((info.zones.len(), leds), (6, 48));
        assert_eq!(info.cooling, [0, 1, 2, 3, 4, 5]);
        assert_eq!(info.sensors, []);
    }

    #[test]
    fn the_first_speed_does_not_wait_for_the_lights() {
        let fake = Model::core().fake();
        started(CORE, &fake);
        let sent = written(&fake);
        let position = |start: &[u8]| sent.iter().position(|p| p[2..].starts_with(start));
        // Firmware, software mode, four packets to find the channels, two to open the speeds.
        assert_eq!(position(&[0x01, 0x03, 0, 2]), Some(1));
        assert_eq!(position(&[0x06, 0x01]), Some(8));
        assert_eq!(position(&[0x14]), Some(10));
    }

    #[test]
    fn port_types_are_written_once_per_init() {
        let fake = Model::xt().fake();
        let (mut hub, info) = started(XT, &fake);
        let leds: usize = info.zones.iter().map(|z| z.leds).sum();
        hub.set_leds(&vec![Rgb::BLACK; leds]).unwrap();
        hub.keepalive().unwrap();
        let types = |p: &&Vec<u8>| p[2..4] == [0x06, 0x01] && p[8] == 0x0d;
        assert_eq!(written(&fake).iter().filter(types).count(), 1);
    }

    /// An unknown device, a pump on a fan port of the XT and a device on its external header.
    #[test]
    fn unknown_led_devices_stay_dark() {
        let ports = "00 08 00 0f 00 07 02 00 08 00 02 00 09 00 02 00 18 00 02 00 08";
        let (_, info) = started(XT, &Model::xt().with(ports).fake());
        let zones: Vec<_> = info.zones.iter().map(|z| (&*z.name, z.leds)).collect();
        assert_eq!(zones, [("port 3", 8)]);
    }

    /// Only status 01 means empty. Anything else gets its speed from glint.
    #[test]
    fn unclear_channels_are_driven() {
        let channels = "00 08 00 09 00 06 07 02 01 00 55 01";
        let (mut hub, info) = started(XT, &Model::xt().with(channels).fake());
        assert_eq!(info.cooling, [0, 1, 3, 4]);
        assert_eq!(hub.found(), Ok(None));
    }

    /// Recorded at the end of a sleep: the Core looked for its fans for more than 3 s.
    #[test]
    fn empty_channels_are_dropped_once_the_hub_knows() {
        let searching = "00 08 00 09 00 07 07 04 04 04 04 04 04";
        let mut model = Model::core().with(searching);
        model.later = [searching, CORE_CHANNELS].into();
        let (mut hub, info) = started(CORE, &model.fake());
        assert_eq!(info.cooling, [0, 1, 2, 3, 4, 5, 6]);
        assert_eq!(hub.found(), Ok(None));
        assert_eq!(hub.found(), Ok(Some(vec![0, 1, 2, 3, 4])));
        assert_eq!(hub.found(), Ok(None), "only once");
    }

    #[test]
    fn a_channel_that_turned_is_never_dropped() {
        let mut model = Model::core().with("00 08 00 09 00 07 07 07 07 07 07 01 04");
        model.later = ["00 08 00 09 00 07 01 07 07 07 07 01 01"].into();
        let (mut hub, _) = started(CORE, &model.fake());
        assert_eq!(hub.found(), Ok(Some(vec![0, 1, 2, 3, 4])));
    }

    #[test]
    fn a_channel_found_late_starts_at_full_speed() {
        let mut model = Model::core().with("00 08 00 09 00 07 07 01 04 04 04 04 04");
        model.later = [CORE_CHANNELS].into();
        let fake = model.fake();
        let (mut hub, _) = started(CORE, &fake);
        assert_eq!(hub.found(), Ok(Some(vec![0, 1, 2, 3, 4])));
        let speeds = |p: &&Vec<u8>| p[2..4] == [0x06, 0x01] && p[8] == wire::DUTIES.data_type;
        let sent = written(&fake);
        let last = sent.iter().rfind(speeds).unwrap();
        assert_eq!(last[10..15], [1, 1, 0, 100, 0]);
    }

    #[test]
    fn a_stopped_pump_reads_zero() {
        let speeds = "00 08 00 06 00 07 00 00 3d 02";
        let (mut hub, _) = started(CORE, &Model::core().with(speeds).fake());
        let speeds = hub.speeds().unwrap();
        assert_eq!((speeds[0].channel, speeds[0].rpm), (0, 0));
    }

    #[test]
    fn a_lost_or_implausible_sensor_is_an_error() {
        // Absent with an old value in it, 0 C, 150 C, and -1 C.
        for record in ["01 15 01", "00 00 00", "00 dc 05", "00 f6 ff"] {
            let (mut hub, _) = started(CORE, &Model::core().fake());
            let reply = format!("00 08 00 10 00 02 {record} 01");
            let mut model = Model::core().with(&reply);
            model.software = true;
            hub.io = Box::new(model.fake());
            let readings = hub.temperatures().unwrap();
            assert_eq!(readings.len(), 1);
            assert!(readings[0].value.is_err(), "{record}");
        }
    }

    fn status(result: Result<()>) -> u8 {
        match result {
            Err(DeviceError::BadReply { got, .. }) => got[2],
            other => panic!("expected a bad reply, got {other:?}"),
        }
    }

    /// Status 03: the hub went back to its own speeds after a silence.
    #[test]
    fn nothing_works_after_the_hub_left_software_mode() {
        let models = [(CORE, Model::core as fn() -> Model), (XT, Model::xt)];
        let cases = models.iter().flat_map(|m| [(m.0, m.1(), false), (m.0, m.1(), true)]);
        for (file, mut model, strict) in cases {
            model.strict = strict;
            let left = Arc::new(AtomicBool::new(false));
            let switch = left.clone();
            let fake = Fake::model(move |request| {
                if switch.swap(false, Ordering::Relaxed) {
                    model.software = false;
                }
                model.answer(request)
            });
            let (mut hub, info) = started(file, &fake);
            left.store(true, Ordering::Relaxed);
            let leds: usize = info.zones.iter().map(|z| z.leds).sum();
            assert_eq!(status(hub.keepalive()), 3);
            assert_eq!(status(hub.speeds().map(drop)), 3);
            assert_eq!(status(hub.temperatures().map(drop)), 3);
            assert_eq!(status(hub.set_leds(&vec![Rgb::BLACK; leds])), 3);
            assert_eq!(status(hub.set_duties(&[Duty::full(1)])), 3);
            hub.release(None).unwrap();
            hub.init().unwrap();
            hub.set_duties(&[Duty::full(1)]).unwrap();
        }
    }

    /// Answers a mode change only after `delay`.
    struct Slow {
        fake: Fake,
        delay: Duration,
        mode: bool,
    }

    impl HidIo for Slow {
        fn write(&mut self, report: &[u8]) -> std::result::Result<(), TransportError> {
            self.mode = report[2..4] == [0x01, 0x03];
            HidIo::write(&mut self.fake, report)
        }
        fn read(
            &mut self,
            buf: &mut [u8],
            timeout: Duration,
        ) -> std::result::Result<usize, TransportError> {
            if self.mode && timeout < self.delay {
                return Err(TransportError::Timeout);
            }
            HidIo::read(&mut self.fake, buf, timeout)
        }
        fn set_feature(&mut self, _: &[u8]) -> std::result::Result<(), TransportError> {
            unreachable!()
        }
        fn get_feature(&mut self, _: &mut [u8]) -> std::result::Result<usize, TransportError> {
            unreachable!()
        }
        fn drain(&mut self) -> std::result::Result<(), TransportError> {
            self.fake.drain()
        }
        fn pause(&mut self, time: Duration) {
            HidIo::pause(&mut self.fake, time);
        }
    }

    #[test]
    fn a_slow_mode_change_is_waited_for() {
        let fake = Model::core().fake();
        let slow = Slow {
            fake: fake.clone(),
            delay: Duration::from_millis(1500),
            mode: false,
        };
        let mut hub = Hub::new(Box::new(slow), data::params(CORE).unwrap());
        hub.init().unwrap();
        hub.release(None).unwrap();
        let last = written(&fake).pop().unwrap();
        assert_eq!(last, bytes("00 08 01 03 00 01", 65));
    }

    /// Refuses the first `busy` requests to start an LED port, with status 01 as a real hub did.
    fn busy(mut busy: usize) -> Fake {
        let mut model = Model::core();
        Fake::model(move |request| {
            let mut answer = model.answer(request)?;
            if request.data[2] == 0x14 && busy > 0 {
                busy -= 1;
                answer[2] = 1;
            }
            Some(answer)
        })
    }

    #[test]
    fn a_busy_hub_is_asked_again_to_start_its_led_ports() {
        let fake = busy(5);
        let (_, info) = started(CORE, &fake);
        assert!(!info.zones.is_empty());
        let ports = |p: &&Vec<u8>| p[2] == 0x14;
        assert_eq!(written(&fake).iter().filter(ports).count(), 7 + 5);
        // The pump got its speed before.
        let sent = written(&fake);
        let first = |start: &[u8]| sent.iter().position(|p| p[2..].starts_with(start));
        assert!(first(&[0x06, 0x01]) < first(&[0x14]));
    }

    #[test]
    fn a_hub_that_stays_busy_is_an_error() {
        let fake = busy(usize::MAX);
        assert_eq!(status(hub(CORE, &fake).init().map(drop)), 1);
        let waited: Duration = fake.pauses().iter().sum();
        assert!(waited < Duration::from_secs(4), "{waited:?}");
    }

    #[test]
    fn a_wrong_echo_is_refused() {
        let fake = Fake::model(|_| Some(bytes("00 05", 64)));
        let error = hub(CORE, &fake).release(None).unwrap_err();
        assert!(matches!(error, DeviceError::BadReply { .. }), "{error}");
    }

    #[test]
    fn a_speed_write_is_tried_three_times() {
        let fake = Fake::model(|_| None);
        let error = hub(CORE, &fake).set_duties(&[Duty::full(0)]).unwrap_err();
        assert_eq!(error, TransportError::Timeout.into());
        assert_packets(&fake, &["00 08 05 01 01 18"; 3]);
        assert_eq!(fake.pauses(), [RETRY_PAUSE; 2]);
    }

    #[test]
    fn one_failure_does_not_lose_a_speed() {
        for call in 0..8 {
            let fake = accepts_all(64).fail_at(call);
            hub(CORE, &fake).set_duties(&[Duty::full(0)]).unwrap();
            let last = written(&fake).into_iter().rev().nth(1).unwrap();
            assert_eq!(last, bytes("00 08 06 01 07 00 00 00 07 00 01 00 00 64", 65));
            assert_eq!(fake.pauses(), [RETRY_PAUSE]);
        }
    }

    #[test]
    fn an_unplugged_hub_is_not_retried() {
        let fake = accepts_all(64);
        fake.unplug();
        let error = hub(CORE, &fake).set_duties(&[Duty::full(0)]).unwrap_err();
        assert_eq!(error, TransportError::Gone.into());
        assert_eq!(fake.calls(), 1);
    }
}

proptest! {
    #[test]
    fn chunks_join_back_to_the_frame(colors: Vec<(u8, u8, u8)>, xt: bool) {
        prop_assume!(!colors.is_empty());
        let (file, size) = if xt { (XT, 384) } else { (CORE, 64) };
        let leds: Vec<_> = colors.iter().map(|(r, g, b)| Rgb::new(*r, *g, *b)).collect();
        let fake = accepts_all(size);
        let mut hub = hub(file, &fake);
        hub.leds = leds.len();
        hub.set_leds(&leds).unwrap();

        let packets = written(&fake);
        for (index, packet) in packets.iter().enumerate() {
            let command = if index == 0 { 6 } else { 7 };
            prop_assert_eq!(&packet[..4], [0, 8, command, 0]);
        }
        let length = leds.len() * 3 + 2;
        let mut expected = vec![length as u8, (length >> 8) as u8, 0, 0, 0x12, 0];
        expected.extend(leds.iter().flat_map(|c| [c.r, c.g, c.b]));
        let joined: Vec<u8> = packets.iter().flat_map(|p| p[4..].to_vec()).collect();
        prop_assert_eq!(packets.len(), expected.len().div_ceil(size - 3));
        prop_assert_eq!(&joined[..expected.len()], expected.as_slice());
        prop_assert!(joined[expected.len()..].iter().all(|b| *b == 0));
    }

    #[test]
    fn parsers_survive_any_bytes(
        mut reply in proptest::collection::vec(any::<u8>(), 0..400), count: u8, right_type: bool,
    ) {
        type Parser = fn(&[u8]) -> bool;
        let parsers: [(u8, Parser); 7] = [
            (0x0f, |r| wire::led_ports(r).is_some()),
            (0x09, |r| wire::channels(r).is_some()),
            (0x06, |r| wire::speeds(r).is_some()),
            (0x10, |r| wire::temperatures(r).is_some()),
            (0, |r| wire::firmware(r).is_some()),
            (0, |r| wire::pump_version(r).is_some()),
            (0, |r| wire::radiator_size(r).is_some()),
        ];
        wire::accepted(&reply, wire::READ);
        for (data_type, parse) in parsers {
            if right_type && let Some(header) = reply.get_mut(3..6) {
                header.copy_from_slice(&[data_type, 0, count]);
            }
            parse(&reply);
        }
    }
}

#[test]
fn a_count_beyond_the_reply_is_refused() {
    let mut reply = bytes("00 08 00 09 00 ff", 384);
    assert_eq!(wire::channels(&reply).unwrap().len(), 255);
    reply.truncate(260);
    assert_eq!(wire::channels(&reply), None);
    // Data of another endpoint.
    assert_eq!(wire::channels(&bytes(CORE_SPEEDS, 64)), None);
}
