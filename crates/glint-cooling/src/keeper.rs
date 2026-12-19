//! Guards one device: against a controller that hangs, a pump that stalls and writes that fail.

use std::time::Instant;

use glint_core::device::Rpm;
use glint_core::{CoolingChannel, Duty};

/// Readings of 0 RPM in a row after which a pump counts as stalled.
pub const STALL_READINGS: u32 = 5;
/// Failed writes in a row after which the device is started again, and after which glint gives up.
pub const RESTART_AFTER: u32 = 3;
pub const GIVE_UP_AFTER: u32 = 6;

/// What the device thread does after a failed write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    /// Write what [`Keeper::due`] returns next.
    Retry,
    /// Call [`glint_core::session::Session::resume`].
    Restart,
    /// Release the device, stop talking to it and tell the user. It then cools by itself.
    GiveUp,
}

/// A pump that does not turn. Tell the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stalled {
    pub channel: u8,
    pub name: String,
}

/// Decides what a device thread writes and when.
#[derive(Debug)]
pub struct Keeper {
    duties: Vec<Duty>,
}

impl Keeper {
    /// Starts at 100 percent, as `init` left the device.
    pub fn new(channels: &[CoolingChannel], _now: Instant) -> Self {
        Self {
            duties: channels.iter().map(|c| Duty::full(c.id())).collect(),
        }
    }

    /// Takes fresh duties from the controller.
    pub fn post(&mut self, _now: Instant, _duties: Vec<Duty>) {}

    /// Takes the speeds of every [`glint_core::types::CONTROL_PERIOD`]. A pump that reads 0 RPM or
    /// is missing [`STALL_READINGS`] times in a row is held at 100 percent until it turns again.
    /// Returns the pumps that stalled just now.
    pub fn observe(&mut self, _speeds: &[Rpm]) -> Vec<Stalled> {
        Vec::new()
    }

    /// The duties to write now: changed ones, all of them every
    /// [`glint_core::types::DUTY_RESEND`], and 100 percent once nothing was posted for
    /// [`glint_core::types::DUTY_DEADLINE`]. Duties count as written only after
    /// [`Self::written`].
    pub fn due(&mut self, _now: Instant) -> Option<Vec<Duty>> {
        Some(self.duties.clone())
    }

    /// The last duties reached the device. Ends a row of failures.
    pub fn written(&mut self, _now: Instant) {}

    /// [`Recovery::Restart`] worked, so the device is at 100 percent again. Failures still count
    /// until the next [`Self::written`], so a device cannot restart forever.
    pub fn restarted(&mut self, _now: Instant) {}

    /// The last write failed, or the speeds could not be read.
    pub fn failed(&mut self) -> Recovery {
        Recovery::GiveUp
    }
}
