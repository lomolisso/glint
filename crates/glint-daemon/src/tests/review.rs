//! Mistakes that a review found.

use std::fs;
use std::io::Write;
use std::os::unix::net::UnixListener;
use std::time::{Duration, Instant};

use glint_client::types::{Look, Screen, State};

use super::rig::{CONFIG, Rig};
use crate::cooling::Cooling;
use crate::mailbox::Mode;

const SECOND: Duration = Duration::from_secs(1);

/// Node numbers are given again, so another device can be where the hub was.
#[test]
fn an_enabled_device_is_looked_up_first() {
    let mut rig = Rig::new(&["toy-hub"]);
    rig.configure("[devices.toy-hub]\nenabled = false");
    let mut bench = rig.bench();
    bench.settle();
    rig.unplug("toy-hub");
    rig.plug("other", "/fake/toy-hub");
    rig.configure(CONFIG);
    bench.shared.reload().unwrap();
    bench.settle();
    let h = rig.hardware("other");
    assert_eq!(
        (h.mode, h.duties.len()),
        (0, 0),
        "a foreign device got hub commands"
    );
}

#[test]
fn a_second_start_looks_the_device_up_again() {
    let mut rig = Rig::new(&["toy-hub"]);
    rig.hardware("toy-hub").broken = vec![1, 2];
    let mut bench = rig.bench();
    bench.settle();
    rig.unplug("toy-hub");
    rig.plug("other", "/fake/toy-hub");
    bench.pass(4 * SECOND);
    let h = rig.hardware("other");
    assert_eq!(
        (h.mode, h.duties.len()),
        (0, 0),
        "a foreign device got hub commands"
    );
}

#[test]
fn a_reload_gives_another_chance() {
    let rig = Rig::new(&["toy-hub"]);
    let mut bench = rig.bench();
    fs::create_dir(rig.path("proc/7")).unwrap();
    fs::write(rig.path("proc/7/comm"), "OpenLinkHub\n").unwrap();
    bench.settle();
    fs::remove_dir_all(rig.path("proc/7")).unwrap();
    bench.shared.reload().unwrap();
    bench.pass(20 * SECOND);
    assert_eq!(bench.state("toy-hub"), State::Running);
}

/// A control step that is reading a slow sensor while the computer sleeps and wakes.
#[test]
fn speeds_from_before_a_sleep_are_dropped() {
    let rig = Rig::new(&["toy-hub"]);
    rig.configure(
        r#"
[devices.toy-hub]
enabled = true
roles.fan = "fan"
cooling.pump.curve = { curve = [[20, 50], [40, 60]], sources = [{ hwmon = { driver = "slow", label = "temp1", kind = "cpu" } }] }
cooling.fan.curve = { curve = [[20, 30], [40, 70]], sources = [{ device = { device = "toy-hub", sensor = 0 } }] }
"#,
    );
    let mut bench = rig.bench();
    let chip = rig.path("sys/class/hwmon/hwmon0");
    fs::create_dir_all(&chip).unwrap();
    fs::write(chip.join("name"), "slow\n").unwrap();
    let fifo = chip.join("temp1_input");
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU).unwrap();
    bench.settle();
    bench.pass(SECOND);
    let mut cooling = Cooling::new(bench.shared.clone());
    let (send, done) = std::sync::mpsc::channel();
    let t = std::thread::spawn(move || {
        cooling.step();
        send.send(()).unwrap();
    });
    // Opens only when the step is at the sensor.
    let mut writer = fs::OpenOptions::new().write(true).open(&fifo).unwrap();
    bench.mailbox.set_mode(Mode::Released);
    bench.settle();
    rig.hardware("toy-hub").celsius = 70; // hot after the sleep
    bench.mailbox.set_mode(Mode::Run);
    bench.worker.turn(bench.now); // resumed
    writer.write_all(b"30000\n").unwrap();
    drop(writer);
    done.recv_timeout(5 * SECOND).unwrap();
    t.join().unwrap();
    bench.settle();
    let d = rig.hardware("toy-hub").duties.clone();
    assert_eq!(d[&1], 100, "coolant at 70 C, never read since the wake-up");
}

#[test]
fn special_files_are_not_even_opened() {
    let rig = Rig::new(&[]);
    let bench = rig.bench();
    let path = rig.path("sock");
    let _l = UnixListener::bind(&path).unwrap();
    let look = Look {
        lights: vec![],
        screens: vec![Screen {
            device: "x".into(),
            picture: path.to_string_lossy().into(),
            brightness: None,
            rotation: None,
        }],
    };
    let error = bench
        .shared
        .scene
        .set(look, &bench.shared.board)
        .unwrap_err();
    assert!(
        error.contains("regular"),
        "open() was tried on a special file: {error}"
    );
}

#[test]
fn a_stall_stays_reported_after_a_restart() {
    let rig = Rig::new(&["toy-hub"]);
    let mut bench = rig.bench();
    bench.settle();
    rig.hardware("toy-hub").rpm = [0, 90];
    for _ in 0..7 {
        bench.post(60.0, 30.0);
        bench.pass(SECOND);
    }
    let before = bench.status("toy-hub").channels[0].stalled;
    let session = bench.shared.board.get("toy-hub").unwrap().session;
    rig.hardware("toy-hub").only_full_speed = true;
    bench.post(60.0, 40.0);
    let end = Instant::now() + SECOND;
    while bench.shared.board.get("toy-hub").unwrap().session == session {
        assert!(Instant::now() < end);
        bench.now += Duration::from_millis(50);
        bench.worker.turn(bench.now);
    }
    rig.hardware("toy-hub").only_full_speed = false;
    for _ in 0..10 {
        bench.post(60.0, 40.0);
        bench.pass(SECOND);
    }
    let s = bench.status("toy-hub");
    assert!(before && s.channels[0].stalled, "alarm lost");
}

/// The first hardware run failed here: no picture, so nothing had made the folder.
#[test]
fn a_look_is_stored_without_a_state_folder() {
    let rig = Rig::new(&[]);
    let bench = rig.bench();
    fs::remove_dir_all(rig.path("state")).unwrap();
    let scene = &bench.shared.scene;
    scene.set(Look::default(), &bench.shared.board).unwrap();
    assert!(rig.path("state/look.toml").exists());
}
