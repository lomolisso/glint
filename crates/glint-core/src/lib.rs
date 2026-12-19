//! Shared parts of glint: safe value types, device traits, data files, transports and sessions.
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

pub mod bus;
pub mod data;
pub mod device;
pub mod discovery;
pub mod error;
pub mod recording;
pub mod session;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod transport;
pub mod types;

pub use device::{Device, Driver, Info, Open, Probe, ReleaseKind};
pub use error::{DeviceError, TransportError};
pub use types::{Celsius, CoolingChannel, Duty, Frame, Rgb, Role, TempKind};
