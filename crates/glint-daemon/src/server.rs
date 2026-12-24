//! The API: Varlink on a Unix socket, one thread per client.

use std::collections::BTreeMap;
use std::io::{self, BufReader};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use glint_client::types::{Look, NewValue, State};
use glint_client::wire::{self, Call, Reply};
use glint_core::Rgb;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::lock;
use crate::mailbox::Mode;
use crate::panels;
use crate::settings::{self, Change};
use crate::shared::{Shared, led_count};
use crate::sys::{UnixListener, UnixStream, User, identify, is_owner};
use crate::threads;

const INTERFACE: &str = "dev.glint.Control";
const SERVICE: &str = "org.varlink.service";
const MAX_CLIENTS: usize = 64;
/// Connections of one user, so that nobody can lock the others out.
const MAX_PER_USER: usize = 16;
/// A silent client is disconnected after this time.
const IDLE: Duration = Duration::from_secs(600);
/// A client that does not read its replies is disconnected after this time.
const SEND: Duration = Duration::from_secs(5);
const WATCH: Duration = Duration::from_secs(1);

/// Connections by user.
type Clients = Arc<Mutex<BTreeMap<u32, usize>>>;

fn enter(clients: &Clients, user: u32) -> bool {
    let mut clients = lock(clients);
    let others = clients.iter().filter(|(user, _)| !is_owner(**user));
    let all: usize = others.map(|(_, count)| count).sum();
    let own = clients.entry(user).or_default();
    let free = is_owner(user) || (*own < MAX_PER_USER && all < MAX_CLIENTS);
    *own += usize::from(free);
    free
}

fn leave(clients: &Clients, user: u32) {
    if let Some(count) = lock(clients).get_mut(&user) {
        *count = count.saturating_sub(1);
    }
}

/// Accepts clients until the process ends.
pub fn serve(shared: &Arc<Shared>, listener: &UnixListener) {
    let clients = Clients::default();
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
        let (user, person) = match identify(&stream) {
            Ok(found) => found,
            Err(error) => {
                tracing::warn!("client not accepted: {error}");
                continue;
            }
        };
        if !enter(&clients, user) {
            tracing::warn!("too many clients, one of user {user} was turned away");
            continue;
        }
        connection += 1;
        let (shared, count) = (shared.clone(), clients.clone());
        let events = shared.events.clone();
        let client = move || {
            let peer = Peer {
                connection,
                owner: is_owner(user),
                user: person,
            };
            contain(connection, || talk(&shared, peer, stream));
            shared.scene.end_connection(connection);
            leave(&count, user);
        };
        if let Err(error) = threads::spawn("client", events, client) {
            tracing::warn!("no thread for a client: {error}");
            leave(&clients, user);
        }
    }
}

/// A client owns no device, so a mistake in its thread ends its connection, not the daemon.
fn contain(connection: u64, talk: impl FnOnce() -> io::Result<()>) {
    match catch_unwind(AssertUnwindSafe(talk)) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::debug!("client {connection}: {error}"),
        Err(_) => tracing::error!("client {connection}: disconnected after an internal error"),
    }
}

#[derive(Clone, Copy)]
struct Peer {
    connection: u64,
    owner: bool,
    user: User,
}

/// Answers the calls of one client in order.
fn talk(shared: &Shared, peer: Peer, stream: UnixStream) -> io::Result<()> {
    stream.set_read_timeout(Some(IDLE))?;
    stream.set_write_timeout(Some(SEND))?;
    let mut input = BufReader::new(&stream);
    while let Some(call) = wire::read::<Call>(&mut input)? {
        if !peer.user.allowed() {
            let reply = Reply {
                parameters: json!({}),
                continues: false,
                error: Some(format!("{INTERFACE}.NoAccess")),
            };
            if !call.oneway {
                wire::write(&mut &stream, &reply)?;
            }
            continue;
        }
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
        let reply = match answer(shared, peer, call) {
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

fn not_allowed() -> Failure {
    Failure {
        name: format!("{INTERFACE}.NotAllowed"),
        parameters: json!({}),
    }
}

fn no_such_device(device: &str) -> Failure {
    Failure {
        name: format!("{INTERFACE}.NoSuchDevice"),
        parameters: json!({ "device": device }),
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
#[serde(deny_unknown_fields)]
struct StorePicture {
    device: String,
    picture: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GetSettings {
    device: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetSettings {
    device: String,
    values: Vec<NewValue>,
    store: bool,
}

#[derive(Deserialize)]
struct Description {
    interface: String,
}

fn answer(shared: &Shared, peer: Peer, call: Call) -> Result<Value, Failure> {
    let (interface, method) = call.method.rsplit_once('.').unwrap_or_default();
    let nothing = json!({});
    match (interface, method) {
        (INTERFACE, "GetDevices") => Ok(json!({ "devices": shared.board.report() })),
        (INTERFACE, "Watch") => Err(service_error("ExpectedMore", nothing)),
        (INTERFACE, "GetLook") => Ok(json!({ "look": shared.scene.look() })),
        (INTERFACE, "SetLook") => {
            let SetLook { look } = read(call.parameters)?;
            let result = shared.scene.set_for(peer.user, look, &shared.board);
            result.map_err(invalid)?;
            Ok(nothing)
        }
        (INTERFACE, "SetFrame") => {
            set_frame(shared, peer.connection, read(call.parameters)?)?;
            Ok(nothing)
        }
        // These stop or change cooling, or wear out memory, which no theme or script may do.
        (INTERFACE, "Release" | "Resume" | "Reload" | "StorePicture") if !peer.owner => {
            Err(not_allowed())
        }
        (INTERFACE, "GetSettings") => {
            let GetSettings { device } = read(call.parameters)?;
            settings(shared, &device, None)
        }
        (INTERFACE, "SetSettings") => {
            let SetSettings {
                device,
                values,
                store,
            } = read(call.parameters)?;
            if store && !peer.owner {
                return Err(not_allowed());
            }
            let values = values.into_iter().map(|v| (v.name, v.value)).collect();
            settings(shared, &device, Some(Change { values, store }))
        }
        (INTERFACE, "Release") => {
            shared.change_mode(Mode::Released).map_err(invalid)?;
            Ok(nothing)
        }
        (INTERFACE, "Resume") => {
            shared.change_mode(Mode::Run).map_err(invalid)?;
            Ok(nothing)
        }
        (INTERFACE, "StorePicture") => {
            let StorePicture { device, picture } = read(call.parameters)?;
            panels::store(shared, peer.user, &device, &picture).map_err(invalid)?;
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

fn settings(shared: &Shared, device: &str, change: Option<Change>) -> Result<Value, Failure> {
    if shared.board.get(device).is_none() {
        return Err(no_such_device(device));
    }
    let settings = settings::ask(shared, device, change).map_err(invalid)?;
    Ok(json!({ "settings": settings }))
}

fn set_frame(shared: &Shared, connection: u64, frame: SetFrame) -> Result<(), Failure> {
    let SetFrame { device, colors } = frame;
    let status = shared.board.get(&device);
    let status = status.ok_or_else(|| no_such_device(&device))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mistake_in_a_client_thread_goes_no_further() {
        contain(1, || panic!("a planned panic"));
    }

    #[test]
    fn nobody_can_lock_others_out() {
        let clients = Clients::default();
        let enter_all = |user| (0..100).filter(|_| enter(&clients, user)).count();
        assert_eq!(enter_all(70_001), MAX_PER_USER);
        assert_eq!(enter_all(70_002), MAX_PER_USER);
        leave(&clients, 70_001);
        assert_eq!(enter_all(70_001), 1);
        let others: usize = (70_003..70_010).map(enter_all).sum();
        assert_eq!(others, MAX_CLIENTS - 2 * MAX_PER_USER);
        assert!(!enter(&clients, 70_020), "full");
        assert_eq!(enter_all(0), 100, "but not for root");
    }
}
