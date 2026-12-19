//! Test doubles. Only built for tests.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod fake;
pub mod suite;
#[cfg(test)]
pub(crate) mod toy;

pub use fake::Fake;
