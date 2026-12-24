//! The API over its real socket.

use std::io::BufReader;

use glint_client::types::{Look, State};
use glint_client::wire::{self, Call, Reply};
use serde_json::{Value, json};

use super::rig::{Rig, eventually};
use crate::daemon::Daemon;
use crate::sys::UnixStream;

struct Client(BufReader<UnixStream>);

impl Client {
    fn new(rig: &Rig) -> Self {
        let stream = UnixStream::connect(rig.path("run/glint.sock")).unwrap();
        Self(BufReader::new(stream))
    }

    fn send(&mut self, method: &str, parameters: Value, oneway: bool, more: bool) {
        let call = Call {
            method: method.into(),
            parameters,
            oneway,
            more,
        };
        wire::write(self.0.get_mut(), &call).unwrap();
    }

    fn reply(&mut self) -> Reply {
        wire::read(&mut self.0).unwrap().unwrap()
    }

    fn call(&mut self, method: &str, parameters: Value) -> Reply {
        self.send(
            &format!("dev.glint.Control.{method}"),
            parameters,
            false,
            false,
        );
        self.reply()
    }
}

fn start(rig: &Rig) -> Daemon {
    let daemon = Daemon::start(rig.system()).unwrap();
    eventually("all devices run", || {
        let devices = daemon.shared.board.report();
        devices.iter().all(|d| d.state == State::Running)
    });
    daemon
}

#[test]
fn every_method_of_the_interface_file_is_served() {
    let rig = Rig::new(&["toy-hub"]);
    let _daemon = start(&rig);
    let mut client = Client::new(&rig);
    let names = glint_client::INTERFACE.lines();
    let names = names.filter_map(|l| l.strip_prefix("method ")?.split('(').next());
    let names: Vec<_> = names.collect();
    assert_eq!(names.len(), 11);
    for name in names {
        let parameters = match name {
            "SetLook" => json!({ "look": {} }),
            "SetFrame" => json!({ "device": "toy-hub", "colors": "000000000000000000" }),
            "StorePicture" => json!({ "device": "toy-hub", "picture": "/x" }),
            "GetSettings" => json!({ "device": "toy-hub" }),
            "SetSettings" => json!({ "device": "toy-hub", "values": [], "store": false }),
            _ => Value::Null,
        };
        let reply = client.call(name, parameters);
        let expected = match name {
            "Watch" => Some("org.varlink.service.ExpectedMore"),
            // It has no panel.
            "StorePicture" => Some("dev.glint.Control.Invalid"),
            _ => None,
        };
        assert_eq!(reply.error.as_deref(), expected, "{name}");
    }
}

#[test]
fn devices_and_looks_have_the_types_of_the_client() {
    let rig = Rig::new(&["toy-hub", "toy-screen", "other"]);
    let daemon = Daemon::start(rig.system()).unwrap();
    eventually("the devices run", || {
        let devices = daemon.shared.board.report();
        devices.iter().filter(|d| d.state == State::Running).count() == 2
    });
    let mut client = Client::new(&rig);
    let reply = client.call("GetDevices", json!({})).parameters;
    let devices: Vec<glint_client::types::Device> =
        serde_json::from_value(reply["devices"].clone()).unwrap();
    let states: Vec<_> = devices.iter().map(|d| (d.name.as_str(), d.state)).collect();
    assert_eq!(
        states,
        [
            ("toy-hub", State::Running),
            ("toy-screen", State::Running),
            ("unknown", State::Unsupported),
        ]
    );
    assert_eq!(devices[0].release.as_deref(), Some("command"));
    assert_eq!(devices[0].verification.as_deref(), Some("unverified"));
    assert_eq!(devices[1].screen, Some((4, 4)));
    let reply = client.call("GetLook", Value::Null).parameters;
    let look: Look = serde_json::from_value(reply["look"].clone()).unwrap();
    assert_eq!(look, Look::default());

    client.send("dev.glint.Control.Watch", Value::Null, false, true);
    for _ in 0..2 {
        let reply = client.reply();
        assert!(reply.continues && reply.parameters["devices"].is_array());
    }
}

#[test]
fn errors_have_names_and_frames_end_with_the_connection() {
    let rig = Rig::new(&["toy-light"]);
    let daemon = start(&rig);
    let mut client = Client::new(&rig);
    let mut error = |method, parameters| {
        let reply = client.call(method, parameters);
        (reply.error.unwrap_or_default(), reply.parameters)
    };
    let invalid = "dev.glint.Control.Invalid";
    let frame = |device: &str, colors: &str| json!({ "device": device, "colors": colors });
    assert_eq!(
        error("SetFrame", frame("none", "")),
        (
            "dev.glint.Control.NoSuchDevice".into(),
            json!({ "device": "none" })
        )
    );
    for colors in ["", "0000", "00000000000g", "zzzzzz", "é0000"] {
        assert_eq!(error("SetFrame", frame("toy-light", colors)).0, invalid);
    }
    assert_eq!(error("SetLook", json!({ "look": { "x": 1 } })).0, invalid);
    assert_eq!(
        error("Nope", Value::Null).0,
        "org.varlink.service.MethodNotFound"
    );
    rig.configure("nonsense");
    assert_eq!(error("Reload", Value::Null).0, invalid);
    assert!(
        !daemon.shared.config().devices.is_empty(),
        "nothing changed"
    );

    let frame = frame("toy-light", "010203");
    client.send("dev.glint.Control.SetFrame", frame, true, false);
    let info = "org.varlink.service.GetInfo";
    client.send(info, Value::Null, false, false);
    let reply = client.reply();
    assert_eq!(reply.parameters["product"], "glint", "no reply to oneway");
    eventually("the frame", || rig.hardware("toy-light").leds == [1, 2, 3]);
    drop(client);
    eventually("the end of the frames", || {
        daemon.shared.scene.current().2.is_empty()
    });
}

#[cfg(unix)]
#[test]
fn others_cannot_open_the_socket() {
    use std::os::unix::fs::PermissionsExt;
    let rig = Rig::new(&[]);
    let _daemon = start(&rig);
    let info = std::fs::metadata(rig.path("run/glint.sock")).unwrap();
    assert_eq!(info.permissions().mode() & 0o777, 0o660);
}

#[test]
fn settings_are_read_changed_and_backed_up() {
    let rig = Rig::new(&["toy-hub", "toy-screen"]);
    let _daemon = start(&rig);
    rig.hardware("toy-hub").chosen = [3, 4];
    let mut client = Client::new(&rig);
    let set = |values: &[(&str, &str)], store: bool| {
        let values = values.iter().map(|(n, v)| json!({ "name": n, "value": v }));
        json!({ "device": "toy-hub", "values": values.collect::<Vec<_>>(), "store": store })
    };
    let chosen = || rig.hardware("toy-hub").chosen;
    let original = rig.path("state/original-settings/toy-hub.toml");

    for (values, problem) in [
        (set(&[("group.kept", "9")], false), "has to be stored"),
        (set(&[("other", "9")], true), "not a setting"),
        (set(&[("now", "9"), ("group.kept", "x")], true), "no number"),
    ] {
        let reply = client.call("SetSettings", values);
        assert_eq!(reply.error.as_deref(), Some("dev.glint.Control.Invalid"));
        let message = reply.parameters["message"].as_str().unwrap();
        assert!(message.contains(problem), "{message}");
    }
    let missing = client.call("GetSettings", json!({ "device": "none" }));
    assert_eq!(
        missing.error.as_deref(),
        Some("dev.glint.Control.NoSuchDevice")
    );
    assert_eq!(chosen(), [3, 4]);

    let reply = client.call("SetSettings", set(&[("now", "5")], false));
    assert_eq!(reply.parameters["settings"][0]["value"], "5");
    assert!(!original.exists(), "nothing was stored");

    for value in ["6", "7"] {
        let reply = client.call("SetSettings", set(&[("group.kept", value)], true));
        assert_eq!(reply.parameters["settings"][1]["value"], value);
    }
    assert_eq!(chosen(), [5, 7]);
    let kept = std::fs::read_to_string(&original).unwrap();
    assert_eq!(kept, "[group]\nkept = \"4\"\n", "the first backup stays");

    let none = client.call("GetSettings", json!({ "device": "toy-screen" }));
    assert_eq!(none.parameters["settings"], json!([]));
}

#[test]
fn a_device_that_fails_during_a_change_gives_an_answer() {
    let rig = Rig::new(&["toy-light"]);
    let _daemon = start(&rig);
    let mut client = Client::new(&rig);
    rig.hardware("toy-light").broken = vec![14];
    let values = json!([{ "name": "now", "value": "1" }]);
    let values = json!({ "device": "toy-light", "values": values, "store": false });
    let reply = client.call("SetSettings", values);
    assert_eq!(reply.error.as_deref(), Some("dev.glint.Control.Invalid"));
    assert_eq!(reply.parameters["message"], "no answer in time");
}
