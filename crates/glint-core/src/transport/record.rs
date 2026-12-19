//! Records the traffic of a device while glint runs, in the format of [`crate::recording`].

use std::io::Write;

use super::Io;

/// Wraps a transport so that every transfer is also written to `out`, with `serial` masked.
/// Not implemented yet: records nothing.
pub fn record(io: Io, _serial: &str, _out: Box<dyn Write + Send>) -> Io {
    io
}
