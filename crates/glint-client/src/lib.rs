//! Client for the glint daemon, over Varlink on a Unix socket. This is glint's public API.

pub mod types;
pub mod wire;

/// Where the daemon listens.
pub const SOCKET: &str = "/run/glint/glint.sock";

/// The interface definition, for people and for other languages.
pub const INTERFACE: &str = include_str!("dev.glint.Control.varlink");
