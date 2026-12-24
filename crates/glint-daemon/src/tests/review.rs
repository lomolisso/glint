//! Mistakes that a review found.

use std::fs;
use std::time::{Duration, Instant};

use glint_client::types::{Look, Screen, State};
use glint_core::session::Markers;

use super::rig::{CONFIG, Rig};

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

#[cfg(unix)]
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
#[cfg(unix)]
#[test]
fn speeds_from_before_a_sleep_are_dropped() {
    use std::io::Write;

    use crate::cooling::Cooling;
    use crate::mailbox::Mode;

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

#[cfg(unix)]
#[test]
fn special_files_are_not_even_opened() {
    use std::os::unix::net::UnixListener;

    let rig = Rig::new(&[]);
    let bench = rig.bench();
    let path = rig.path("sock");
    let _l = UnixListener::bind(&path).unwrap();
    let look = Look {
        lights: vec![],
        screens: vec![Screen {
            device: "x".into(),
            picture: Some(path.to_string_lossy().into()),
            brightness: None,
            rotation: None,
            orbit: None,
            gauges: vec![],
        }],
        panels: vec![],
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

/// A client could guess the contents of a file from the name of its copy.
#[test]
fn names_of_copies_tell_nothing() {
    let (a, b) = (Rig::new(&[]), Rig::new(&[]));
    let name = |rig: &Rig| {
        let bench = rig.bench();
        let path = rig.path("picture");
        fs::write(&path, "pin=4711").unwrap();
        bench
            .shared
            .scene
            .set(picture(&path), &bench.shared.board)
            .unwrap();
        let copy = bench.shared.scene.look().screens[0].picture.clone();
        std::path::PathBuf::from(copy.unwrap())
            .file_name()
            .map(ToOwned::to_owned)
    };
    assert_ne!(name(&a), name(&b));
}

fn picture(path: &std::path::Path) -> Look {
    let screen = Screen {
        device: "not-there".into(),
        picture: Some(path.to_string_lossy().into()),
        brightness: None,
        rotation: None,
        orbit: None,
        gauges: vec![],
    };
    Look {
        lights: vec![],
        screens: vec![screen],
        panels: vec![],
    }
}

#[cfg(unix)]
#[test]
fn files_of_the_kernel_are_refused() {
    let rig = Rig::new(&[]);
    let bench = rig.bench();
    for path in [
        "/proc/version",
        "/sys/kernel/uevent_seqnum",
        "/proc/self/root/proc/version",
    ] {
        let error = bench
            .shared
            .scene
            .set(picture(path.as_ref()), &bench.shared.board);
        assert!(error.unwrap_err().contains("not a regular file"), "{path}");
    }
}

/// Needs root, a user namespace is enough: `unshare --map-auto --map-root-user <test> --ignored`.
#[cfg(unix)]
#[test]
#[ignore]
fn pictures_are_read_with_the_rights_of_the_client() {
    use std::os::unix::fs::PermissionsExt;
    assert!(nix::unistd::geteuid().is_root());
    let rig = Rig::new(&[]);
    let bench = rig.bench();
    let mode = |path: &std::path::Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(rig.dir.path(), 0o755);
    let path = rig.path("picture");
    fs::write(&path, "x").unwrap();
    let set = |uid| {
        let user = crate::look::User { uid, gid: uid };
        bench
            .shared
            .scene
            .set_for(user, picture(&path), &bench.shared.board)
    };
    mode(&path, 0o600);
    assert!(set(1).unwrap_err().contains("Permission denied"));
    set(0).unwrap();
    mode(&path, 0o644);
    set(1).unwrap();
    mode(rig.dir.path(), 0o700);
    assert!(set(1).unwrap_err().contains("Permission denied"));
}

/// Two hubs with the same serial number, or two without one behind equal paths.
#[test]
fn equal_hubs_keep_their_own_nodes() {
    let mut rig = Rig::new(&[]);
    rig.plug("toy-hub", "/fake/a");
    rig.plug("toy-hub", "/fake/b");
    rig.configure("[devices.toy-hub]\nenabled = true\n[devices.toy-hub-2]\nenabled = true");
    let mut bench = rig.bench();
    bench.settle();
    assert_eq!(bench.state("toy-hub"), State::Running);
    assert_eq!(bench.state("toy-hub-2"), State::Running);
    let markers = Markers::new(rig.path("run/active")).unwrap();
    let node = |n| markers.read(n).unwrap().unwrap().node;
    assert_ne!(
        node("toy-hub"),
        node("toy-hub-2"),
        "two sessions on one hub, the other has none"
    );
}

#[test]
fn disabled_while_lost_then_enabled() {
    let mut rig = Rig::new(&["toy-hub"]);
    let mut bench = rig.bench();
    bench.settle();
    rig.unplug("toy-hub");
    bench.pass(Duration::from_secs(5));
    rig.configure("[devices.toy-hub]\nenabled = false");
    bench.shared.reload().unwrap();
    bench.pass(Duration::from_secs(5));
    assert_eq!(bench.state("toy-hub"), State::Disabled);
    rig.configure(super::rig::CONFIG);
    bench.shared.reload().unwrap();
    bench.pass(Duration::from_secs(5));
    let missing = bench.state("toy-hub");
    rig.plug("toy-hub", "/fake/else");
    bench.pass(Duration::from_secs(5));
    assert_eq!(bench.state("toy-hub"), State::Running);
    assert_eq!(missing, State::Failed, "shown while it is searched for");
}
