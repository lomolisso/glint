//! The API: Varlink on a Unix socket, one thread per client.

use std::fs;
use std::io::{self, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use glint_client::types::{Look, State};
use glint_client::wire::{self, Call, Reply};
use glint_core::Rgb;
use nix::unistd::{Group, chown};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::mailbox::Mode;
use crate::shared::{Shared, led_count};
use crate::threads;

const INTERFACE: &str = "dev.glint.Control";
const SERVICE: &str = "org.varlink.service";
/// Members of this group may use the API.
const GROUP: &str = "glint";
const MAX_CLIENTS: usize = 32;
/// A silent client is disconnected after this time.
const IDLE: Duration = Duration::from_secs(600);
/// A client that does not read its replies is disconnected after this time.
const SEND: Duration = Duration::from_secs(5);
const WATCH: Duration = Duration::from_secs(1);

/// Creates the socket, for root and the group. The caller holds the lock, so an existing socket
/// is a leftover.
pub fn listen(path: &Path) -> io::Result<UnixListener> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(path)?;
    match Group::from_name(GROUP) {
        Ok(Some(group)) if nix::unistd::geteuid().is_root() => {
            chown(path, None, Some(group.gid))?;
        }
        _ => tracing::warn!("no group `{GROUP}`, only root can use the API"),
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
    Ok(listener)
}

/// Accepts clients until the process ends.
pub fn serve(shared: &Arc<Shared>, listener: &UnixListener) {
    let clients = Arc::new(AtomicUsize::new(0));
    let mut connection = 0;
    for stream in listener.incoming() {
        if shared.stopping() {
            return;
        }
        let stream = match stream {
            Ok(stream) => stream,
            Err(error) => {
                tracing::warn!("client not accepted: {error}");
                shared.sleep(WATCH);
                continue;
            }
        };
        if clients.load(Ordering::SeqCst) >= MAX_CLIENTS {
            tracing::warn!("more than {MAX_CLIENTS} clients, one was turned away");
            continue;
        }
        clients.fetch_add(1, Ordering::SeqCst);
        connection += 1;
        let (shared, count) = (shared.clone(), clients.clone());
        let events = shared.events.clone();
        let client = move || {
            if let Err(error) = talk(&shared, connection, stream) {
                tracing::debug!("client {connection}: {error}");
            }
            shared.scene.end_connection(connection);
            count.fetch_sub(1, Ordering::SeqCst);
        };
        if let Err(error) = threads::spawn("client", events, client) {
            tracing::warn!("no thread for a client: {error}");
            clients.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// Answers the calls of one client in order.
fn talk(shared: &Shared, connection: u64, stream: UnixStream) -> io::Result<()> {
    stream.set_read_timeout(Some(IDLE))?;
    stream.set_write_timeout(Some(SEND))?;
    let mut input = BufReader::new(&stream);
    while let Some(call) = wire::read::<Call>(&mut input)? {
        if call.method == format!("{INTERFACE}.Watch") && call.more {
            while !shared.stopping() {
                let parameters = json!({ "devices": shared.board.report() });
                let reply = Reply {
                    parameters,
                    continues: true,
                    error: None,
                };
                wire::write(&mut &stream, &reply)?;
                shared.sleep(WATCH);
            }
            return Ok(());
        }
        let oneway = call.oneway;
        let reply = match answer(shared, connection, call) {
            Ok(parameters) => Reply {
                parameters,
                ..Reply::default()
            },
            Err(Failure { name, parameters }) => Reply {
                parameters,
                continues: false,
                error: Some(name),
            },
        };
        if !oneway {
            wire::write(&mut &stream, &reply)?;
        }
    }
    Ok(())
}

/// An error as Varlink sends it.
struct Failure {
    name: String,
    parameters: Value,
}

fn invalid(message: impl ToString) -> Failure {
    Failure {
        name: format!("{INTERFACE}.Invalid"),
        parameters: json!({ "message": message.to_string() }),
    }
}

fn service_error(name: &str, parameters: Value) -> Failure {
    Failure {
        name: format!("{SERVICE}.{name}"),
        parameters,
    }
}

fn read<T: for<'a> Deserialize<'a>>(parameters: Value) -> Result<T, Failure> {
    serde_json::from_value(parameters).map_err(invalid)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetLook {
    look: Look,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetFrame {
    device: String,
    colors: String,
}

#[derive(Deserialize)]
struct Description {
    interface: String,
}

fn answer(shared: &Shared, connection: u64, call: Call) -> Result<Value, Failure> {
    let (interface, method) = call.method.rsplit_once('.').unwrap_or_default();
    let nothing = json!({});
    match (interface, method) {
        (INTERFACE, "GetDevices") => Ok(json!({ "devices": shared.board.report() })),
        (INTERFACE, "Watch") => Err(service_error("ExpectedMore", nothing)),
        (INTERFACE, "GetLook") => Ok(json!({ "look": shared.scene.look() })),
        (INTERFACE, "SetLook") => {
            let SetLook { look } = read(call.parameters)?;
            shared.scene.set(look, &shared.board).map_err(invalid)?;
            Ok(nothing)
        }
        (INTERFACE, "SetFrame") => {
            set_frame(shared, connection, read(call.parameters)?)?;
            Ok(nothing)
        }
        (INTERFACE, "Release") => {
            shared.change_mode(Mode::Released).map_err(invalid)?;
            Ok(nothing)
        }
        (INTERFACE, "Resume") => {
            shared.change_mode(Mode::Run).map_err(invalid)?;
            Ok(nothing)
        }
        (INTERFACE, "Reload") => {
            shared.reload().map_err(|e| invalid(format!("{e:#}")))?;
            Ok(nothing)
        }
        (SERVICE, "GetInfo") => Ok(json!({
            "vendor": "glint",
            "product": "glint",
            "version": env!("CARGO_PKG_VERSION"),
            "url": env!("CARGO_PKG_REPOSITORY"),
            "interfaces": [SERVICE, INTERFACE],
        })),
        (SERVICE, "GetInterfaceDescription") => {
            let Description { interface } = read(call.parameters)?;
            let description = match interface.as_str() {
                INTERFACE => glint_client::INTERFACE,
                SERVICE => include_str!("org.varlink.service.varlink"),
                _ => {
                    let parameters = json!({ "interface": interface });
                    return Err(service_error("InterfaceNotFound", parameters));
                }
            };
            Ok(json!({ "description": description }))
        }
        (INTERFACE | SERVICE, _) => {
            let parameters = json!({ "method": call.method });
            Err(service_error("MethodNotFound", parameters))
        }
        _ => Err(service_error(
            "InterfaceNotFound",
            json!({ "interface": interface }),
        )),
    }
}

fn set_frame(shared: &Shared, connection: u64, frame: SetFrame) -> Result<(), Failure> {
    let SetFrame { device, colors } = frame;
    let status = shared.board.get(&device).ok_or_else(|| Failure {
        name: format!("{INTERFACE}.NoSuchDevice"),
        parameters: json!({ "device": device }),
    })?;
    if status.device.state != State::Running {
        return Err(invalid(format!("`{device}` is not running")));
    }
    let colors = parse_colors(&colors).map_err(invalid)?;
    let leds = led_count(&status.device.zones);
    if colors.len() != leds {
        let got = colors.len();
        return Err(invalid(format!("`{device}` has {leds} LEDs, got {got}")));
    }
    shared.scene.set_frame(connection, &device, colors);
    Ok(())
}

/// `rrggbb` for each LED.
fn parse_colors(text: &str) -> Result<Vec<Rgb>, String> {
    let (colors, rest) = text.as_bytes().as_chunks::<6>();
    if !rest.is_empty() {
        return Err("colors must have 6 digits per LED".into());
    }
    let color = |digits: &[u8; 6]| Rgb::try_from(format!("#{}", String::from_utf8_lossy(digits)));
    colors.iter().map(color).collect()
}
