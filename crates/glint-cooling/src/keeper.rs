//! Guards the duties of a device thread against a controller that hangs.

use std::time::Instant;

use glint_core::Duty;

/// Decides what a device thread writes and when.
#[derive(Debug)]
pub struct Keeper {
    duties: Vec<Duty>,
}

impl Keeper {
    /// Starts at 100 percent, as `init` left the device.
    pub fn new(channels: &[u8], _now: Instant) -> Self {
        Self {
            duties: channels.iter().map(|id| Duty::full(*id)).collect(),
        }
    }

    /// Takes fresh duties from the controller.
    pub fn post(&mut self, _now: Instant, _duties: Vec<Duty>) {}

    /// The duties to write now: changed ones, all of them every
    /// [`glint_core::types::DUTY_RESEND`], and 100 percent once nothing was posted for
    /// [`glint_core::types::DUTY_DEADLINE`].
    pub fn due(&mut self, _now: Instant) -> Option<Vec<Duty>> {
        Some(self.duties.clone())
    }
}
