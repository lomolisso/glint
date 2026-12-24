use std::time::Duration;

use glint_core::data::Params as _;
use glint_core::recording::{Kind, Transfer, unhex};
use glint_core::testing::Fake;
use glint_core::testing::suite::{Fixture, Mark};
use glint_core::{Device, DeviceError, Rgb};

use super::{Header, Params, open, wire};

const FILE: &str = include_str!("../../../../devices/msi-mag-z790-tomahawk-wifi.toml");

// Made with OpenRGB's own code against a fake HID library, for the board 7D91.

/// OpenRGB's shared layout, which glint does not use.
const OPENRGB_SYNC_ENABLE: &str = "
    52 01 00 00 00 08 00 00 00 80 00 01 00 00 00 2a
    00 00 00 80 00 01 00 00 00 2a 00 00 00 80 00 01
    00 00 00 29 00 00 00 80 00 28 01 00 00 00 29 00
    00 00 80 00 28 01 00 00 00 29 00 00 00 82 00 78
    01 00 00 00 28 00 00 00 80 00 25 00 00 00 a9 00
    00 00 bf 00 01 00 00 00 28 00 00 00 80 00 01 00
    00 00 28 00 00 00 80 00 01 00 00 00 28 00 00 00
    80 00 01 00 00 00 28 00 00 00 80 00 01 00 00 00
    28 00 00 00 80 00 01 00 00 00 28 00 00 00 80 00
    01 00 00 00 28 00 00 00 80 00 01 00 00 00 28 00
    00 00 80 00 01 00 00 00 28 00 00 00 80 00 01 00
    00 00 2a 00 00 00 80 00 00";

const OPENRGB_INDEPENDENT_ENABLE: &str = "
    52 01 00 00 00 08 00 00 00 80 00 01 00 00 00 2a
    00 00 00 80 00 01 00 00 00 2a 00 00 00 80 00 25
    00 00 00 29 00 00 00 80 00 c8 25 00 00 00 29 00
    00 00 80 00 f0 25 00 00 00 29 00 00 00 82 00 f0
    01 00 00 00 28 00 00 00 80 00 25 00 00 00 a9 00
    00 00 b1 00 01 00 00 00 28 00 00 00 80 00 01 00
    00 00 28 00 00 00 80 00 01 00 00 00 28 00 00 00
    80 00 01 00 00 00 28 00 00 00 80 00 01 00 00 00
    28 00 00 00 80 00 01 00 00 00 28 00 00 00 80 00
    01 00 00 00 28 00 00 00 80 00 01 00 00 00 28 00
    00 00 80 00 01 00 00 00 28 00 00 00 80 00 01 00
    00 00 2a 00 00 00 80 00 00";

/// Cases for the shared suite.
pub fn fixtures() -> Vec<Fixture> {
    vec![Fixture {
        file: FILE,
        device: || board(stored_state()),
        mark,
        store: None,
    }]
}

fn mark(t: &Transfer) -> Option<Mark> {
    match (t.kind, t.data.as_slice()) {
        (Kind::GetFeature, [0x52, ..]) => None,
        (Kind::SetFeature, [0x52, rest @ ..]) if rest.len() == 184 && rest[183] == 0 => {
            Some(if rest[73] == 0x25 {
                Mark::SoftwareMode
            } else {
                Mark::Release
            })
        }
        (Kind::SetFeature, [0x53, 0x25, ..]) if t.data.len() == 725 => Some(Mark::Lighting),
        // A state with the save flag, or a report that glint has no business with.
        _ => Some(Mark::Persistent),
    }
}

fn bytes(hex: &str) -> Vec<u8> {
    unhex(&hex.split_whitespace().collect::<String>()).unwrap()
}

/// A made-up state with an effect, and with the save flag set.
fn stored_state() -> Vec<u8> {
    let mut state = bytes(OPENRGB_SYNC_ENABLE);
    state[74] = 0x02;
    state[75..78].copy_from_slice(&[0x8c, 0x16, 0x25]);
    state[184] = 1;
    state
}

/// A board that answers with `state`, whatever its length.
fn board(state: Vec<u8>) -> Fake {
    Fake::model(move |t| (t.kind == Kind::GetFeature).then(|| state[1..].to_vec()))
}

fn device(fake: &Fake) -> Box<dyn Device> {
    open(Box::new(fake.clone()), FILE).unwrap()
}

fn sent(fake: &Fake) -> Vec<Vec<u8>> {
    let log = fake.log();
    assert!(log.iter().all(|t| t.kind == Kind::SetFeature));
    log.into_iter().map(|t| t.data).collect()
}

fn report(start: &str, length: usize) -> Vec<u8> {
    let mut report = bytes(start);
    report.resize(length, 0);
    report
}

#[test]
fn enable_matches_openrgb() {
    let fake = board(stored_state());
    let info = device(&fake).init().unwrap();
    assert_eq!(sent(&fake), [bytes(OPENRGB_INDEPENDENT_ENABLE)]);
    let zones: Vec<_> = info.zones.iter().map(|z| (z.name.as_str(), z.leds)).collect();
    assert_eq!(
        zones,
        [
            ("jrainbow1", 200),
            ("jrainbow2", 240),
            ("jrainbow3", 240),
            ("onboard", 1),
            ("jrgb1", 1),
        ]
    );
}

#[test]
fn missing_headers_stay_as_in_the_sync_layout() {
    let mut expected = bytes(OPENRGB_SYNC_ENABLE);
    expected[82] = 0xb1;
    assert_eq!(wire::direct_mode(&[]), expected);
}

/// OpenRGB leaves colors of its sync layout behind in the last report. glint sends zeros there.
#[test]
fn frame_matches_openrgb() {
    let fake = board(stored_state());
    let mut leds = vec![Rgb::BLACK; 682];
    leds[0] = Rgb::new(0xa0, 0xb0, 0xc0);
    leds[200] = Rgb::new(0xa1, 0xb1, 0xc1);
    leds[440] = Rgb::new(0xa2, 0xb2, 0xc2);
    leds[681] = Rgb::new(0x11, 0x22, 0x33);
    device(&fake).lighting().unwrap().set_leds(&leds).unwrap();
    assert_eq!(
        sent(&fake),
        [
            report("53 25 04 00 00 a0 b0 c0", 725),
            report("53 25 04 01 00 a1 b1 c1", 725),
            report("53 25 05 00 00 a2 b2 c2", 725),
            report("53 25 06 00 00 00 00 00 11 22 33", 725),
        ]
    );
}

#[test]
fn last_leds_and_board_slots_are_in_place() {
    let params = Params {
        onboard_leds: 2,
        jrgb_slot: Some(6),
        headers: vec![Header::Jrainbow1, Header::Jrainbow3],
    };
    let mut leds = vec![Rgb::BLACK; 443];
    for (led, value) in [(199, 1), (439, 2), (440, 3), (441, 4), (442, 5)] {
        leds[led] = Rgb::new(value, value, value);
    }
    let lit: Vec<Vec<_>> = wire::frame(&params, &leds)
        .iter()
        .map(|r| (5..r.len()).filter(|i| r[*i] != 0).map(|i| (i, r[i])).collect())
        .collect();
    let led = |at: usize, value: u8| [(at, value), (at + 1, value), (at + 2, value)];
    assert_eq!(lit[0], led(5 + 3 * 199, 1));
    assert_eq!(lit[1], led(5 + 3 * 239, 2));
    assert_eq!(lit[2], [led(5, 3), led(8, 4), led(23, 5)].concat());
}

#[test]
fn every_two_color_reports_are_13_ms_apart() {
    let fake = board(stored_state());
    let mut device = device(&fake);
    device.init().unwrap();
    let lighting = device.lighting().unwrap();
    let gap = Duration::from_millis(13);
    lighting.set_leds(&[Rgb::BLACK; 682]).unwrap();
    assert_eq!(fake.pauses(), [gap; 3]);
    lighting.set_leds(&[Rgb::BLACK; 682]).unwrap();
    assert_eq!(fake.pauses(), [gap; 7], "also between two frames");
}

#[test]
fn release_restores_the_snapshot_without_saving() {
    let fake = board(stored_state());
    let snapshot = device(&fake).snapshot().unwrap().unwrap();
    assert_eq!(snapshot[184], 1);
    device(&fake).release(Some(&snapshot)).unwrap();
    let mut expected = stored_state();
    expected[184] = 0;
    let last = fake.log().pop().unwrap();
    assert_eq!(last, Transfer::new(Kind::SetFeature, expected));
}

#[test]
fn direct_mode_is_no_snapshot() {
    let fake = board(bytes(OPENRGB_INDEPENDENT_ENABLE));
    assert_eq!(device(&fake).snapshot(), Ok(None));
}

#[test]
fn other_report_lengths_are_refused() {
    for length in [1, 112, 162, 184, 186, 256, 290] {
        let mut state = stored_state();
        state.resize(length, 0);
        let fake = board(state.clone());
        let refused = device(&fake).snapshot();
        assert!(matches!(refused, Err(DeviceError::BadReply { .. })), "{length}");

        let fake = board(stored_state());
        assert!(device(&fake).release(Some(&state)).is_err(), "{length}");
        assert!(fake.log().is_empty(), "nothing is sent");
    }
}

#[test]
fn bad_parameters_are_refused() {
    let check = |onboard_leds, jrgb_slot, headers| {
        let params = Params {
            onboard_leds,
            jrgb_slot,
            headers,
        };
        params.validate().is_ok()
    };
    assert!(check(6, Some(6), vec![Header::Jrainbow1]));
    assert!(check(0, None, vec![]));
    assert!(!check(11, None, vec![]));
    assert!(!check(1, Some(11), vec![]));
    assert!(!check(6, Some(1), vec![]), "an onboard LED has this slot");
    assert!(!check(1, Some(1), vec![Header::Jrainbow1; 2]));
}
