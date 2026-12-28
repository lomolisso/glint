//! The whole daemon with real threads, and what happens after a crash.

use std::fs;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use glint_client::types::State;
use glint_core::Rgb;

use super::rig::{CONFIG, Rig, eventually};
use crate::cooling::Cooling;
use crate::daemon::Daemon;
use crate::release::release;
use crate::shared::Event;

const ALL: [&str; 4] = ["toy-hub", "toy-screen", "toy-light", "toy-card"];

fn state(daemon: &Daemon, device: &str) -> State {
    daemon.shared.board.get(device).unwrap().device.state
}

fn start(rig: &Rig) -> Daemon {
    let daemon = Daemon::start(rig.system()).unwrap();
    for device in rig.hardware.keys() {
        eventually(device, || state(&daemon, device) == State::Running);
    }
    daemon
}

fn markers(rig: &Rig) -> usize {
    fs::read_dir(rig.path("run/active")).unwrap().count()
}

#[test]
fn speeds_follow_the_temperature_and_stop_releases_everything() {
    let rig = Rig::new(&ALL);
    let daemon = start(&rig);
    assert_eq!(markers(&rig), 4);
    // 30 C on the curve from 20 C at 30 percent to 40 C at 70 percent.
    let expected = [(0, 60), (1, 50)].into();
    eventually("the curve", || rig.hardware("toy-hub").duties == expected);
    daemon.events().send(Event::Stop).unwrap();
    daemon.supervise(|| ()).unwrap();
    for device in ["toy-hub", "toy-screen", "toy-light"] {
        assert_eq!(rig.hardware(device).mode, 1, "{device}");
    }
    assert_eq!(markers(&rig), 0);
}

#[test]
fn a_bad_temperature_means_full_speed() {
    let rig = Rig::new(&["toy-hub"]);
    let mut bench = rig.bench();
    let mut cooling = Cooling::new(bench.shared.clone());
    let mut fan = |celsius| {
        rig.hardware("toy-hub").celsius = celsius;
        bench.pass(Duration::from_secs(1));
        // The controller uses the real time, and the readings are new.
        bench.shared.board.update("toy-hub", |status| {
            status
                .readings
                .iter_mut()
                .for_each(|r| r.at = Instant::now());
        });
        cooling.step();
        bench.settle();
        rig.hardware("toy-hub").duties[&1]
    };
    assert_eq!(fan(30), 50);
    assert_eq!(fan(0), 100);
    assert_eq!([fan(30), fan(30), fan(30)], [100, 100, 50]);
}

#[test]
fn a_sensor_goes_by_name_or_number() {
    for (sensor, percent) in [
        ("\"coolant\"", 50),
        ("0", 50),
        ("\"colant\"", 100),
        ("1", 100),
    ] {
        let rig = Rig::new(&["toy-hub"]);
        rig.hardware("toy-hub").celsius = 30;
        rig.configure(&CONFIG.replace("\"coolant\"", sensor));
        let mut bench = rig.bench();
        bench.pass(Duration::from_secs(1));
        Cooling::new(bench.shared.clone()).step();
        bench.settle();
        assert_eq!(rig.hardware("toy-hub").duties[&1], percent, "{sensor}");
    }
}

#[test]
fn a_panic_releases_everything() {
    let rig = Rig::new(&ALL);
    let daemon = start(&rig);
    rig.hardware("toy-light").panics = vec![3];
    let light = daemon.shared.board.get("toy-light").unwrap();
    let mailbox = light.mailbox.unwrap();
    mailbox.post_frame("toy-light", vec![Rgb::BLACK]);
    let error = daemon.supervise(|| ()).unwrap_err().to_string();
    assert!(error.contains("/fake/toy-light"), "{error}");
    for device in ["toy-hub", "toy-screen", "toy-light"] {
        assert_eq!(rig.hardware(device).mode, 1, "{device}");
    }
}

#[test]
fn a_stuck_device_delays_no_other_and_stops_the_watchdog() {
    let rig = Rig::new(&ALL);
    let daemon = start(&rig);
    let shared = daemon.shared.clone();
    // The screen hangs in its next transfer for as long as this is locked.
    let stuck = rig.hardware("toy-screen");
    shared
        .board
        .get("toy-screen")
        .unwrap()
        .mailbox
        .unwrap()
        .post_picture(
            "toy-screen",
            Some(crate::mailbox::Picture {
                settings: glint_core::device::ScreenSettings {
                    brightness: 1,
                    rotation: 0,
                },
                canvas: glint_effects::canvas::Canvas {
                    size: (4, 4),
                    ..Default::default()
                },
            }),
        );
    let (sender, alive) = mpsc::channel();
    let events = daemon.events();
    thread::scope(|scope| {
        let main = scope.spawn(move || daemon.supervise(|| sender.send(()).unwrap()));
        rig.configure(&CONFIG.replace("fixed = 60", "fixed = 80"));
        shared.reload().unwrap();
        eventually("new speeds", || {
            rig.hardware("toy-hub").duties.get(&0) == Some(&80)
        });
        // A few signs of life can be left from before. A healthy daemon gives one per second.
        let signs = std::iter::from_fn(|| alive.recv_timeout(Duration::from_secs(2)).ok());
        let signs = signs.take(5).count();

        events.send(Event::Stop).unwrap();
        eventually("the release of the hub", || {
            rig.hardware("toy-hub").mode == 1
        });
        let still_stuck = stuck.mode == 2;
        drop(stuck);
        // Asserts come after the join, or a failure would wait for the daemon forever.
        main.join().unwrap().unwrap();
        assert!(still_stuck);
        assert!(signs < 5, "the watchdog would not notice");
    });
    assert_eq!(rig.hardware("toy-screen").mode, 1);
}

#[test]
fn release_and_resume_wait_for_the_devices() {
    use crate::mailbox::Mode;
    let rig = Rig::new(&ALL);
    let daemon = start(&rig);
    daemon.shared.change_mode(Mode::Released).unwrap();
    assert_eq!(rig.hardware("toy-hub").mode, 1);
    assert_eq!(markers(&rig), 0);
    daemon.shared.change_mode(Mode::Run).unwrap();
    assert_eq!(rig.hardware("toy-hub").mode, 2);
    rig.hardware("toy-light").broken = vec![1];
    let error = daemon.shared.change_mode(Mode::Released).unwrap_err();
    assert!(error.contains("toy-light: release failed"), "{error}");
}

#[test]
fn a_second_daemon_is_refused() {
    let rig = Rig::new(&["toy-hub"]);
    let _daemon = start(&rig);
    let error = Daemon::start(rig.system()).err().unwrap().to_string();
    assert!(error.contains("is running"), "{error}");
    let error = release(&rig.system()).unwrap_err().to_string();
    assert!(error.contains("is running"), "{error}");
    assert_eq!(rig.hardware("toy-hub").mode, 2);
}

#[test]
fn a_mistake_in_the_configuration_touches_no_device() {
    let rig = Rig::new(&["toy-hub"]);
    rig.configure("[devices.toy-hub]\nenabled = true\ncooling.heater.fixed = 1");
    let error = Daemon::start(rig.system()).err().unwrap().to_string();
    assert!(error.contains("no cooling channel `heater`"), "{error}");
    assert_eq!(rig.calls("toy-hub"), 0);
}

#[test]
fn a_configured_device_is_found_later() {
    let mut rig = Rig::new(&["toy-light"]);
    let daemon = start(&rig);
    let shared = daemon.shared.clone();
    let events = daemon.events();
    thread::scope(|scope| {
        let main = scope.spawn(|| daemon.supervise(|| ()));
        rig.plug("toy-hub", "/fake/toy-hub");
        shared.reload().unwrap();
        eventually("the hub runs", || {
            let hub = shared.board.get("toy-hub");
            hub.is_some_and(|h| h.running())
        });
        events.send(Event::Stop).unwrap();
        main.join().unwrap().unwrap();
    });
    assert_eq!(rig.hardware("toy-hub").mode, 1);
}

/// As if the process was killed: no thread ends its work and nothing is dropped.
fn crash(rig: &Rig) {
    let mut bench = rig.bench();
    bench.settle();
    std::mem::forget(bench);
}

#[test]
fn release_after_a_crash() {
    let rig = Rig::new(&ALL);
    crash(&rig);
    assert_eq!(markers(&rig), 4);
    let card = rig.calls("toy-card");
    // The marker is enough, the configuration does not count.
    rig.configure("broken");
    release(&rig.system()).unwrap();
    for device in ["toy-hub", "toy-screen", "toy-light"] {
        assert_eq!(rig.hardware(device).mode, 1, "{device}");
    }
    assert_eq!(rig.calls("toy-card"), card, "no way back, nothing is sent");
    assert_eq!(markers(&rig), 0);
    release(&rig.system()).unwrap();
}

#[test]
fn release_names_what_it_cannot_release() {
    let mut rig = Rig::new(&["toy-hub", "toy-light"]);
    crash(&rig);
    rig.unplug("toy-hub");
    let error = release(&rig.system()).unwrap_err().to_string();
    assert!(error.contains("toy-hub: the device on /fake/toy-hub"));
    assert_eq!(rig.hardware("toy-light").mode, 1, "the others are released");
    assert_eq!(markers(&rig), 1, "kept for another try");
    // Another node is not what the marker names.
    rig.plug("toy-hub", "/fake/elsewhere");
    assert!(release(&rig.system()).is_err());
    assert_eq!(rig.calls("toy-hub"), 0);
}

#[cfg(unix)]
#[test]
fn the_configuration_must_belong_to_the_owner() {
    use std::os::unix::fs::PermissionsExt;
    let rig = Rig::new(&[]);
    let path = rig.path("config.toml");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
    let error = rig.system().read_config().unwrap_err().to_string();
    assert!(error.contains("writable by root only"));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let mut system = rig.system();
    assert_eq!(system.read_config().unwrap().devices.len(), 5);
    system.protected = Box::new(|_| Ok(false));
    assert!(system.read_config().is_err());
    fs::remove_file(path).unwrap();
    assert!(system.read_config().unwrap().devices.is_empty());
}
