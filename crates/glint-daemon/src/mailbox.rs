//! What a device thread has to do next. Each kind of work has one slot per device, and a newer
//! value replaces the older one, so nothing piles up behind a slow device.

use std::collections::BTreeMap;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use glint_core::device::{PanelSettings, PanelStats, ScreenSettings, Upload};
use glint_core::{Duty, Rgb};
use glint_effects::canvas::Canvas;

use crate::lock;
use crate::settings::Request;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Run,
    /// Every device is in its own control.
    Released,
    /// Release everything and end. Final.
    Stop,
}

#[derive(Debug, Clone)]
pub struct Picture {
    pub settings: ScreenSettings,
    pub canvas: Canvas,
}

/// What a panel shows, and the live values for it.
pub type Stats = (PanelSettings, PanelStats);

/// What the cooling loop computed for one device.
#[derive(Debug, PartialEq)]
pub struct Duties {
    /// The session whose channels and temperatures were used.
    pub session: u64,
    pub at: Instant,
    pub duties: Vec<Duty>,
}

/// Work by device name.
#[derive(Debug, Default)]
pub struct Mail {
    pub duties: BTreeMap<String, Duties>,
    /// `None` gives the screen back to its own picture.
    pub pictures: BTreeMap<String, Option<Picture>>,
    pub frames: BTreeMap<String, Vec<Rgb>>,
    pub stats: BTreeMap<String, Stats>,
    pub uploads: BTreeMap<String, Upload>,
    /// In order. A client waits for its answer before it asks again, so they are few.
    pub requests: BTreeMap<String, Vec<Request>>,
}

#[derive(Default)]
struct State {
    mode: Mode,
    /// The last mode that all devices of the thread have reached.
    reached: Option<Mode>,
    mail: Mail,
    /// Something changed since the last [`Mailbox::take`].
    new: bool,
}

/// The lock is only held to move values, never during I/O, so posting does not wait for a device.
#[derive(Default)]
pub struct Mailbox {
    state: Mutex<State>,
    changed: Condvar,
}

impl Mailbox {
    fn change(&self, change: impl FnOnce(&mut State)) {
        let mut state = lock(&self.state);
        change(&mut state);
        state.new = true;
        self.changed.notify_all();
    }

    pub fn set_mode(&self, mode: Mode) {
        self.change(|state| {
            if state.mode != Mode::Stop && state.mode != mode {
                state.mode = mode;
                state.reached = None;
            }
        });
    }

    pub fn post_duties(&self, device: &str, duties: Duties) {
        self.change(|state| {
            state.mail.duties.insert(device.into(), duties);
        });
    }

    pub fn post_picture(&self, device: &str, picture: Option<Picture>) {
        self.change(|state| {
            state.mail.pictures.insert(device.into(), picture);
        });
    }

    pub fn post_frame(&self, device: &str, frame: Vec<Rgb>) {
        self.change(|state| {
            state.mail.frames.insert(device.into(), frame);
        });
    }

    pub fn post_stats(&self, device: &str, stats: Stats) {
        self.change(|state| {
            state.mail.stats.insert(device.into(), stats);
        });
    }

    pub fn post_upload(&self, device: &str, upload: Upload) {
        self.change(|state| {
            state.mail.uploads.insert(device.into(), upload);
        });
    }

    pub fn post_request(&self, device: &str, request: Request) {
        self.change(|state| {
            let requests = &mut state.mail.requests;
            requests.entry(device.into()).or_default().push(request);
        });
    }

    /// Makes the thread look for a new configuration.
    pub fn wake(&self) {
        self.change(|_| ());
    }

    pub fn take(&self) -> (Mode, Mail) {
        let mut state = lock(&self.state);
        state.new = false;
        (state.mode, std::mem::take(&mut state.mail))
    }

    /// Waits for news, at most until `until`.
    pub fn wait(&self, until: Instant) {
        let time = until.saturating_duration_since(Instant::now());
        drop(self.wait_while(time, |state| !state.new));
    }

    /// The thread says that all its devices are in `mode`.
    pub fn reached(&self, mode: Mode) {
        lock(&self.state).reached = Some(mode);
        self.changed.notify_all();
    }

    /// Waits until the thread has reached `mode`. `false` if that takes longer than `time`.
    pub fn wait_reached(&self, mode: Mode, time: Duration) -> bool {
        self.wait_while(time, |state| state.reached != Some(mode))
            .reached
            == Some(mode)
    }

    fn wait_while(
        &self,
        time: Duration,
        condition: impl Fn(&mut State) -> bool,
    ) -> MutexGuard<'_, State> {
        let waited = self
            .changed
            .wait_timeout_while(lock(&self.state), time, condition);
        waited.unwrap_or_else(|e| e.into_inner()).0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_values_replace_older_ones() {
        let (mailbox, now) = (Mailbox::default(), Instant::now());
        let duties = |channel| Duties {
            session: 1,
            at: now,
            duties: vec![Duty::full(channel)],
        };
        mailbox.post_duties("hub", duties(0));
        mailbox.post_duties("hub", duties(1));
        mailbox.post_frame("hub", vec![Rgb::BLACK]);
        mailbox.post_frame("hub", vec![]);
        let (mode, mail) = mailbox.take();
        assert_eq!(mode, Mode::Run);
        assert_eq!(mail.duties["hub"], duties(1));
        assert_eq!(mail.frames["hub"], []);
        assert!(mailbox.take().1.frames.is_empty());
    }

    #[test]
    fn stop_is_final_and_news_end_the_wait() {
        let mailbox = Mailbox::default();
        mailbox.set_mode(Mode::Stop);
        mailbox.set_mode(Mode::Run);
        let start = Instant::now();
        mailbox.wait(start + Duration::from_secs(20));
        assert!(start.elapsed() < Duration::from_secs(10));
        assert_eq!(mailbox.take().0, Mode::Stop);
        assert!(!mailbox.wait_reached(Mode::Stop, Duration::ZERO));
        mailbox.reached(Mode::Stop);
        assert!(mailbox.wait_reached(Mode::Stop, Duration::ZERO));
    }
}
