use std::collections::BTreeMap;

use glint_core::bus::Found;
use glint_core::data::Params as _;
use glint_core::device::Values;
use glint_core::recording::{Kind, Operation, Recording, Transfer, unhex};
use glint_core::testing::Fake;
use glint_core::testing::suite::{Fixture, Mark};
use glint_core::{Device, DeviceError, Rgb, TransportError, keys};
use proptest::prelude::*;

use super::action::{self, Action};
use super::memory::is_valid;
use super::wire::{self, Answer, DpiRange, Geometry};
use super::{Params, light, open};

const FILE: &str = include_str!("../../../../devices/logitech-g502-hero.toml");
const RECORDING: &str = include_str!("../../../../recordings/logitech-g502-hero.rec");

/// Sectors that G HUB 2026.8 wrote, without the ff at the end of the last one.
const DIRECTORY: &str = "0001010000020100000301000004010000050100ffff0000";
const PROFILE_1: &str = "
    0102 00 9001 5802 2003 e803 0000 ffffffff00ffffff ffffffffffffffffffffff
    80010001 80010002 80010004 80010008 80010010 90000000 90000000 90000000
    900a0000 90020000 90010000 ffffffff ffffffff ffffffff ffffffff ffffffff
    00060000 00060002 00060004 00060006 00060008 0006000a 0006000c 0006000e
    00060010 00060012 00060014 ffffffff ffffffff ffffffff ffffffff ffffffff
    500052004f00460049004c0045005f004e0041004d0045005f00440045004600410055004c005400
    0000000000000000
    01ff000000000000000000 01ff000400000000000000
    ffffffffffffffffffffffffffffffffffffffffffffffff 24ed";
const PROFILE_2: &str = "
    0103 00 b004 6009 800c 0019 0000 ffffffff00ffffff ffffffffffffffffffffff
    80010001 80010002 80010004 80010008 80010010 90070000 900b0000 80020807
    900a0000 80020027 00060016 ffffffff ffffffff ffffffff ffffffff ffffffff
    80010001 80010002 80010004 80010008 80010010 90070000 900b0000 80020807
    900a0000 80020027 00060044 ffffffff ffffffff ffffffff ffffffff ffffffff
    500052004f00460049004c0045005f004e0041004d0045005f00440045004600410055004c005400
    0000000000000000
    0300000000001f40640000 0a00ffff13880064000000
    ffffffffffffffffffffffffffffffffffffffffffff00ff 0bfb";
/// Profile 1 of the mouse before anything was stored.
const FACTORY: &str = "
    0101 00 b004 6009 800c 0019 0000 ffffffff00ffffff ffffffffffffffffffffff
    80010001 80010002 80010004 80010008 80010010 9007ffff 9004ffff 9003ffff
    900affff 9002ffff 9001ffff ffffffff ffffffff ffffffff ffffffff ffffffff
    ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff
    ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff
    ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff
    ffffffffffffffffffffffffffffffff
    0300000000001f40000000 0300000000001f40000000
    ffffffffffffffffffffffffffffffffffffffffffffffff ffff";
/// The recorded macro: a, Shift+b, c. Each step takes 50 ms.
const MACRO: &str = "
    430004 400032 440004 400032 4302e1 400032 430005 400032 440005 400032 4402e1 400032
    430006 400032 440006 ff";
const MACRO_TEXT: &str =
    "macro +a 50ms -a 50ms +shift 50ms +b 50ms -b 50ms -shift 50ms +c 50ms -c";

const PAGES: [u16; 8] = [
    0x0000, 0x0001, 0x8070, 0x0003, 0x0005, 0x1300, 0x2201, 0x8100,
];

fn bytes(hex: &str) -> Vec<u8> {
    unhex(&hex.split_whitespace().collect::<String>()).unwrap()
}

fn sectors() -> BTreeMap<u16, Vec<u8>> {
    let mut directory = bytes(DIRECTORY);
    directory.resize(254, 0xff);
    directory.extend([0x5d, 0x20]);
    let mut macros = vec![0xff; 22];
    macros.extend(bytes(MACRO));
    macros.extend(bytes(MACRO));
    macros.resize(254, 0xff);
    macros.extend([0x36, 0x59]);
    BTreeMap::from([
        (0, directory),
        (1, bytes(PROFILE_1)),
        (2, bytes(PROFILE_2)),
        (6, macros),
        // Copies of all profiles, without checksums.
        (0x101, bytes(FACTORY)),
        (0x102, bytes(FACTORY)),
        (0x103, bytes(FACTORY)),
        (0x104, bytes(FACTORY)),
        (0x105, bytes(FACTORY)),
    ])
}

struct Model {
    sectors: BTreeMap<u16, Vec<u8>>,
    /// Sector, offset and what is left.
    writing: Option<(u16, usize)>,
    dpi: [u8; 2],
    startup: u8,
}

impl Model {
    fn new() -> Self {
        Self {
            sectors: sectors(),
            writing: None,
            dpi: 800_u16.to_be_bytes(),
            startup: 1,
        }
    }

    fn answer(&mut self, page: u16, function: u8, p: &[u8]) -> Option<Vec<u8>> {
        let word = |at: usize| u16::from_be_bytes([p[at], p[at + 1]]);
        Some(match (page, function) {
            (0x0000, 0) => {
                let index = PAGES.iter().position(|page| *page == word(0));
                vec![u8::try_from(index.unwrap_or(0)).unwrap(), 0, 0]
            }
            (0x0003, 1) => bytes("005531202703001001c08b"),
            (0x2201, 1) => bytes("000064e0326400"),
            (0x2201, 2) => vec![0, self.dpi[0], self.dpi[1], 3, 0xe8],
            (0x2201, 3) => {
                self.dpi = [p[1], p[2]];
                p.to_vec()
            }
            (0x8070, 0) => vec![2, 0, 3],
            (0x8070, 1) => vec![p[0], 0, p[0] + 1, 4],
            (0x8070, 2) => {
                let effect = [0, 1, 0x0a, 3][usize::from(p[1])];
                vec![p[0], p[1], 0, effect]
            }
            (0x8070, 3 | 8) => p.to_vec(),
            (0x8070, 4) => vec![0, 1, self.startup],
            (0x8070, 5) => {
                self.startup = p[2];
                p.to_vec()
            }
            (0x8100, 0) => bytes("01020105050b1001000a01"),
            (0x8100, 4) => vec![0, 1],
            (0x8100, 5) => {
                let empty = vec![0; 256];
                let sector = self.sectors.get(&word(0)).unwrap_or(&empty);
                sector[usize::from(word(2))..][..16].to_vec()
            }
            (0x8100, 6) => {
                assert_eq!((word(2), word(4)), (0, 256));
                assert!((0..16).contains(&word(0)), "factory memory is written");
                self.writing = Some((word(0), 0));
                vec![]
            }
            (0x8100, 7) => {
                let (sector, offset) = self.writing?;
                let sector = self.sectors.entry(sector).or_insert(vec![0; 256]);
                sector.get_mut(offset..offset + 16)?.copy_from_slice(p);
                self.writing.as_mut()?.1 += 16;
                vec![]
            }
            (0x8100, 8) => {
                assert_eq!(self.writing.take()?.1, 256);
                vec![]
            }
            _ => return None,
        })
    }
}

fn mouse() -> Fake {
    modeled(Model::new())
}

fn modeled(mut model: Model) -> Fake {
    Fake::model(move |t| {
        let [0x11, 0xff, index, function, parameters @ ..] = t.data.as_slice() else {
            return None;
        };
        let page = PAGES[usize::from(*index)];
        let answer = model.answer(page, function >> 4, parameters);
        let mut report = match &answer {
            Some(_) => vec![0x11, 0xff, *index, *function],
            None => vec![0x11, 0xff, 0xff, *index, *function, 7],
        };
        report.extend(answer.unwrap_or_default());
        report.resize(20, 0);
        Some(report)
    })
}

fn mark(t: &Transfer) -> Option<Mark> {
    if t.kind != Kind::Out {
        return None;
    }
    let page = PAGES[usize::from(t.data[2])];
    match (page, t.data[3] >> 4, t.data[4]) {
        (0x8070, 8, 1) => Some(Mark::SoftwareMode),
        (0x8070, 8, 0) => Some(Mark::Release),
        (0x8070, 3, _) => {
            assert_eq!(t.data[10..], [0; 10], "a light would be stored");
            Some(Mark::Lighting)
        }
        (0x0000 | 0x0003, 0 | 1, _)
        | (0x2201, 1..=3, _)
        | (0x8070, 0 | 1 | 2 | 4, _)
        | (0x8100, 0 | 4 | 5, _) => None,
        // Also everything that glint has no business with.
        _ => Some(Mark::Persistent),
    }
}

/// Cases for the shared suite.
pub fn fixtures() -> Vec<Fixture> {
    vec![Fixture {
        file: FILE,
        device: mouse,
        mark,
        store: Some(("profile-1.button.sniper", MACRO_TEXT)),
    }]
}

fn started() -> (Fake, Box<dyn Device>) {
    let fake = mouse();
    let mut device = open(Box::new(fake.clone()), FILE).unwrap();
    let info = device.init().unwrap();
    assert_eq!(info.firmware.as_deref(), Some("U1 27.03 B0010"));
    let zones: Vec<_> = info.zones.iter().map(|z| (&*z.name, z.leds)).collect();
    assert_eq!(zones, [("primary", 1), ("logo", 1)]);
    (fake, device)
}

fn shown(device: &mut dyn Device) -> Values {
    let settings = device.settings().unwrap().read().unwrap();
    settings.into_iter().map(|s| (s.name, s.value)).collect()
}

fn values(values: &[(&str, &str)]) -> Values {
    let own = |(name, value): &(&str, &str)| ((*name).to_string(), (*value).to_string());
    values.iter().map(own).collect()
}

fn change(device: &mut dyn Device, new: &[(&str, &str)]) -> Result<(), DeviceError> {
    let settings = device.settings().unwrap();
    settings.start_change(&values(new))?;
    while !settings.change_step()? {}
    Ok(())
}

/// Packets that change something, without the head, the software id and the zeros at the end.
fn sent(fake: &Fake) -> Vec<(u16, u8, Vec<u8>)> {
    let log = fake.log().into_iter().filter(|t| t.kind == Kind::Out);
    log.map(|t| {
        let end = t.data.iter().rposition(|b| *b != 0).unwrap().max(3);
        let page = PAGES[usize::from(t.data[2])];
        (page, t.data[3] >> 4, t.data[4..=end].to_vec())
    })
    .filter(|(page, function, _)| {
        !matches!(
            (page, function),
            (0 | 3, _) | (0x2201, 1 | 2) | (0x8070, 0..=2 | 4) | (0x8100, 0 | 4 | 5)
        )
    })
    .collect()
}

/// Numbers of the sectors that were written.
fn written(fake: &Fake) -> Vec<u8> {
    let starts = sent(fake).into_iter();
    let starts = starts.filter(|(page, function, _)| (*page, *function) == (0x8100, 6));
    starts.map(|(.., data)| data[1]).collect()
}

#[test]
fn lights_are_sent_as_by_g_hub_and_only_when_they_change() {
    let (fake, mut device) = started();
    let (red, cyan) = (Rgb::new(255, 0, 0), Rgb::new(0, 255, 255));
    let lights = device.lighting().unwrap();
    lights.set_leds(&[red, cyan]).unwrap();
    lights.set_leds(&[red, cyan]).unwrap();
    lights.set_leds(&[red, red]).unwrap();
    assert!(lights.set_leds(&[red]).is_err());
    device.release(None).unwrap();
    let expected = [
        (0x8070, 8, vec![1, 1]),
        (0x8070, 3, vec![0, 1, 255, 0, 0, 2]),
        (0x8070, 3, vec![1, 1, 0, 255, 255, 2]),
        (0x8070, 3, vec![1, 1, 255, 0, 0, 2]),
        (0x8070, 8, vec![]),
    ];
    assert_eq!(sent(&fake), expected);
}

#[test]
fn a_light_is_sent_again_after_a_lost_answer() {
    let (fake, mut device) = started();
    let (red, cyan) = (Rgb::new(255, 0, 0), Rgb::new(0, 255, 255));
    let lights = device.lighting().unwrap();
    lights.set_leds(&[red, red]).unwrap();
    // The mouse can show the new color although nobody heard of it.
    fake.clone().fail_at(fake.calls() + 1);
    assert!(lights.set_leds(&[cyan, red]).is_err());
    let before = sent(&fake).len();
    lights.set_leds(&[red, red]).unwrap();
    let again = [(0x8070, 3, vec![0, 1, 255, 0, 0, 2])];
    assert_eq!(sent(&fake)[before..], again);
}

#[test]
fn an_unplugged_mouse_is_noticed_without_new_colors() {
    let (fake, mut device) = started();
    let lights = device.lighting().unwrap();
    lights.set_leds(&[Rgb::BLACK; 2]).unwrap();
    fake.unplug();
    let error = lights.set_leds(&[Rgb::BLACK; 2]).unwrap_err();
    assert_eq!(error, TransportError::Gone.into());
}

/// What was sent in a recorded operation, in the form of [`sent`].
fn recorded(operation: &Operation) -> Vec<(u16, u8, Vec<u8>)> {
    let requests = operation.transfers().filter(|t| t.kind == Kind::Out);
    let requests = requests.map(|t| {
        let page = match t.data[2] {
            0x02 => 0x8070,
            0x0c => 0x8100,
            other => panic!("feature {other}"),
        };
        let end = t.data.iter().rposition(|b| *b != 0).unwrap().max(3);
        (page, t.data[3] >> 4, t.data[4..=end].to_vec())
    });
    requests.filter(|request| (request.0, request.1) != (0x8100, 5)).collect()
}

/// The bytes a recorded save leaves in its sector.
fn stored(operation: &Operation) -> Vec<u8> {
    let data = operation.transfers().filter(|t| t.kind == Kind::Out && t.data[3] >> 4 == 7);
    data.flat_map(|t| t.data[4..].to_vec()).collect()
}

#[test]
fn a_real_mouse_got_the_same_bytes() {
    let recording: Recording = RECORDING.parse().unwrap();
    let saves: Vec<_> = recording.named("save-profile").collect();
    let [light, light_back, buttons, buttons_back] = saves[..] else {
        panic!("{} saves", saves.len());
    };
    let macros = recording.named("save-macro").next().unwrap();
    let mut model = Model::new();
    model.sectors.extend([
        (1, stored(buttons)),
        (3, stored(light)),
        (4, stored(light)),
        (5, stored(light_back)),
        (7, stored(macros)),
    ]);
    let fake = modeled(model);
    let mut device = open(Box::new(fake.clone()), FILE).unwrap();
    device.init().unwrap();
    assert_eq!(shown(&mut *device)["profile-1.button.dpi-up"], MACRO_TEXT);

    let saved = |device: &mut dyn Device, new: &[(&str, &str)]| {
        let before = sent(&fake).len();
        change(device, new).unwrap();
        sent(&fake).split_off(before)
    };
    let new = [("profile-5.light.logo", "fixed #8000fe")];
    assert_eq!(saved(&mut *device, &new), recorded(light));
    let new = [("profile-5.light.logo", "fixed #8000ff")];
    assert_eq!(saved(&mut *device, &new), recorded(light_back));
    let new = [("profile-1.button.sniper", "none"), ("profile-1.button.dpi-up", "none")];
    assert_eq!(saved(&mut *device, &new), recorded(buttons_back));

    let frames = recorded(recording.named("lights").next().unwrap());
    let before = sent(&fake).len();
    for frame in frames.chunks(2) {
        let colors: Vec<_> = frame.iter().map(|(.., p)| Rgb::new(p[2], p[3], p[4])).collect();
        device.lighting().unwrap().set_leds(&colors).unwrap();
    }
    assert_eq!(sent(&fake).split_off(before), frames);
}

#[test]
fn stored_profiles_are_explained() {
    let (_, mut device) = started();
    let shown = shown(&mut *device);
    let text: String = shown.iter().map(|(n, v)| format!("{n} = {v}\n")).collect();
    insta::assert_snapshot!(text);
}

/// As G HUB saves them.
#[test]
fn modifiers_can_be_alone() {
    for (text, slot) in [
        ("key ctrl", [0x80, 0x02, 0x01, 0]),
        ("key right-ctrl", [0x80, 0x02, 0x10, 0]),
    ] {
        assert_eq!(action::parse(text), Ok(Action::Slot(slot)));
        assert_eq!(action::text(slot).as_deref(), Some(text));
    }
    assert_eq!(action::text([0x80, 0x02, 0, 0]), None);
}

#[test]
fn a_macro_has_the_bytes_of_g_hub() {
    assert_eq!(action::parse(MACRO_TEXT), Ok(Action::Macro(bytes(MACRO))));
}

#[test]
fn only_what_differs_is_written() {
    let (fake, mut device) = started();
    let before = shown(&mut *device);
    let all: Vec<_> = before.iter().map(|(n, v)| (&**n, &**v)).collect();
    change(&mut *device, &all).unwrap();
    assert!(written(&fake).is_empty());

    let new = [
        ("profile-1.name", "Glint"),
        ("profile-1.polling-rate", "500"),
        ("profile-1.dpi", "800 1600"),
        ("profile-1.default-dpi", "1600"),
        ("profile-1.shift-dpi", "800"),
        ("profile-1.button.sniper", "dpi-shift"),
        ("profile-1.light.logo", "breathing #00ffff 5000ms 100%"),
        ("startup-effect", "no"),
        ("dpi", "3200"),
    ];
    change(&mut *device, &new).unwrap();
    // Profiles 3 to 5 were never written.
    assert_eq!(written(&fake), [1, 3, 4, 5]);
    let mut expected = before;
    expected.extend(values(&new));
    assert_eq!(shown(&mut *device), expected);

    let sent = sent(&fake);
    let last: Vec<_> = sent.iter().rev().take(3).rev().cloned().collect();
    let expected = [
        (0x2201, 3, vec![0, 0x06, 0x40]),
        (0x8070, 5, vec![0, 1, 2]),
        (0x2201, 3, vec![0, 0x0c, 0x80]),
    ];
    assert_eq!(last, expected);
}

#[test]
fn a_disabled_profile_changes_the_directory_last() {
    let (fake, mut device) = started();
    let new = [
        ("profile-1.button.back", MACRO_TEXT),
        ("profile-2.enabled", "no"),
        ("profile-2.button.back", "macro +esc -esc"),
    ];
    change(&mut *device, &new).unwrap();
    // Sector 6 has the old macros until the profiles point at the new ones.
    assert_eq!(written(&fake), [7, 1, 2, 3, 4, 5, 0]);
    let shown = shown(&mut *device);
    for (name, value) in new {
        assert_eq!(shown[name], value);
    }
    // The macros that were there before still work.
    assert_eq!(shown["profile-2.g-shift.wheel-left"], MACRO_TEXT);
    assert_eq!(shown["profile-1.g-shift.left"], "macro");
}

#[test]
fn the_rest_of_an_unknown_macro_is_not_overwritten() {
    let mut model = Model::new();
    // A mouse button, then a jump to sector 7 and from there to 8.
    let start = model.sectors.get_mut(&6).unwrap();
    start[..6].copy_from_slice(&bytes("410001 600007"));
    let mut rest = vec![0xff; 256];
    rest[..6].copy_from_slice(&bytes("420001 600008"));
    model.sectors.insert(7, rest);
    let fake = modeled(model);
    let mut device = open(Box::new(fake.clone()), FILE).unwrap();
    device.init().unwrap();
    assert!(shown(&mut *device)["profile-1.g-shift.left"].starts_with("raw"));
    change(&mut *device, &[("profile-1.button.back", MACRO_TEXT)]).unwrap();
    assert_eq!(written(&fake)[0], 9);
}

#[test]
fn mistakes_change_nothing() {
    let (fake, mut device) = started();
    let long = format!("macro{}", " 10ms".repeat(85));
    for (name, value, problem) in [
        ("dpi", "825", "100 to 25600 in steps of 50"),
        ("startup-effect", "maybe", "not yes or no"),
        ("profile-1.enabled", "1", "not yes or no"),
        ("profile-1.name", "a name with 24 letters..", "23 letters"),
        ("profile-1.polling-rate", "2000", "1000, 500, 250, 125"),
        ("profile-1.dpi", "", "1 to 5"),
        ("profile-1.dpi", "100 200 300 400 500 600", "1 to 5"),
        ("profile-1.dpi", "50", "100 to 25600"),
        ("profile-1.dpi", "400", "is not in the DPI list"),
        ("profile-1.default-dpi", "1600", "is not in the DPI list"),
        ("profile-1.button.left", "none", "must stay mouse-left"),
        ("profile-1.button.back", "raw 01020304", "is not one of"),
        ("profile-1.button.back", "key ctrl+nope", "is not one of"),
        ("profile-1.button.back", "macro +a", "never releases a"),
        ("profile-1.button.back", "macro -a", "before pressing"),
        ("profile-1.button.back", "macro +a +a -a", "twice"),
        ("profile-1.button.back", "macro 70000ms", "50ms"),
        ("profile-1.button.back", &long, "longer than 84 steps"),
        ("profile-1.light.logo", "fixed red", "is not one of"),
        ("profile-1.light.logo", "cycle 1ms 100%", "is not one of"),
        ("profile-1.light.logo", "cycle 8000ms 0%", "is not one of"),
    ] {
        let error = change(&mut *device, &[("profile-2.name", "x"), (name, value)]);
        let error = error.expect_err(&format!("{name} = {value}")).to_string();
        assert!(error.contains(problem), "{name} = {value}: {error}");
        assert!(name.starts_with("profile") == error.contains("profile-1") || !error.contains(':'));
    }
    let off: Vec<_> = (1..=5).map(|n| format!("profile-{n}.enabled")).collect();
    let off: Vec<_> = off.iter().map(|name| (&**name, "no")).collect();
    let error = change(&mut *device, &off).unwrap_err().to_string();
    assert_eq!(error, "one profile must stay enabled");
    assert_eq!(sent(&fake).len(), 1, "only the lights were taken");
}

#[test]
fn too_many_macros_are_refused() {
    let (fake, mut device) = started();
    // Each fills a sector, and there are ten.
    let names = ["right", "middle", "back", "forward", "sniper", "dpi-up"];
    let mut new = Values::new();
    for (n, name) in names.iter().enumerate() {
        for (m, group) in ["button", "g-shift"].iter().enumerate() {
            let text = format!("macro {}ms{}", 100 * m + n, " 10ms".repeat(80));
            new.insert(format!("profile-1.{group}.{name}"), text);
        }
    }
    let error = device.settings().unwrap().start_change(&new).unwrap_err();
    assert!(error.to_string().contains("do not fit"), "{error}");
    assert!(written(&fake).is_empty());
}

/// A mouse whose memory was changed by `spoil`.
fn spoiled(spoil: impl FnOnce(&mut BTreeMap<u16, Vec<u8>>)) -> Fake {
    let mut model = Model::new();
    spoil(&mut model.sectors);
    modeled(model)
}

#[test]
fn a_new_mouse_starts_with_its_factory_profiles() {
    let fake = spoiled(|sectors| sectors.retain(|number, _| *number > 0x100));
    let mut device = open(Box::new(fake.clone()), FILE).unwrap();
    device.init().unwrap();
    let before = shown(&mut *device);
    assert_eq!(before["profile-1.enabled"], "yes");
    assert_eq!(before["profile-5.enabled"], "yes");
    assert_eq!(before["profile-1.button.sniper"], "dpi-shift");
    assert_eq!(before["profile-1.light.logo"], "cycle 8000ms");
    change(&mut *device, &[("profile-1.button.back", "unset")]).unwrap();
    assert_eq!(written(&fake), [1, 2, 3, 4, 5, 0]);
    device.init().unwrap();
    assert_eq!(shown(&mut *device)["profile-1.button.back"], "unset");
}

/// What a cut off write leaves behind can be written again, also after a restart.
#[test]
fn a_broken_profile_can_be_restored() {
    let (_, mut good) = started();
    let backup = shown(&mut *good);
    for number in [0, 1, 2] {
        let fake = spoiled(|sectors| sectors.get_mut(&number).unwrap()[100..].fill(0));
        let mut device = open(Box::new(fake.clone()), FILE).unwrap();
        device.init().unwrap();
        let all: Vec<_> = backup.iter().map(|(n, v)| (&**n, &**v)).collect();
        change(&mut *device, &all).unwrap();
        device.init().unwrap();
        assert_eq!(shown(&mut *device), backup, "sector {number}");
    }
}

#[test]
fn keys_on_the_same_channel_are_no_answers() {
    let request = wire::packet(2, &wire::SET_LIGHT, &[1]);
    let answer = |hex| wire::answer(&request, &bytes(hex));
    assert_eq!(answer("01 00 00 04 00 00 00 00 00"), Answer::Other);
    assert_eq!(answer("03 e9 00"), Answer::Other);
    let other_program = "11 ff 02 31 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00";
    assert_eq!(answer(other_program), Answer::Other);
    let own = "11 ff 02 3b 09 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00";
    assert!(matches!(answer(own), Answer::Data([9, ..])));
    assert_eq!(answer("11 ff ff 02 3b 05"), Answer::Refused);
    assert_eq!(answer("10 ff 8f 02 3b 05 00"), Answer::Refused);
    assert_eq!(answer(""), Answer::Other);
}

#[test]
fn unknown_formats_are_refused() {
    let known: [u8; 16] = bytes("01020105050b1001000a010000000000").try_into().unwrap();
    assert!(Geometry::read(&known).is_some());
    for at in [0, 1, 2, 7] {
        let mut other = known;
        other[at] = 9;
        assert_eq!(Geometry::read(&other), None, "byte {at}");
    }
    assert_eq!(DpiRange::read(&[0; 16]), None);
    // A list of single values.
    let mut list = [0; 16];
    list[1..7].copy_from_slice(&[0x01, 0x90, 0x03, 0x20, 0x06, 0x40]);
    assert_eq!(DpiRange::read(&list), None);
}

/// Linux shows all collections of interface 1 as one node, Windows each as its own.
#[test]
fn the_interface_is_recognized() {
    let recognized = |interface, usages: &[(u16, u16)]| {
        let found = Found::Hid {
            node: "/dev/null".into(),
            vendor: 0x046d,
            product: 0xc08b,
            interface: Some(interface),
            usages: usages.to_vec(),
            name: String::new(),
            unique: String::new(),
        };
        crate::catalog().unwrap().detect(vec![found])[0].entry.is_some()
    };
    let all = [(1, 6), (0x0c, 1), (1, 0x80), (0xff00, 1), (0xff00, 2)];
    assert!(recognized(1, &all));
    assert!(!recognized(0, &[(1, 2)]));
    assert!(recognized(1, &[(0xff00, 2)]));
    for other in &all[..4] {
        assert!(!recognized(1, &[*other]));
    }
}

#[test]
fn wrong_parameters() {
    let params: Params = glint_core::data::params(FILE).unwrap();
    params.validate().unwrap();
    let mut twice = params.clone();
    twice.buttons[1] = "left".into();
    let mut unknown = params.clone();
    unknown.stored_lights[0] = "other".into();
    let mut spaces = params;
    spaces.lights[0] = "the logo".into();
    for wrong in [twice, unknown, spaces] {
        assert!(wrong.validate().is_err());
    }
}

proptest! {
    #[test]
    fn every_known_button_can_be_entered_again(slot: [u8; 4]) {
        if let Some(text) = action::text(slot) {
            let Ok(Action::Slot(again)) = action::parse(&text) else {
                panic!("{text}");
            };
            prop_assert_eq!(action::text(again), Some(text));
        }
    }

    #[test]
    fn every_key_and_media_function_can_be_entered_again(modifiers: u8, key in 4_u8..0xe0, usage: u16) {
        for slot in [[0x80, 2, modifiers, key], [0x80, 3, usage.to_be_bytes()[0], usage.to_be_bytes()[1]]] {
            let text = action::text(slot).unwrap();
            prop_assert_eq!(action::parse(&text), Ok(Action::Slot(slot)), "{}", text);
        }
        prop_assert!(!keys::key_name(key).contains(' '));
    }

    #[test]
    fn every_stored_light_can_be_entered_again(color: [u8; 3], period in 1000_u16..=20000, level in 0_u8..=100) {
        let ([r, g, b], [high, low]) = (color, period.to_be_bytes());
        for slot in [
            [0; 11],
            [1, r, g, b, 0, 0, 0, 0, 0, 0, 0],
            [3, 0, 0, 0, 0, 0, high, low, level, 0, 0],
            [10, r, g, b, high, low, 0, level, 0, 0, 0],
        ] {
            let text = light::text(slot).unwrap();
            prop_assert_eq!(light::parse(&text), Ok(slot), "{}", text);
        }
    }

    #[test]
    fn any_memory_is_read_without_a_panic(data: Vec<u8>) {
        is_valid(&data);
        if let Some(bytes) = action::macro_bytes(&data) {
            action::macro_text(bytes);
        }
    }
}
