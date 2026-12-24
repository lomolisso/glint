//! Reads and changes settings, one step at a time.

use std::time::Instant;

use glint_core::DeviceError;
use glint_core::device::Setting;

use super::Unit;
use crate::settings::{Change, Request, keep_original};

impl Unit {
    /// Goes on with a change, or begins with the next request.
    pub(super) fn answer_request(&mut self, now: Instant) -> bool {
        let Some(live) = &mut self.live else {
            return false;
        };
        if live.upload_at.is_some() {
            return false;
        }
        if let Some(request) = live.changing.take() {
            match live.session.change_step() {
                Ok(false) => {
                    live.changing = Some(request);
                    self.worked(now);
                }
                Ok(true) => {
                    tracing::info!("settings changed");
                    let settings = live.session.read_settings();
                    self.answer(now, &request, settings);
                }
                Err(error) => self.answer(now, &request, Err(error)),
            }
            return true;
        }
        let Some(request) = live.requests.pop_front() else {
            return false;
        };
        let result = match &request.change {
            None => live.session.read_settings(),
            Some(change) => match self.start_change(change) {
                Ok(()) => {
                    if let Some(live) = &mut self.live {
                        live.changing = Some(request);
                    }
                    return true;
                }
                Err(error) => Err(error),
            },
        };
        self.answer(now, &request, result);
        true
    }

    fn start_change(&mut self, change: &Change) -> Result<(), DeviceError> {
        let live = self.live.as_mut().ok_or(DeviceError::Released)?;
        live.session.start_change(&change.values, change.store)?;
        if change.store {
            let settings = live.session.read_settings()?;
            keep_original(&self.shared.system.state, &self.member.name, &settings)
                .map_err(DeviceError::Invalid)?;
        }
        Ok(())
    }

    fn answer(
        &mut self,
        now: Instant,
        request: &Request,
        result: Result<Vec<Setting>, DeviceError>,
    ) {
        match &result {
            Ok(_) => self.worked(now),
            // The request is at fault, not the device.
            Err(DeviceError::Invalid(_)) => {}
            Err(error) => self.failed(now, error),
        }
        // The client may be gone.
        let _ = request.reply.send(result.map_err(|e| e.to_string()));
    }
}
