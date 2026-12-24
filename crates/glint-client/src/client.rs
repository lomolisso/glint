use std::fmt::Write as _;
use std::io::{self, BufReader, ErrorKind};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
#[cfg(windows)]
use uds_windows::UnixStream;

#[cfg(windows)]
use crate::LOG;
use crate::SOCKET;
use crate::types::{Device, Look, NewValue, Setting};
use crate::wire::{self, Call, Reply};

/// Taking control of every device can take several seconds.
const TIMEOUT: Duration = Duration::from_secs(30);

/// Each message says what to do next.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[cfg_attr(
        unix,
        error(
            "the glint daemon is not running: nothing listens on {0}\n\
             Start it with `sudo systemctl start glintd`. If it stops again, `journalctl -u glintd` says why."
        )
    )]
    #[cfg_attr(
        windows,
        error(
            "the glint daemon is not running: nothing listens on {0}\n\
             Start it with `sc.exe start glintd` as administrator. If it stops again, {LOG} says why."
        )
    )]
    NotRunning(PathBuf),
    #[cfg_attr(
        unix,
        error(
            "no access to {0}\n\
             Join the group `glint` with `sudo usermod -aG glint $USER`, then log out and in again."
        )
    )]
    #[cfg_attr(
        windows,
        error(
            "no access to {0}\n\
             Join the group `glint` with `net localgroup glint %USERNAME% /add` as administrator, \
             then sign out and in again."
        )
    )]
    NoAccess(PathBuf),
    #[error("no device is called `{0}`. `glint status` lists the names.")]
    NoSuchDevice(String),
    #[cfg_attr(
        unix,
        error(
            "only root may do this, because it changes cooling or wears out memory. Use `sudo`."
        )
    )]
    #[cfg_attr(
        windows,
        error(
            "only an administrator may do this, because it changes cooling or wears out memory. \
             Use a terminal opened with \"Run as administrator\"."
        )
    )]
    NotAllowed,
    /// The daemon refused the request and changed nothing.
    #[error("{0}")]
    Invalid(String),
    #[cfg_attr(
        unix,
        error(
            "the glint daemon did not answer in time. `journalctl -u glintd` shows what it is doing."
        )
    )]
    #[cfg_attr(
        windows,
        error("the glint daemon did not answer in time. {LOG} shows what it is doing.")
    )]
    Timeout,
    #[cfg_attr(
        unix,
        error(
            "the glint daemon closed the connection. Try again, `journalctl -u glintd` may say why."
        )
    )]
    #[cfg_attr(
        windows,
        error("the glint daemon closed the connection. Try again, {LOG} may say why.")
    )]
    Closed,
    #[error(
        "the glint daemon does not understand this client ({0})\n\
         Use the same version of both, and restart the daemon after an update."
    )]
    Mismatch(String),
    #[error("cannot talk to the glint daemon: {0}")]
    Io(io::Error),
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            // What a blocking socket reports when its time limit is over.
            ErrorKind::WouldBlock | ErrorKind::TimedOut => Error::Timeout,
            ErrorKind::BrokenPipe | ErrorKind::ConnectionReset => Error::Closed,
            ErrorKind::InvalidData => Error::Mismatch(e.to_string()),
            _ => Error::Io(e),
        }
    }
}

type Result<T> = std::result::Result<T, Error>;

/// `GLINT_SOCKET` if it is set, else [`SOCKET`].
pub fn socket() -> PathBuf {
    std::env::var_os("GLINT_SOCKET").map_or_else(|| SOCKET.into(), PathBuf::from)
}

/// A connection to the daemon. Every call waits for the answer.
#[derive(Debug)]
pub struct Client {
    stream: BufReader<UnixStream>,
}

#[derive(Deserialize)]
struct Devices {
    devices: Vec<Device>,
}

#[derive(Deserialize)]
struct Settings {
    settings: Vec<Setting>,
}

impl Client {
    /// Connects to [`socket`].
    pub fn connect() -> Result<Self> {
        Self::connect_to(&socket())
    }

    pub fn connect_to(path: &Path) -> Result<Self> {
        let stream = UnixStream::connect(path).map_err(|e| match e.kind() {
            ErrorKind::NotFound | ErrorKind::ConnectionRefused => Error::NotRunning(path.into()),
            ErrorKind::PermissionDenied => Error::NoAccess(path.into()),
            _ => Error::Io(e),
        })?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        Ok(Self {
            stream: BufReader::new(stream),
        })
    }

    /// Every device of the computer, unsupported ones included.
    pub fn devices(&mut self) -> Result<Vec<Device>> {
        let answer: Devices = self.call("GetDevices", Value::Null)?;
        Ok(answer.devices)
    }

    /// The devices once per second. Takes the connection, because the answers never end.
    pub fn watch(mut self) -> Result<Watch> {
        let call = Call {
            more: true,
            ..call("Watch", Value::Null)
        };
        wire::write(self.stream.get_mut(), &call)?;
        Ok(Watch {
            client: self,
            done: false,
        })
    }

    pub fn look(&mut self) -> Result<Look> {
        #[derive(Deserialize)]
        struct Answer {
            look: Look,
        }
        let answer: Answer = self.call("GetLook", Value::Null)?;
        Ok(answer.look)
    }

    /// Replaces the look. Nothing changes on an error.
    pub fn set_look(&mut self, look: &Look) -> Result<()> {
        self.command("SetLook", json!({ "look": look }))
    }

    /// Shows one color per LED, all zones in a row, until this connection closes or a look is set.
    /// Does not wait, so the daemon cannot report a mistake.
    pub fn set_frame(&mut self, device: &str, colors: &[[u8; 3]]) -> Result<()> {
        let mut hex = String::with_capacity(colors.len() * 6);
        for byte in colors.as_flattened() {
            let _ = write!(hex, "{byte:02x}");
        }
        let call = Call {
            oneway: true,
            ..call("SetFrame", json!({ "device": device, "colors": hex }))
        };
        Ok(wire::write(self.stream.get_mut(), &call)?)
    }

    /// Gives control of all devices back to them. Only for root, like the next two.
    pub fn release(&mut self) -> Result<()> {
        self.command("Release", Value::Null)
    }

    /// Takes control again.
    pub fn resume(&mut self) -> Result<()> {
        self.command("Resume", Value::Null)
    }

    /// Makes the daemon read its configuration file again. Nothing changes on an error.
    pub fn reload(&mut self) -> Result<()> {
        self.command("Reload", Value::Null)
    }

    /// Starts to write a picture into the memory of a panel. See `storing` of the device for the end.
    pub fn store_picture(&mut self, device: &str, picture: &str) -> Result<()> {
        let parameters = json!({ "device": device, "picture": picture });
        self.command("StorePicture", parameters)
    }

    /// What can be chosen on a device besides lights, speeds and pictures.
    pub fn settings(&mut self, device: &str) -> Result<Vec<Setting>> {
        let answer: Settings = self.call("GetSettings", json!({ "device": device }))?;
        Ok(answer.settings)
    }

    /// Changes settings and returns all of them. `store` allows to change those that the device keeps,
    /// which is only for root.
    pub fn set_settings(
        &mut self,
        device: &str,
        values: &[NewValue],
        store: bool,
    ) -> Result<Vec<Setting>> {
        let parameters = json!({ "device": device, "values": values, "store": store });
        let answer: Settings = self.call("SetSettings", parameters)?;
        Ok(answer.settings)
    }

    fn command(&mut self, method: &str, parameters: Value) -> Result<()> {
        self.call::<Value>(method, parameters).map(drop)
    }

    fn call<T: DeserializeOwned>(&mut self, method: &str, parameters: Value) -> Result<T> {
        wire::write(self.stream.get_mut(), &call(method, parameters))?;
        self.answer().map(|(answer, _)| answer)
    }

    /// One answer, and whether more follow.
    fn answer<T: DeserializeOwned>(&mut self) -> Result<(T, bool)> {
        let reply: Reply = wire::read(&mut self.stream)?.ok_or(Error::Closed)?;
        if let Some(name) = reply.error {
            return Err(error(&name, &reply.parameters));
        }
        let answer =
            serde_json::from_value(reply.parameters).map_err(|e| Error::Mismatch(e.to_string()))?;
        Ok((answer, reply.continues))
    }
}

fn call(method: &str, parameters: Value) -> Call {
    Call {
        method: format!("dev.glint.Control.{method}"),
        parameters,
        oneway: false,
        more: false,
    }
}

fn error(name: &str, parameters: &Value) -> Error {
    let text = |key: &str| parameters[key].as_str().unwrap_or("no details").to_string();
    match name {
        "dev.glint.Control.NoSuchDevice" => Error::NoSuchDevice(text("device")),
        "dev.glint.Control.NotAllowed" => Error::NotAllowed,
        "dev.glint.Control.NoAccess" => Error::NoAccess(socket()),
        "dev.glint.Control.Invalid" => Error::Invalid(text("message")),
        other => Error::Mismatch(other.into()),
    }
}

/// See [`Client::watch`]. Ends after an error.
#[derive(Debug)]
pub struct Watch {
    client: Client,
    done: bool,
}

impl Iterator for Watch {
    type Item = Result<Vec<Device>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let answer = self.client.answer::<Devices>();
        self.done = !matches!(answer, Ok((_, true)));
        Some(answer.map(|(answer, _)| answer.devices))
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::net::UnixListener;
    use std::thread::{self, JoinHandle};

    #[cfg(windows)]
    use uds_windows::UnixListener;

    use super::*;
    use crate::interface::Interface;

    /// Answers one connection with the given replies, then returns the calls it got.
    fn server(replies: Vec<Reply>) -> (Client, JoinHandle<Vec<Call>>) {
        let dir = tempdir();
        let path = dir.join("glint.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let client = Client::connect_to(&path).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        let calls = thread::spawn(move || {
            let mut stream = BufReader::new(listener.accept().unwrap().0);
            let mut replies = replies.into_iter().peekable();
            let mut calls = Vec::new();
            while let Some(call) = wire::read::<Call>(&mut stream).unwrap() {
                let (more, oneway) = (call.more, call.oneway);
                calls.push(call);
                while !oneway && let Some(reply) = replies.next() {
                    wire::write(stream.get_mut(), &reply).unwrap();
                    if !more {
                        break;
                    }
                }
                if replies.peek().is_none() && !oneway {
                    break;
                }
            }
            calls
        });
        (client, calls)
    }

    fn tempdir() -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("glint-client-{}-{n}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    fn good(parameters: Value) -> Reply {
        Reply {
            parameters,
            ..Reply::default()
        }
    }

    /// Calls every method against answers made from the interface file, and checks each call
    /// against the same file.
    #[test]
    fn every_method_follows_the_interface() {
        let interface = Interface::read();
        let answers = |method: &str| good(interface.example(&interface.methods[method].output));
        let order = [
            "GetDevices",
            "GetLook",
            "SetLook",
            "Release",
            "Resume",
            "Reload",
            "StorePicture",
            "GetSettings",
            "SetSettings",
            "Watch",
        ];
        let (mut client, calls) = server(order.map(answers).to_vec());

        assert_eq!(client.devices().unwrap().len(), 1);
        let look = client.look().unwrap();
        client
            .set_frame("a", &[[0x8c, 0x16, 0x25], [0, 1, 2]])
            .unwrap();
        client.set_look(&look).unwrap();
        client.release().unwrap();
        client.resume().unwrap();
        client.reload().unwrap();
        client.store_picture("card", "/a.gif").unwrap();
        assert_eq!(client.settings("mouse").unwrap().len(), 1);
        let value = NewValue {
            name: "dpi".into(),
            value: "800".into(),
        };
        client.set_settings("mouse", &[value], true).unwrap();
        assert_eq!(client.watch().unwrap().count(), 1);

        let calls = calls.join().unwrap();
        let mut names = Vec::new();
        for call in &calls {
            let name = call.method.strip_prefix("dev.glint.Control.").unwrap();
            let input = &interface.methods[name].input;
            let parameters = match &call.parameters {
                Value::Null => json!({}),
                other => other.clone(),
            };
            interface.check(&parameters, input).unwrap();
            assert_eq!(call.more, name == "Watch");
            assert_eq!(call.oneway, name == "SetFrame");
            names.push(name);
        }
        names.sort_unstable();
        assert_eq!(names, interface.methods.keys().collect::<Vec<_>>());
        let frame = calls.iter().find(|c| c.oneway).unwrap();
        assert_eq!(frame.parameters["colors"], "8c1625000102");
    }

    #[test]
    fn watch_goes_on_until_the_last_answer() {
        let answer = |continues| Reply {
            continues,
            ..good(json!({ "devices": [] }))
        };
        let (client, _calls) = server(vec![answer(true), answer(true), answer(false)]);
        let all: Vec<_> = client.watch().unwrap().map(Result::unwrap).collect();
        assert_eq!(all.len(), 3);
    }

    #[test]
    fn watch_reports_a_lost_daemon_once() {
        let (client, _calls) = server(vec![Reply {
            continues: true,
            ..good(json!({ "devices": [] }))
        }]);
        let all: Vec<_> = client.watch().unwrap().collect();
        assert!(
            matches!(all[..], [Ok(_), Err(Error::Closed)]),
            "got {all:?}"
        );
    }

    #[test]
    fn errors_keep_their_meaning() {
        let failure = |name: &str, parameters| Reply {
            error: Some(name.into()),
            ..good(parameters)
        };
        let (mut client, _calls) = server(vec![
            failure(
                "dev.glint.Control.Invalid",
                json!({ "message": "no zone `x`" }),
            ),
            failure("dev.glint.Control.NoSuchDevice", json!({ "device": "y" })),
            failure("org.varlink.service.MethodNotFound", json!({})),
            good(json!({ "devices": "none" })),
        ]);
        let invalid = client.set_look(&Look::default()).unwrap_err();
        assert!(matches!(&invalid, Error::Invalid(m) if m == "no zone `x`"));
        assert!(matches!(client.reload(), Err(Error::NoSuchDevice(d)) if d == "y"));
        assert!(matches!(client.resume(), Err(Error::Mismatch(_))));
        assert!(matches!(client.devices(), Err(Error::Mismatch(_))));
    }

    #[test]
    fn a_missing_or_dead_socket_means_not_running() {
        let dir = tempdir();
        let path = dir.join("glint.sock");
        let connect = || Client::connect_to(&path).unwrap_err();
        assert!(matches!(connect(), Error::NotRunning(_)));
        drop(UnixListener::bind(&path).unwrap());
        assert!(matches!(connect(), Error::NotRunning(_)));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
