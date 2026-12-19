//! Threads whose panic the main thread hears about.

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::Sender;
use std::thread::{self, JoinHandle};

use crate::shared::Event;

/// A panic drops what `work` owns, which releases its devices, before it is reported.
pub fn spawn(
    name: &str,
    events: Sender<Event>,
    work: impl FnOnce() + Send + 'static,
) -> io::Result<JoinHandle<()>> {
    let thread = name.to_string();
    thread::Builder::new().name(name.into()).spawn(move || {
        if catch_unwind(AssertUnwindSafe(work)).is_err() {
            // The main thread is gone only if the process ends anyway.
            let _ = events.send(Event::Panicked(thread));
        }
    })
}
