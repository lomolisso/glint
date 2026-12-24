//! Client for the glint daemon, over Varlink on a Unix socket. This is glint's public API.
//!
//! ```no_run
//! let mut glint = glint_client::Client::connect()?;
//! for device in glint.devices()? {
//!     println!("{}: {:?}", device.name, device.state);
//! }
//! # Ok::<(), glint_client::Error>(())
//! ```

mod client;
#[cfg(test)]
mod interface;
pub mod settings;
pub mod types;
pub mod wire;

pub use client::{Client, Error, Watch, socket};

/// Where the daemon listens.
#[cfg(unix)]
pub const SOCKET: &str = "/run/glint/glint.sock";
/// Where the daemon listens. Windows has AF_UNIX sockets too.
#[cfg(windows)]
pub const SOCKET: &str = r"C:\ProgramData\glint\run\glint.sock";
/// Where the daemon logs on Windows, which has no journal.
#[cfg(windows)]
pub const LOG: &str = r"C:\ProgramData\glint\glintd.log";

/// A glint command with full rights, for messages: `sudo glint reload` on Linux.
#[cfg(unix)]
pub fn as_admin(command: &str) -> String {
    format!("`sudo {command}`")
}

/// A glint command with full rights, for messages.
#[cfg(windows)]
pub fn as_admin(command: &str) -> String {
    format!("`{command}` as administrator")
}

/// The interface definition, for people and for other languages.
pub const INTERFACE: &str = include_str!("dev.glint.Control.varlink");
