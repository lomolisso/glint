use std::collections::BTreeMap;

use glint_core::bus::Found;
use glint_core::data::Params as _;
use glint_core::device::Values;
use glint_core::recording::{Kind, Transfer, unhex};
use glint_core::testing::Fake;
use glint_core::testing::suite::{Fixture, Mark};
use glint_core::{Device, DeviceError};
use proptest::prelude::*;

use super::action::{self, Action};
use super::wire::{self, Place};
use super::{Params, light, open};

const FILE: &str = include_str!("../../../../devices/glorious-gmmk-pro.toml");

/// Kinds and values of all keys from the factory. Glorious CORE and the firmware have the same.
const KEYS: &str = "
    010101010101010101010101010103ffffffffff 010101010101010101010101010101ffffffffff
    010101010101010101010101010101ffffffffff 010101010101010101010101010101ffffffffff
    020101010101010101010102010101ffffffffff 020202ffff01ffff020102ff010101ffffffffff
    293a3b3c3d3e3f4041424344454602ffffffffff 351e1f20212223242526272d2e2a4cffffffffff
    2b141a0815171c180c12132f30314bffffffffff 39041607090a0b0d0e0f333432284effffffffff
    e11d1b0619051110363738e564524dffffffffff e0e3e2ffff2cffffe6a0e4ff50514fffffffffff";

fn bytes(hex: &str) -> Vec<u8> {
    unhex(&hex.split_whitespace().collect::<String>()).unwrap()
}

/// The commands of firmware v0045, with the addresses it uses.
struct Model {
    /// Pages of 256 bytes, by address. The missing ones are erased.
    flash: BTreeMap<usize, Vec<u8>>,
    /// What the next read returns, and what it returns after that.
    report: Vec<u8>,
    ready: Option<Vec<u8>>,
    /// The place of the last command that had one.
    place: [u8; 2],
}

fn table(place: [u8; 2], offset: usize) -> usize {
    let [profile, layer] = place.map(usize::from);
    (layer * 5 + (profile - 1) * 16) * 0x1000 + offset - 0x3000
}

fn effect(effect: u8, place: [u8; 2]) -> usize {
    let [profile, layer] = place.map(usize::from);
    usize::from(effect) * 0x1000 + ((profile - 1) * 3 + layer) * 0x100 + 0x63f00
}

impl Model {
    fn new() -> Self {
        let mut flash = BTreeMap::from([(0, vec![1, 1]), (0xa000, vec![0, 1])]);
        let mut properties = Vec::new();
        for place in Place::all() {
            let place @ [profile, layer] = place.numbers();
            properties.extend([profile, layer, 1, 0, 1, 0, 20, 20, 0, 16, 0, 0, 0, 0, 0, 0]);
            flash.insert(table(place, 0x1000), bytes(KEYS));
            flash.insert(table(place, 0x2000), vec![0; 0x100]);
            for number in 0..19 {
                flash.insert(effect(number, place), vec![50, 20, 1, 0, 1, 0, 0, 0, 0, 0]);
            }
        }
        flash.insert(0x5000, properties);
        for page in flash.values_mut() {
            page.resize(0x100, 0);
        }
        Self {
            flash,
            report: Vec::new(),
            ready: None,
            place: [1, 1],
        }
    }

    fn page(&self, address: usize) -> Vec<u8> {
        let erased = || vec![0xff; 0x100];
        self.flash.get(&address).cloned().unwrap_or_else(erased)
    }

    fn receive(&mut self, report: &[u8]) {
        assert_eq!((report.len(), report[0]), (256, 7));
        // After a failure, nobody waits for the answer.
        self.ready = None;
        let mut data = report[8..].to_vec();
        data.resize(0x100, 0);
        let place = [report[2], report[3]];
        let address = match report[1] & 0x7f {
            1 => 0,
            2 if report[1] == 2 => effect(report[2], self.place),
            2 => {
                let [base, rest] = place.map(i32::from);
                let address = base * 0x1000 + ((base - 1) * 3 + rest) * 0x100 + 0x63f00;
                let address = usize::try_from(address).unwrap();
                assert!((0x64000..0x77000).contains(&address), "not an effect");
                address
            }
            3 => table(place, 0x1000),
            4 => table(place, 0x2000),
            5 => 0x32000 + usize::from(report[2]) * 0x100,
            6 => {
                assert!(report[5] < 3);
                table(place, usize::from(report[5]) * 0x100)
            }
            7 => 0x5000,
            8 => 0xa000,
            other => panic!("command {other}"),
        };
        if matches!(report[1], 3 | 4 | 6 | 7) {
            self.place = place;
        }
        self.report = report.to_vec();
        match report[1] {
            1 => {
                assert!(Place::new(place[0], place[1]).is_some());
                self.flash.insert(0, [&place[..], &[0; 0xfe]].concat());
            }
            6 => {
                if report[5] == 0 {
                    for page in 0..3 {
                        self.flash.remove(&(address + page * 0x100));
                    }
                }
                assert!(!self.flash.contains_key(&address), "the page is not erased");
                self.flash.insert(address, data);
                if report[5] == 2 {
                    let at = usize::from((place[0] - 1) * 3 + place[1] - 1) * 16;
                    self.flash.get_mut(&0x5000).unwrap()[at + 6] = report[6];
                }
            }
            7 => {
                let at = usize::from((place[0] - 1) * 3 + place[1] - 1) * 16;
                let page = self.flash.get_mut(&0x5000).unwrap();
                page[at..at + 5].copy_from_slice(&report[2..7]);
                page[at + 7..at + 10].copy_from_slice(&report[8..11]);
                page[0x96] = report[7];
            }
            2..=5 | 8 => {
                self.flash.insert(address, data);
            }
            _ => {
                let mut answer = vec![0, report[1], report[2], report[3], 0, 0, 0, 0];
                answer.extend(&self.page(address)[..248]);
                self.ready = Some(answer);
            }
        }
    }

    fn answer(&mut self) -> Vec<u8> {
        let report = self.report.clone();
        // Not finished at the first try.
        if let Some(ready) = self.ready.take() {
            self.report = ready;
        }
        report[1..].to_vec()
    }
}

fn keyboard() -> Fake {
    modeled(Model::new())
}

fn modeled(mut model: Model) -> Fake {
    Fake::model(move |t| {
        if t.kind == Kind::GetFeature {
            return Some(model.answer());
        }
        assert_eq!(t.kind, Kind::SetFeature);
        model.receive(&t.data);
        None
    })
}

fn mark(t: &Transfer) -> Option<Mark> {
    match (t.kind, t.data.get(1)) {
        (Kind::GetFeature, _) | (Kind::SetFeature, Some(0x81..=0x88)) => None,
        // Also everything that glint has no business with.
        _ => Some(Mark::Persistent),
    }
}

/// Cases for the shared suite.
pub fn fixtures() -> Vec<Fixture> {
    let fixture = |store| Fixture {
        file: FILE,
        device: keyboard,
        mark,
        store: Some(store),
    };
    vec![
        fixture(("profile-2.layer-3.key.caps-lock", "macro-toggle +ctrl +c -c -ctrl")),
        fixture(("profile-1.layer-1.effect", "wave-1 #ff0000 speed 50% brightness 100%")),
        fixture(("profile-3.layer-1.color.side-left-1", "#ff0000")),
    ]
}

fn started(fake: &Fake) -> Box<dyn Device> {
    let mut device = open(Box::new(fake.clone()), FILE).unwrap();
    let info = device.init().unwrap();
    assert!(info.zones.is_empty());
    device
}

fn shown(device: &mut dyn Device) -> Values {
    let settings = device.settings().unwrap().read().unwrap();
    settings.into_iter().map(|s| (s.name, s.value)).collect()
}

fn values(values: &[(&str, &str)]) -> Values {
    let own = |(name, value): &(&str, &str)| ((*name).to_string(), (*value).to_string());
    values.iter().map(own).collect()
}

fn change(device: &mut dyn Device, new: &Values) -> Result<(), DeviceError> {
    let settings = device.settings().unwrap();
    settings.start_change(new)?;
    while !settings.change_step()? {}
    Ok(())
}

/// What was written, without the zeros at the end.
fn written(fake: &Fake) -> Vec<Vec<u8>> {
    let log = fake.log().into_iter();
    let writes = log.filter(|t| t.kind == Kind::SetFeature && t.data[1] < 0x80);
    writes
        .map(|t| {
            let end = t.data.iter().rposition(|b| *b != 0).unwrap();
            t.data[..=end].to_vec()
        })
        .collect()
}

/// What the functions of Glorious CORE 2.1.25 return for the same input.
#[test]
fn the_vendor_program_sends_the_same_bytes() {
    let fake = keyboard();
    let mut device = started(&fake);
    let new = values(&[
        ("polling-rate", "500"),
        ("active-profile", "2"),
        ("active-layer", "3"),
        ("profile-2.layer-3.latency", "8ms"),
        ("profile-2.layer-3.effect", "wave-1 #010203 speed 70% brightness 50%"),
        ("profile-2.layer-3.color.esc", "#ff0000"),
        ("profile-2.layer-3.color.right", "breathing #0000ff"),
        ("profile-2.layer-3.key.caps-lock", "key ctrl+c"),
        ("profile-2.layer-3.key.a", "key b"),
        ("profile-2.layer-3.key.f1", "none"),
        ("profile-2.layer-3.key.f5", "macro +shift +a 300ms -a 50ms -shift"),
    ]);
    change(&mut *device, &new).unwrap();

    let mut keys = bytes(KEYS);
    for (at, kind, value) in [(1, 1, 0), (5, 5, 1), (60, 0xe1, 6), (61, 1, 5)] {
        (keys[at], keys[at + 120]) = (kind, value);
    }
    let mut last_colors = bytes("0706020353021400");
    last_colors.extend([0; 170]);
    last_colors.extend([0xfe, 114, 0, 0, 0xff]);
    let expected = [
        bytes("07050100000000008001e1812c040032040001e1"),
        bytes("0704020300000000000000000000000000000001"),
        [bytes("0703020300000000"), keys].concat(),
        bytes("0706020353001400ff00ff"),
        bytes("07060203530114"),
        last_colors,
        bytes("07070203020001000a0008"),
        bytes("07020200000000001e0a0000000000010203"),
        bytes("07080000000000000101"),
        bytes("07010203"),
    ];
    assert_eq!(written(&fake), expected);
    let shown = shown(&mut *device);
    for (name, value) in new {
        assert_eq!(shown[&name], value);
    }

    let rainbow = values(&[(
        "profile-2.layer-3.effect",
        "wave-1 rainbow speed 70% brightness 50%",
    )]);
    change(&mut *device, &rainbow).unwrap();
    let rainbow = bytes("07020200000000001e0a010001");
    assert!(written(&fake).contains(&rainbow));
}

#[test]
fn the_keyboard_gets_time_for_every_write() {
    let fake = keyboard();
    let mut device = started(&fake);
    change(&mut *device, &values(&[("active-profile", "3")])).unwrap();
    assert!(fake.pauses().iter().any(|p| p.as_millis() == 550));
}

/// Another place than the one in use can be changed without going there.
#[test]
fn the_place_in_use_stays() {
    let fake = keyboard();
    let mut device = started(&fake);
    let new = values(&[("profile-3.layer-2.key.knob", "media play-pause")]);
    change(&mut *device, &new).unwrap();
    let written = written(&fake);
    assert_eq!(written.len(), 2);
    assert_eq!(written[0][1..4], [3, 3, 2]);
    assert_eq!(written[1], [7, 1, 1, 1]);
}

#[test]
fn the_factory_state_is_explained() {
    let shown = shown(&mut *started(&keyboard()));
    let first = shown.iter().filter(|(name, _)| !name.starts_with("profile-"));
    let place = shown.iter().filter(|(name, _)| name.starts_with("profile-1.layer-1"));
    let place = place.filter(|(name, value)| !name.contains(".color.") || *value != "none");
    let text: String = first.chain(place).map(|(n, v)| format!("{n} = {v}\n")).collect();
    insta::assert_snapshot!(text);
}

/// Every effect at every place, because the keyboard computes their addresses in an odd way.
#[test]
fn every_effect_is_found_again() {
    let mut model = Model::new();
    for (place, n) in Place::all().zip(1..) {
        for number in 1..19 {
            let data = vec![number, n, 0, 0, 0, 0, 0, 0, 0, 0];
            let mut page = data;
            page.resize(0x100, 0);
            model.flash.insert(effect(number, place.numbers()), page);
        }
    }
    for number in 1..19 {
        for (place, n) in Place::all().zip(1..) {
            model.receive(&wire::Block::Effect(number, place).request());
            model.answer();
            let report = [&[7][..], &model.answer()].concat();
            let data = wire::answer(wire::Block::Effect(number, place), &report).unwrap();
            assert_eq!(data[..2], [number, n]);
        }
    }
}

/// As on a real keyboard: the brightness keys do not change the one stored with the effect.
#[test]
fn the_brightness_is_that_of_the_layer() {
    let mut model = Model::new();
    model.flash.get_mut(&effect(1, [1, 1])).unwrap()[1] = 0;
    model.flash.get_mut(&0x5000).unwrap()[7] = 12;
    let fake = modeled(model);
    let mut device = started(&fake);
    let name = "profile-1.layer-1.effect";
    assert_eq!(shown(&mut *device)[name], "glorious speed 50% brightness 60%");
    let new = values(&[(name, "glorious speed 50% brightness 80%")]);
    change(&mut *device, &new).unwrap();
    assert_eq!(shown(&mut *device)[name], "glorious speed 50% brightness 80%");
    assert_eq!(written(&fake)[0][..9], [7, 7, 1, 1, 1, 0, 1, 0, 16]);
}

#[test]
fn macros_share_a_number_and_get_a_new_one() {
    let fake = keyboard();
    let mut device = started(&fake);
    let (one, two) = ("macro +a -a", "macro-while-held +b 20ms -b 100ms");
    let new = values(&[
        ("profile-1.layer-1.key.f1", one),
        ("profile-1.layer-1.key.f2", two),
        ("profile-1.layer-2.key.f1", one),
    ]);
    change(&mut *device, &new).unwrap();
    let macros = |fake: &Fake| {
        let macros = written(fake).into_iter().filter(|w| w[1] == 5);
        macros.map(|w| w[2]).collect::<Vec<_>>()
    };
    assert_eq!(macros(&fake), [1, 2]);
    // The key still has the first until its table changes.
    let new = values(&[("profile-1.layer-1.key.f1", "macro +c -c")]);
    change(&mut *device, &new).unwrap();
    assert_eq!(macros(&fake), [1, 2, 3]);
    let shown = shown(&mut *device);
    assert_eq!(shown["profile-1.layer-2.key.f1"], one);
    assert_eq!(shown["profile-1.layer-1.key.f2"], two);
}

#[test]
fn what_glint_does_not_know_stays() {
    let mut model = Model::new();
    let keys = model.flash.get_mut(&table([1, 1], 0x1000)).unwrap();
    (keys[1], keys[121]) = (6, 9);
    let properties = model.flash.get_mut(&0x5000).unwrap();
    (properties[2], properties[3], properties[8], properties[0x96]) = (0xff, 1, 2, 1);
    let fake = modeled(model);
    let mut device = started(&fake);
    let all = shown(&mut *device);
    assert_eq!(all["profile-1.layer-1.key.f1"], "raw 0609");
    assert!(all["profile-1.layer-1.effect"].starts_with("raw ff"));
    change(&mut *device, &all).unwrap();
    assert!(written(&fake).is_empty());

    // Command 2 would erase the place of an effect that nobody knows.
    let new = values(&[("profile-1.layer-1.latency", "16ms")]);
    change(&mut *device, &new).unwrap();
    assert!(written(&fake).iter().all(|report| report[0] != 2));

    let new = values(&[("profile-1.layer-1.effect", "off")]);
    change(&mut *device, &new).unwrap();
    assert!(written(&fake).contains(&bytes("0707010100010101140210")));
    let new = values(&[("profile-1.layer-1.key.f2", "raw 0609")]);
    assert!(change(&mut *device, &new).is_err());
}

#[test]
fn mistakes_change_nothing() {
    let fake = keyboard();
    let mut device = started(&fake);
    let long = format!("macro{}", " +a -a".repeat(41));
    for (name, value, problem) in [
        ("active-profile", "4", "not 1, 2, 3"),
        ("polling-rate", "2000", "1000, 500, 250, 125"),
        ("profile-1.layer-1.latency", "0ms", "2ms, 8ms, 16ms"),
        ("profile-1.layer-1.show-colors", "1", "not no, yes"),
        ("profile-1.layer-1.effect", "wave-1", "in place of the color"),
        ("profile-1.layer-1.effect", "wave-1 #ff0000 speed 50% brightness 52%", "steps of 5%"),
        ("profile-1.layer-1.effect", "wave-1 #ff0000 speed 101% brightness 50%", "is not"),
        ("profile-1.layer-1.effect", "rainbow #ff0000 speed 50% brightness 50%", "is not"),
        ("profile-1.layer-1.color.a", "red", "is not"),
        ("profile-1.layer-1.key.a", "raw 0104", "is not one of"),
        ("profile-1.layer-1.key.a", "key ctrl+shift", "only one key"),
        ("profile-1.layer-1.key.a", "key right-ctrl+a", "only one key"),
        ("profile-1.layer-1.key.a", "media 0x123", "is not one of"),
        ("profile-1.layer-1.key.a", "macro +a", "never releases a"),
        ("profile-1.layer-1.key.a", "macro 5ms +a -a", "begins with a key"),
        ("profile-1.layer-1.key.a", "macro +a 32767ms 1ms -a", "at most 32767ms"),
        ("profile-1.layer-1.key.a", &long, "more than 81"),
        ("profile-4.layer-1.key.a", "none", "not a setting"),
        ("profile-1.layer-1.key.nope", "none", "not a setting"),
        ("profile-1.layer-1.color.knob", "none", "not a setting"),
    ] {
        let new = values(&[("profile-1.layer-1.key.b", "none"), (name, value)]);
        let error = change(&mut *device, &new);
        let error = error.expect_err(&format!("{name} = {value}")).to_string();
        assert!(error.contains(problem), "{name} = {value}: {error}");
    }
    assert!(written(&fake).is_empty());
}

#[test]
fn only_the_vendor_channel_is_used() {
    let recognized = |interface, usage| {
        let found = Found::Hid {
            node: "/dev/null".into(),
            vendor: 0x320f,
            product: 0x5044,
            interface: Some(interface),
            usages: vec![usage],
            name: String::new(),
            unique: String::new(),
        };
        let catalog = crate::catalog().unwrap();
        let entry = catalog.detect(vec![found]).remove(0).entry;
        entry.map(|entry| entry.info.protocol.clone())
    };
    assert_eq!(recognized(2, (0xff01, 1)).as_deref(), Some("glorious-gmmk"));
    assert_eq!(recognized(0, (1, 6)), None);
    assert_eq!(recognized(1, (0x0c, 1)), None);
    // The same keyboard with the open firmware.
    assert_eq!(recognized(1, (0xff60, 0x61)).as_deref(), Some("vialrgb"));
}

#[test]
fn wrong_parameters() {
    let params: Params = glint_core::data::params(FILE).unwrap();
    params.validate().unwrap();
    let mut twice = params.clone();
    twice.keys.insert("other".into(), 0);
    let mut far = params.clone();
    far.keys.insert("other".into(), 120);
    let mut spaces = params.clone();
    spaces.other_lights.insert("the logo".into(), 19);
    let mut both = params.clone();
    both.other_lights.insert("esc".into(), 19);
    let mut unknown = params;
    unknown.dark_keys.insert("other".into());
    for wrong in [twice, far, spaces, both, unknown] {
        assert!(wrong.validate().is_err());
    }
}

proptest! {
    #[test]
    fn every_known_key_can_be_entered_again(slot: [u8; 2]) {
        if let Some(text) = action::text(slot) {
            let Ok(Action::Slot(again)) = action::parse(&text) else {
                panic!("{text}");
            };
            prop_assert_eq!(action::text(again), Some(text));
        }
    }

    #[test]
    fn every_known_light_can_be_entered_again(effect in 0_u8..19, data: [u8; 10], color: [u8; 5]) {
        if let Some(text) = light::text(effect, data[1], data) {
            let (again, data) = light::parse(&text).unwrap();
            prop_assert_eq!(again, effect);
            let data = data.unwrap_or_default();
            prop_assert_eq!(light::text(effect, data[1], data), Some(text));
        }
        if let Some(text) = light::color_text(color) {
            let again = light::parse_color(&text, color[1]).unwrap();
            prop_assert_eq!(light::color_text(again), Some(text));
        }
    }

    #[test]
    fn any_stored_macro_is_read_without_a_panic(mode: u16, data: Vec<u8>) {
        action::macro_text(mode, &data);
    }
}
