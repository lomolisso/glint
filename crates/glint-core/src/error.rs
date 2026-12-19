//! Errors that callers act on.

/// What went wrong on the bus.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TransportError {
    /// The device was unplugged. Look for it again.
    #[error("the device is gone")]
    Gone,
    #[error("no answer in time")]
    Timeout,
    /// Another driver or program holds the device.
    #[error("the device is in use")]
    Busy,
    /// No permission, or an address that glint never touches.
    #[error("access denied")]
    Denied,
    /// Any other failure, with its errno.
    #[error("input/output error {0}")]
    Io(i32),
}

/// What went wrong with a device.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum DeviceError {
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error("unexpected reply to {command}: {got:02x?}")]
    BadReply { command: &'static str, got: Vec<u8> },
    /// Wrong parameters in the data file, or a request the device cannot serve.
    #[error("{0}")]
    Invalid(String),
    /// The crash marker could not be written or removed.
    #[error("crash marker: {0}")]
    Marker(String),
    #[error("the user has not enabled the device")]
    NotEnabled,
    /// Control was given back, see [`crate::session::Session::resume`].
    #[error("the device is released")]
    Released,
    #[error("this driver is not implemented yet")]
    NotImplemented,
}
