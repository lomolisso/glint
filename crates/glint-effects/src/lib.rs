//! Lighting effects, the LED order across devices, and pictures and gauges for screens.
//! No I/O and no clock: time is passed in.

mod color;
pub mod effect;
pub mod gauge;
pub mod layout;
pub mod orbit;
mod random;
pub mod screen;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// A setting or file that cannot be used.
    #[error("{0}")]
    Invalid(String),
    #[error("not implemented yet")]
    NotImplemented,
}
