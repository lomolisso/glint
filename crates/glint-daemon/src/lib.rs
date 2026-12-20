//! The daemon: one thread per device or bus, one for cooling, one for effects and one per client.
//!
//! - [`device`] owns the devices. Everything that is sent to them passes through it.
//! - [`cooling`] and [`lights`] compute what to send and post it to a [`mailbox`].
//! - [`panels`] does the same for the live values of a graphics card.
//! - [`board`] holds what is known about the devices, [`look`] what should be seen.
//! - [`server`] answers clients, [`daemon`] starts, watches and stops the rest.
//! - [`release`](mod@release) cleans up after a crash.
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
pub mod shared;
mod threads;
mod values;
#[cfg(windows)]
pub mod windows;

#[cfg(all(test, unix))]
mod tests;

#[cfg(windows)]
pub use windows::{release, run};

#[cfg(unix)]
use std::io::IsTerminal;
use std::sync::{Mutex, MutexGuard};

#[cfg(unix)]
use anyhow::{Context, Result};
#[cfg(unix)]
use sd_notify::NotifyState;
#[cfg(unix)]
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
#[cfg(unix)]
use signal_hook::iterator::Signals;
#[cfg(unix)]
use tracing_subscriber::EnvFilter;

#[cfg(unix)]
use daemon::Daemon;
#[cfg(unix)]
use shared::{Event, System};

/// Locks even after a panic in another thread. No value here is left half changed.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Logs to stderr, filtered by `GLINT_LOG`.
#[cfg(unix)]
fn start_log() {
    let filter = EnvFilter::try_from_env("GLINT_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    let log = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .with_target(false)
        .without_time();
    // Fails only if a log exists already.
    let _ = log.try_init();
}

#[cfg(unix)]
fn notify(state: NotifyState<'_>) {
    if let Err(error) = sd_notify::notify(&[state]) {
        tracing::warn!("service manager: {error}");
    }
}

/// Runs until a signal arrives, then releases every device.
#[cfg(unix)]
pub fn run() -> Result<()> {
    start_log();
    if nix::unistd::geteuid().is_root() {
        // Or pictures would be read with the groups of root, see `look::User`.
        nix::unistd::setgroups(&[]).context("groups")?;
    }
    // Before any device is touched, so that no signal ends the process without a release.
    let mut signals = Signals::new([SIGTERM, SIGINT, SIGHUP]).context("signals")?;
    let daemon = Daemon::start(System::real()?)?;
    let events = daemon.events();
    threads::spawn("signals", daemon.events(), move || {
        for _ in signals.forever() {
            notify(NotifyState::Stopping);
            let _ = events.send(Event::Stop);
        }
    })?;
    notify(NotifyState::Ready);
    daemon.supervise(|| notify(NotifyState::Watchdog))
}

/// Releases devices that a crashed daemon left behind, from their markers.
#[cfg(unix)]
pub fn release() -> Result<()> {
    start_log();
    release::release(&System::real()?)
}
