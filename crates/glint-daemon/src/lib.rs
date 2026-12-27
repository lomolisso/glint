//! The daemon: one thread per device or bus, one each for cooling, effects and
//! panels, and one per client.
//!
//! - [`device`] owns the devices. Everything that is sent to them passes through it.
//! - [`cooling`] and [`lights`] compute what to send and post it to a [`mailbox`].
//! - [`panels`] does the same for the live values of a graphics card.
//! - [`board`] holds what is known about the devices, [`look`] what should be seen.
//! - [`server`] answers clients, [`daemon`] starts, watches and stops the rest.
//! - [`release`](mod@release) cleans up after a crash.
//! - [`sys`] holds what differs between Linux and Windows.
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

pub mod board;
pub mod config;
pub mod cooling;
pub mod daemon;
pub mod device;
pub mod lights;
pub mod look;
pub mod mailbox;
pub mod owner;
pub mod panels;
pub mod release;
pub mod server;
pub mod settings;
pub mod shared;
pub mod sys;
mod threads;
mod values;

#[cfg(test)]
mod tests;

use std::sync::{Mutex, MutexGuard};

pub use sys::{release, run};

/// Locks even after a panic in another thread. No value here is left half changed.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}
