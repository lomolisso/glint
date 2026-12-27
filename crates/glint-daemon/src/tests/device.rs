//! One device thread, with a made-up time.

use std::sync::Arc;
use std::time::Duration;

use glint_client::types::State;
use glint_core::device::ScreenSettings;
use glint_core::session::Markers;
use glint_core::{Frame, Rgb};
use glint_effects::canvas::Canvas;
use glint_effects::screen::Clip;

use super::rig::{Bench, CONFIG, Rig, found};
use crate::mailbox::{Mode, Picture};

const SECOND: Duration = Duration::from_secs(1);

fn hub() -> (Rig, Bench) {
    let rig = Rig::new(&["toy-hub"]);
    let mut bench = rig.bench();
    bench.settle();
    assert_eq!(bench.state("toy-hub"), State::Running);
    (rig, bench)
}

fn duties(rig: &Rig) -> Vec<u8> {
    rig.hardware("toy-hub").duties.values().copied().collect()
}

fn marker(rig: &Rig, device: &str) -> bool {
    let markers = Markers::new(rig.path("run/active")).unwrap();
    markers.read(device).unwrap().is_some()
}

/// Posts every second, as the cooling loop does.
fn run(bench: &mut Bench, seconds: u32) {
    for _ in 0..seconds {
        bench.post(60.0, 30.0);
        bench.pass(SECOND);
    }
}

#[test]
fn a_device_starts_at_full_speed_and_follows_its_duties() {
    let (rig, mut bench) = hub();
    assert_eq!(duties(&rig), [100, 100]);
    assert!(marker(&rig, "toy-hub"));
    run(&mut bench, 1);
    assert_eq!(duties(&rig), [60, 30]);
    let status = bench.status("toy-hub");
    let channels = status.channels.iter();
    let shown: Vec<_> = channels.map(|c| (c.percent, c.rpm, c.asked)).collect();
    assert_eq!(
        shown,
        [(Some(60), Some(2000), false), (Some(30), Some(900), false)]
    );
    assert_eq!(status.sensors[0].celsius, Some(30.0));
}

#[test]
fn a_port_nobody_answered_for_is_a_pump() {
    let rig = Rig::new(&["toy-hub"]);
    rig.configure("[devices.toy-hub]\nenabled = true");
    let mut bench = rig.bench();
    bench.settle();
    bench.post(0.0, 0.0);
    bench.settle();
    assert_eq!(duties(&rig), [50, 50]);
    assert!(bench.status("toy-hub").channels[1].asked);
}

#[test]
fn without_a_controller_the_device_goes_to_full_speed() {
    let (rig, mut bench) = hub();
    run(&mut bench, 2);
    bench.pass(3 * SECOND);
    assert_eq!(duties(&rig), [60, 30], "not yet");
    bench.pass(2 * SECOND);
    assert_eq!(duties(&rig), [100, 100]);
    run(&mut bench, 1);
    assert_eq!(duties(&rig), [60, 30], "the controller is back");
}

#[test]
fn a_stalled_pump_is_held_at_full_speed_and_reported() {
    let (rig, mut bench) = hub();
    run(&mut bench, 2);
    rig.hardware("toy-hub").rpm = [0, 0];
    run(&mut bench, 7);
    assert_eq!(duties(&rig), [100, 30], "the fan may stand still");
    let stalled = |bench: &Bench| {
        let channels = bench.status("toy-hub").channels;
        channels.iter().map(|c| c.stalled).collect::<Vec<_>>()
    };
    assert_eq!(stalled(&bench), [true, false]);
    rig.hardware("toy-hub").rpm = [200, 90];
    run(&mut bench, 2);
    assert_eq!(duties(&rig), [60, 30]);
    assert_eq!(stalled(&bench), [false, false]);
}

/// As after a sleep, when a hub does not know yet that a channel is empty.
#[test]
fn an_empty_channel_goes_once_the_device_knows() {
    let (rig, mut bench) = hub();
    rig.hardware("toy-hub").rpm = [0, 0];
    run(&mut bench, 7);
    assert!(bench.status("toy-hub").channels[0].stalled);
    let session = bench.shared.board.get("toy-hub").unwrap().session;
    rig.hardware("toy-hub").found = true;
    run(&mut bench, 1);
    let status = bench.status("toy-hub");
    assert_eq!(status.channels.len(), 1);
    assert_eq!(status.state, State::Running);
    assert!(status.channels[0].stalled, "the pump keeps its alarm");
    let status = bench.shared.board.get("toy-hub").unwrap();
    assert_eq!(status.session, session + 1, "for a new controller");

    rig.hardware("toy-hub").rpm = [200, 0];
    run(&mut bench, 2);
    assert_eq!(duties(&rig)[0], 60);
    let channels = bench.status("toy-hub").channels;
    assert_eq!(
        (channels[0].percent, channels[0].stalled),
        (Some(60), false)
    );
}

#[test]
fn six_failed_writes_give_the_device_back() {
    let (rig, mut bench) = hub();
    run(&mut bench, 2);
    rig.hardware("toy-hub").broken = vec![2];
    bench.post(80.0, 80.0);
    bench.pass(3 * SECOND);
    let status = bench.status("toy-hub");
    assert_eq!(status.state, State::Failed);
    assert!(status.error.unwrap().contains("no answer in time"));
    assert_eq!(status.channels[0].percent, None);
    assert_eq!(rig.hardware("toy-hub").mode, 1, "in its own control");
    assert!(!marker(&rig, "toy-hub"));

    // Nothing more is sent, keepalive and frames included.
    let calls = rig.calls("toy-hub");
    rig.hardware("toy-hub").broken.clear();
    bench.mailbox.post_frame("toy-hub", vec![Rgb::BLACK; 3]);
    run(&mut bench, 20);
    assert_eq!(rig.calls("toy-hub"), calls);
}

#[test]
fn a_device_under_control_is_released_when_it_is_given_up() {
    let (rig, mut bench) = hub();
    rig.hardware("toy-hub").only_full_speed = true;
    // The restart works, so glint is in control when the sixth write fails.
    run(&mut bench, 3);
    assert_eq!(bench.state("toy-hub"), State::Failed);
    assert_eq!(rig.hardware("toy-hub").mode, 1);
    assert!(!marker(&rig, "toy-hub"));
}

/// After a restart the hub lists all its channels again until it knows better.
#[test]
fn a_restart_does_not_forget_a_stalled_pump() {
    let (rig, mut bench) = hub();
    rig.hardware("toy-hub").rpm = [0, 0];
    rig.hardware("toy-hub").found = true;
    run(&mut bench, 7);
    assert!(bench.status("toy-hub").channels[0].stalled);
    assert_eq!(bench.status("toy-hub").channels.len(), 1);
    rig.hardware("toy-hub").found = false;
    // Speeds fail until the hub is started again, which sets the mode.
    rig.hardware("toy-hub").broken = vec![2];
    rig.hardware("toy-hub").mode = 0;
    for _ in 0..100 {
        if rig.hardware("toy-hub").mode == 0 {
            bench.pass(SECOND / 10);
        }
    }
    rig.hardware("toy-hub").broken.clear();
    bench.pass(SECOND / 2);
    let status = bench.status("toy-hub");
    assert_eq!(status.state, State::Running);
    assert_eq!(status.channels.len(), 2, "it searches again");
    run(&mut bench, 1);
    assert!(bench.status("toy-hub").channels[0].stalled);
}

#[test]
fn a_restart_heals_a_device_that_left_software_mode() {
    let (rig, mut bench) = hub();
    run(&mut bench, 2);
    rig.hardware("toy-hub").broken = vec![4];
    bench.pass(SECOND);
    rig.hardware("toy-hub").broken.clear();
    run(&mut bench, 2);
    assert_eq!(bench.state("toy-hub"), State::Running);
    assert_eq!(duties(&rig), [60, 30]);
}

#[test]
fn speeds_that_cannot_be_read_count_as_a_stalled_pump() {
    let (rig, mut bench) = hub();
    run(&mut bench, 1);
    rig.hardware("toy-hub").broken = vec![4];
    run(&mut bench, 8);
    assert_eq!(duties(&rig)[0], 100);
}

#[test]
fn sleep_and_wake() {
    let (rig, mut bench) = hub();
    run(&mut bench, 1);
    bench.mailbox.set_mode(Mode::Released);
    bench.settle();
    assert_eq!(bench.state("toy-hub"), State::Released);
    assert_eq!(rig.hardware("toy-hub").mode, 1);
    assert!(!marker(&rig, "toy-hub"));
    assert!(bench.mailbox.wait_reached(Mode::Released, Duration::ZERO));
    let calls = rig.calls("toy-hub");
    run(&mut bench, 10);
    assert_eq!(rig.calls("toy-hub"), calls, "silent while released");

    bench.mailbox.set_mode(Mode::Run);
    bench.settle();
    assert_eq!(rig.hardware("toy-hub").mode, 2);
    assert_eq!(duties(&rig), [100, 100]);
    assert!(marker(&rig, "toy-hub"));
    run(&mut bench, 1);
    assert_eq!(duties(&rig), [60, 30]);
}

#[test]
fn a_device_disabled_during_sleep_stays_released() {
    let (rig, mut bench) = hub();
    bench.mailbox.set_mode(Mode::Released);
    bench.settle();
    let calls = rig.calls("toy-hub");
    rig.configure("[devices.toy-hub]\nenabled = false");
    bench.shared.reload().unwrap();
    bench.mailbox.set_mode(Mode::Run);
    bench.settle();
    assert_eq!(bench.state("toy-hub"), State::Disabled);
    assert_eq!(rig.calls("toy-hub"), calls);
}

#[test]
fn stop_releases_and_ends() {
    let (rig, mut bench) = hub();
    bench.mailbox.set_mode(Mode::Stop);
    assert_eq!(bench.worker.turn(bench.now), None);
    assert_eq!(rig.hardware("toy-hub").mode, 1);
    assert!(!marker(&rig, "toy-hub"));
}

#[test]
fn a_device_that_was_unplugged_is_found_again_on_another_node() {
    let (mut rig, mut bench) = hub();
    run(&mut bench, 1);
    rig.unplug("toy-hub");
    run(&mut bench, 1);
    let status = bench.status("toy-hub");
    assert_eq!(status.state, State::Failed);
    assert!(status.error.unwrap().contains("gone"));
    run(&mut bench, 10);
    rig.plug("toy-hub", "/fake/elsewhere");
    run(&mut bench, 5);
    assert_eq!(bench.state("toy-hub"), State::Running);
    assert_eq!(duties(&rig), [60, 30]);
}

#[test]
fn two_devices_can_swap_their_nodes() {
    let rig = Rig::new(&["toy-hub", "toy-screen"]);
    let shared = rig.bench().shared;
    let place = |device: &str, node: &str| vec![found(device, node)];
    let (hub, screen) = ("/fake/toy-hub", "/fake/toy-screen");
    assert!(shared.claim("toy-hub", place("toy-hub", hub)).is_some());
    assert!(
        shared
            .claim("toy-screen", place("toy-screen", screen))
            .is_some()
    );
    assert!(shared.claim("toy-hub", place("toy-hub", screen)).is_some());
    assert!(
        shared
            .claim("toy-screen", place("toy-screen", hub))
            .is_some()
    );
    // An equal one cannot have the same node.
    assert!(
        shared
            .claim("toy-hub-2", place("toy-hub", screen))
            .is_none()
    );
}

#[test]
fn a_device_that_does_not_start_is_tried_three_times() {
    let rig = Rig::new(&["toy-hub"]);
    rig.hardware("toy-hub").broken = vec![2];
    let mut bench = rig.bench();
    bench.pass(20 * SECOND);
    let status = bench.status("toy-hub");
    assert_eq!(status.state, State::Failed);
    assert!(status.error.unwrap().contains("did not start"));
    assert_eq!(rig.hardware("toy-hub").mode, 1);
    let calls = rig.calls("toy-hub");
    bench.pass(20 * SECOND);
    assert_eq!(rig.calls("toy-hub"), calls);
}

/// The time of a turn is from its beginning, and a failed start can take seconds.
#[test]
fn a_device_rests_after_a_failed_start_however_long_that_took() {
    let rig = Rig::new(&["toy-hub"]);
    rig.hardware("toy-hub").broken = vec![2];
    let mut bench = rig.bench();
    std::thread::sleep(Duration::from_millis(20));
    bench.worker.turn(bench.now);
    assert_eq!(bench.state("toy-hub"), State::Failed);
    let calls = rig.calls("toy-hub");
    bench.worker.turn(bench.now + 3 * SECOND);
    assert_eq!(rig.calls("toy-hub"), calls);
    bench.worker.turn(bench.now + 4 * SECOND);
    assert!(rig.calls("toy-hub") > calls);
}

#[test]
fn a_graphics_card_is_left_alone_after_the_first_failure() {
    let rig = Rig::new(&["toy-card"]);
    let mut bench = rig.bench();
    bench.settle();
    assert_eq!(bench.state("toy-card"), State::Running);
    bench.mailbox.post_frame("toy-card", vec![Rgb::BLACK]);
    rig.unplug("toy-card");
    bench.pass(SECOND);
    assert_eq!(bench.state("toy-card"), State::Failed);
    let mut rig = rig;
    rig.plug("toy-card", "/fake/toy-card");
    // Neither time, nor sleep, nor a new configuration opens it again.
    rig.configure("[devices.toy-card]\nenabled = true\n[devices.toy-hub]");
    bench.shared.reload().unwrap();
    bench.pass(20 * SECOND);
    bench.mailbox.set_mode(Mode::Released);
    bench.settle();
    bench.mailbox.set_mode(Mode::Run);
    bench.pass(20 * SECOND);
    assert_eq!(rig.calls("toy-card"), 0);
}

#[test]
fn devices_that_are_not_enabled_are_not_opened() {
    let rig = Rig::new(&["toy-hub", "toy-light"]);
    rig.configure("[devices.toy-hub]\nenabled = false");
    let mut bench = rig.bench();
    bench.pass(5 * SECOND);
    for device in ["toy-hub", "toy-light"] {
        assert_eq!(bench.state(device), State::Disabled);
        assert_eq!(rig.calls(device), 0);
    }
    rig.configure(CONFIG);
    bench.shared.reload().unwrap();
    bench.settle();
    assert_eq!(bench.state("toy-hub"), State::Running);
    rig.configure("");
    bench.shared.reload().unwrap();
    bench.settle();
    assert_eq!(bench.state("toy-hub"), State::Disabled);
    assert_eq!(rig.hardware("toy-hub").mode, 1);
}

#[cfg(unix)]
#[test]
fn nothing_starts_beside_another_tool() {
    let rig = Rig::new(&["toy-hub"]);
    let mut bench = rig.bench();
    std::fs::create_dir(rig.path("proc/7")).unwrap();
    std::fs::write(rig.path("proc/7/comm"), "OpenLinkHub\n").unwrap();
    bench.settle();
    let error = bench.status("toy-hub").error.unwrap();
    assert!(error.contains("OpenLinkHub is running"), "{error}");
    assert_eq!(rig.calls("toy-hub"), 0);
}

#[test]
fn broken_lights_do_not_stop_the_pump() {
    let (rig, mut bench) = hub();
    rig.hardware("toy-hub").broken = vec![3];
    for _ in 0..20 {
        bench.mailbox.post_frame("toy-hub", vec![Rgb::BLACK; 3]);
        run(&mut bench, 1);
    }
    let status = bench.status("toy-hub");
    assert_eq!(status.state, State::Running);
    assert!(status.error.unwrap().contains("lights are off"));
    assert_eq!(duties(&rig), [60, 30]);
}

#[test]
fn speeds_go_first_and_frames_keep_their_distance() {
    let (rig, mut bench) = hub();
    let frame = |red| vec![Rgb::new(red, 0, 0); 3];
    bench.mailbox.post_frame("toy-hub", frame(1));
    bench.post(70.0, 40.0);
    bench.worker.turn(bench.now);
    assert_eq!(duties(&rig), [70, 40]);
    assert!(rig.hardware("toy-hub").leds.is_empty(), "lights are next");
    bench.settle();
    assert_eq!(rig.hardware("toy-hub").leds[0], 1);
    bench.mailbox.post_frame("toy-hub", frame(2));
    bench.mailbox.post_frame("toy-hub", frame(3));
    bench.settle();
    assert_eq!(rig.hardware("toy-hub").leds[0], 1, "too early");
    bench.pass(Duration::from_millis(100));
    assert_eq!(rig.hardware("toy-hub").leds[0], 3);
}

#[test]
fn a_bad_picture_is_not_the_fault_of_the_screen() {
    let rig = Rig::new(&["toy-screen"]);
    let mut bench = rig.bench();
    bench.settle();
    let show = |bench: &mut Bench, red| {
        let settings = ScreenSettings {
            brightness: 40,
            rotation: 1,
        };
        let picture = Clip::from(Frame::solid(4, 4, Rgb::new(red, 0, 0)));
        let canvas = Canvas {
            size: (4, 4),
            picture: Some((Arc::new(picture), 0)),
            ..Canvas::default()
        };
        bench
            .mailbox
            .post_picture("toy-screen", Some(Picture { settings, canvas }));
        bench.pass(SECOND);
    };
    for _ in 0..8 {
        show(&mut bench, 13);
    }
    let status = bench.status("toy-screen");
    assert_eq!(status.state, State::Running);
    assert!(status.error.unwrap().contains("too large"));
    show(&mut bench, 20);
    assert_eq!(rig.hardware("toy-screen").pictures, [20]);
    assert_eq!(rig.hardware("toy-screen").settings, [40, 1]);
}

fn frame(bench: &Bench, device: &str, red: u8) -> Vec<Rgb> {
    let leds = bench
        .status(device)
        .zones
        .iter()
        .map(|z| z.leds)
        .sum::<u32>();
    vec![Rgb::new(red, 0, 0); leds as usize]
}

/// Two devices on one bus, where a frame takes as long as the pause between two of them.
#[test]
fn devices_on_one_bus_take_turns() {
    let rig = Rig::new(&["toy-light", "toy-hub"]);
    let mut bench = rig.bench();
    bench.settle();
    let mut seen = [0, 0];
    for red in 1..=10 {
        for device in ["toy-light", "toy-hub"] {
            bench.mailbox.post_frame(device, frame(&bench, device, red));
        }
        bench.now += Duration::from_millis(34);
        bench.worker.turn(bench.now);
        for (device, seen) in ["toy-light", "toy-hub"].iter().zip(&mut seen) {
            *seen += usize::from(rig.hardware(device).leds.first() == Some(&red));
        }
    }
    assert!(seen.iter().all(|n| *n >= 4), "{seen:?}");
}

/// Whatever the other devices of the bus have to do.
#[test]
fn speeds_go_before_the_lights_of_other_devices() {
    let rig = Rig::new(&["toy-light", "toy-hub"]);
    let mut bench = rig.bench();
    bench.settle();
    bench.pass(Duration::from_millis(100));
    let light = frame(&bench, "toy-light", 9);
    bench.mailbox.post_frame("toy-light", light);
    bench.post(70.0, 40.0);
    bench.worker.turn(bench.now);
    assert_eq!(duties(&rig), [70, 40]);
    assert!(rig.hardware("toy-light").leds.is_empty());
    bench.settle();
    assert_eq!(rig.hardware("toy-light").leds.first(), Some(&9));
}
