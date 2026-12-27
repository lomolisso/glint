//! Runs the program against a small fake daemon and a copy of sysfs.

#![cfg(unix)]

use std::fs;
use std::io::{BufReader, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::thread::{self, JoinHandle};

use glint_client::wire::{self, Call, Reply};
use serde_json::{Value, json};
use tempfile::TempDir;

fn glint(dir: &TempDir, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_glint"));
    command
        .args(args)
        .current_dir(dir)
        .env("GLINT_SOCKET", dir.path().join("glint.sock"))
        .env_remove("RUST_LOG")
        .env_remove("RUST_BACKTRACE")
        .stdin(Stdio::null());
    command
}

/// Exit code, output and errors, without the path of the temporary directory.
fn text(dir: &TempDir, output: &Output) -> String {
    let path = dir.path().to_str().unwrap();
    let read = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace(path, "<dir>");
    format!(
        "exit: {}\n--- stdout ---\n{}--- stderr ---\n{}",
        output.status.code().unwrap(),
        read(&output.stdout),
        read(&output.stderr)
    )
}

fn run(dir: &TempDir, args: &[&str]) -> String {
    text(dir, &glint(dir, args).output().unwrap())
}

/// Serves one client. `answer` gets each call and returns the replies to it.
fn daemon(
    dir: &TempDir,
    answer: impl Fn(&Call) -> Vec<Reply> + Send + 'static,
) -> JoinHandle<Vec<Call>> {
    let listener = UnixListener::bind(dir.path().join("glint.sock")).unwrap();
    thread::spawn(move || {
        let mut stream = BufReader::new(listener.accept().unwrap().0);
        let mut calls = Vec::new();
        while let Some(call) = wire::read::<Call>(&mut stream).unwrap() {
            for reply in answer(&call) {
                wire::write(stream.get_mut(), &reply).unwrap();
            }
            calls.push(call);
        }
        calls
    })
}

fn good(parameters: Value) -> Reply {
    Reply {
        parameters,
        ..Reply::default()
    }
}

fn devices() -> Value {
    json!({ "devices": [{
        "name": "hub", "model": "Bad \u{1b}[31mname", "state": "running",
        "zones": [{ "name": "pump", "leds": 29 }, { "name": "port 1", "leds": 34 }],
        "channels": [{
            "name": "pump", "role": "pump", "asked": false,
            "percent": 80, "rpm": 2400, "stalled": false,
        }],
        "sensors": [{ "name": "coolant", "celsius": 31.2 }],
    }] })
}

fn look() -> Value {
    json!({ "look": {
        "lights": [{ "effect": "rainbow", "order": [{ "device": "hub", "zone": "pump" }] }],
        "screens": [{ "device": "cap", "picture": "/a/b.png" }],
    } })
}

fn usual(call: &Call) -> Vec<Reply> {
    vec![match call.method.rsplit('.').next().unwrap() {
        "GetDevices" => good(devices()),
        "GetLook" => good(look()),
        _ => good(json!({})),
    }]
}

#[test]
fn a_missing_daemon_is_explained() {
    let dir = tempfile::tempdir().unwrap();
    insta::assert_snapshot!(run(&dir, &["status"]));
}

#[test]
fn a_refused_socket_is_explained() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("glint.sock");
    let _daemon = UnixListener::bind(&socket).unwrap();
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o000)).unwrap();
    // Root can always connect.
    if UnixStream::connect(&socket).is_err() {
        insta::assert_snapshot!(run(&dir, &["status"]));
    }
}

#[test]
fn a_refused_look_shows_the_reason() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("look.toml"), "").unwrap();
    daemon(&dir, |_| {
        vec![Reply {
            error: Some("dev.glint.Control.Invalid".into()),
            ..good(json!({ "message": "`hub`, zone `x`: no such zone" }))
        }]
    });
    insta::assert_snapshot!(run(&dir, &["look", "apply", "look.toml"]));
}

#[test]
fn status_is_a_table() {
    let dir = tempfile::tempdir().unwrap();
    daemon(&dir, usual);
    insta::assert_snapshot!(run(&dir, &["status"]));
}

#[test]
fn status_as_json_has_every_field() {
    let dir = tempfile::tempdir().unwrap();
    daemon(&dir, usual);
    let output = glint(&dir, &["status", "--json"]).output().unwrap();
    let read: Value = serde_json::from_slice(&output.stdout).unwrap();
    let sent = &devices()["devices"][0];
    for key in ["name", "model", "state", "zones", "channels", "sensors"] {
        assert_eq!(read[0][key], sent[key]);
    }
}

#[test]
fn watch_prints_every_answer() {
    let dir = tempfile::tempdir().unwrap();
    let server = daemon(&dir, |_| {
        let first = Reply {
            continues: true,
            ..good(devices())
        };
        vec![first, good(devices())]
    });
    let output = glint(&dir, &["status", "--watch", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&dir, &output));
    assert_eq!(output.stdout.iter().filter(|b| **b == b'\n').count(), 2);
    assert!(server.join().unwrap()[0].more);
}

#[test]
fn look_is_shown_as_a_look_file() {
    let dir = tempfile::tempdir().unwrap();
    daemon(&dir, usual);
    insta::assert_snapshot!(run(&dir, &["look", "show"]));
}

#[test]
fn color_fills_every_zone_and_keeps_the_screens() {
    let dir = tempfile::tempdir().unwrap();
    let server = daemon(&dir, usual);
    let output = glint(&dir, &["color", "8C1625"]).output().unwrap();
    assert!(output.status.success(), "{}", text(&dir, &output));
    let calls = server.join().unwrap();
    let set = calls.last().unwrap();
    assert_eq!(set.method, "dev.glint.Control.SetLook");
    let look = &set.parameters["look"];
    assert_eq!(look["screens"][0]["picture"], "/a/b.png");
    let light = json!([{
        "effect": "static", "colors": ["#8c1625"], "stops": [],
        "order": [{ "device": "hub", "zone": "pump" }, { "device": "hub", "zone": "port 1" }],
    }]);
    assert_eq!(look["lights"], light);
}

#[test]
fn control_commands_call_their_methods() {
    for (command, method) in [
        ("suspend", "Release"),
        ("resume", "Resume"),
        ("reload", "Reload"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = daemon(&dir, usual);
        let output = glint(&dir, &[command]).output().unwrap();
        assert!(output.status.success(), "{}", text(&dir, &output));
        let calls = server.join().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].method, format!("dev.glint.Control.{method}"));
    }
}

/// The LCD cap, as the kernel lists it.
fn sysfs(root: &Path) {
    let interface = root.join("devices/1-10.4:1.0");
    let hid = interface.join("0003:1B1C:0C33.0001");
    let class = hid.join("hidraw/hidraw7");
    fs::create_dir_all(&class).unwrap();
    fs::write(interface.join("bInterfaceNumber"), "00\n").unwrap();
    let uevent = "HID_ID=0003:00001B1C:00000C33\nHID_NAME=LCD Cap\nHID_UNIQ=SERIAL\n";
    fs::write(hid.join("uevent"), uevent).unwrap();
    fs::write(
        hid.join("report_descriptor"),
        [0x05, 0x0c, 0x09, 0x01, 0xa1, 0x01],
    )
    .unwrap();
    symlink(&hid, class.join("device")).unwrap();
    for dir in ["class/hidraw", "class/i2c-dev/i2c-0"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    symlink(&class, root.join("class/hidraw/hidraw7")).unwrap();
}

#[test]
fn scan_needs_no_daemon() {
    let dir = tempfile::tempdir().unwrap();
    sysfs(&dir.path().join("sys"));
    insta::assert_snapshot!(run(&dir, &["scan", "--sysfs", "sys"]));
}

#[test]
fn setup_writes_once_and_never_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    sysfs(&dir.path().join("sys"));
    let setup = || {
        let args = ["setup", "--sysfs", "sys", "--config", "etc/config.toml"];
        let mut child = glint(&dir, &args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"y\n").unwrap();
        text(&dir, &child.wait_with_output().unwrap())
    };
    let file = dir.path().join("etc/config.toml");
    insta::assert_snapshot!("setup_new", setup());
    let written = fs::read_to_string(&file).unwrap();
    assert!(written.contains("enabled = true\n"), "{written}");

    fs::write(&file, "mine").unwrap();
    insta::assert_snapshot!("setup_again", setup());
    assert_eq!(fs::read_to_string(&file).unwrap(), "mine");
}

#[test]
fn check_names_the_mistake() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("x.toml"), "schema = 2").unwrap();
    insta::assert_snapshot!(run(&dir, &["check", "x.toml"]));
}

#[test]
fn a_picture_is_stored_after_a_yes() {
    let dir = tempfile::tempdir().unwrap();
    let args = ["store", "card-lcd", "cat.gif"];
    insta::assert_snapshot!("store_without_an_answer", run(&dir, &args));

    let asked = std::sync::atomic::AtomicUsize::new(0);
    let daemon = daemon(&dir, move |call| {
        if call.method.ends_with("StorePicture") {
            return vec![good(json!({}))];
        }
        let storing = match asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
            0 => json!(40),
            _ => Value::Null,
        };
        let mut devices = devices();
        devices["devices"][0]["name"] = json!("card-lcd");
        devices["devices"][0]["storing"] = storing;
        vec![good(devices)]
    });
    let output = run(&dir, &[&args[..], &["--yes"]].concat());
    insta::assert_snapshot!("store", output);
    let calls = daemon.join().unwrap();
    assert_eq!(calls.len(), 3);
    let picture = dir.path().join("cat.gif");
    assert_eq!(
        calls[0].parameters,
        json!({ "device": "card-lcd", "picture": picture.to_str().unwrap() })
    );
}

/// Runs `settings` against a mouse. Returns the output and what was set.
fn settings(args: &[&str]) -> (String, Option<Value>) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("new.toml"),
        "dpi = 1600\n[profile-1]\nname = \"Work\"\n[profile-1.button]\nback = \"key ctrl+c\"\n",
    )
    .unwrap();
    let daemon = daemon(&dir, |_| {
        let setting = |name: &str, value: &str, stored: bool| json!({ "name": name, "value": value, "stored": stored, "accepts": "some text" });
        vec![good(json!({ "settings": [
            setting("dpi", "800", false),
            setting("profile-1.name", "Work", true),
            setting("profile-1.button.back", "mouse-back", true),
            setting("startup-effect", "yes", true),
        ] }))]
    });
    let output = run(&dir, &[&["settings", "mouse"], args].concat());
    let mut calls = daemon.join().unwrap();
    assert!(calls[0].method.ends_with("GetSettings"));
    let set = calls.split_off(1).pop().map(|call| call.parameters);
    (output, set)
}

#[test]
fn settings_are_shown() {
    let shown = [&[][..], &["profile-1"], &["nope"]].map(|args| {
        let (output, set) = settings(args);
        assert_eq!(set, None);
        output
    });
    insta::assert_snapshot!(shown.join("\n"));
}

#[test]
fn settings_change_after_a_yes_if_the_device_keeps_them() {
    let (live, set) = settings(&["dpi=1600", "profile-1.name=Work"]);
    let expected = json!([{ "name": "dpi", "value": "1600" }]);
    let set = set.unwrap();
    assert_eq!((&set["values"], &set["store"]), (&expected, &json!(false)));

    let (unanswered, set) = settings(&["--file", "new.toml"]);
    assert_eq!(set, None);
    let (stored, set) = settings(&["--file", "new.toml", "--yes"]);
    let set = set.unwrap();
    assert_eq!(set["store"], json!(true));
    assert_eq!(set["values"].as_array().unwrap().len(), 2);

    let (same, set) = settings(&["dpi=800"]);
    assert_eq!(set, None);
    let (mixed, set) = settings(&["dpi=800", "startup-effect"]);
    assert_eq!(set, None);
    insta::assert_snapshot!([live, unanswered, stored, same, mixed].join("\n"));
}
