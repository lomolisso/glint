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
pub mod types;
pub mod wire;

pub use client::{Client, Error, Watch, socket};

/// Where the daemon listens.
pub const SOCKET: &str = "/run/glint/glint.sock";

/// The interface definition, for people and for other languages.
pub const INTERFACE: &str = include_str!("dev.glint.Control.varlink");
