//! Settings of a device: a client asks, the thread of the device answers.

use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

use glint_client::settings::tree;
use glint_client::types;
use glint_core::device::{Setting, Values};

use crate::look::replace;
use crate::shared::Shared;

/// Less than a client waits.
const TIMEOUT: Duration = Duration::from_secs(25);

type Answer = Result<Vec<Setting>, String>;

#[derive(Debug)]
pub struct Change {
    pub values: Values,
    /// Whether settings that the device keeps may change.
    pub store: bool,
}

/// Dropped without an answer when the device ends.
#[derive(Debug)]
pub struct Request {
    /// `None` only reads.
    pub change: Option<Change>,
    pub reply: Sender<Answer>,
}

/// Returns all settings, after the change if there is one.
pub fn ask(
    shared: &Shared,
    device: &str,
    change: Option<Change>,
) -> Result<Vec<types::Setting>, String> {
    let status = shared.board.get(device).filter(|status| status.running());
    let mailbox = status.and_then(|status| status.mailbox);
    let mailbox = mailbox.ok_or_else(|| format!("`{device}` is not running"))?;
    let (reply, answer) = mpsc::channel();
    let changes = change.is_some();
    mailbox.post_request(device, Request { change, reply });
    let settings = answer.recv_timeout(TIMEOUT).map_err(|error| {
        let problem = match error {
            RecvTimeoutError::Timeout => "takes too long",
            RecvTimeoutError::Disconnected => "stopped meanwhile",
        };
        let result = if changes {
            ". Look at its settings, only a part may have changed"
        } else {
            ""
        };
        format!("`{device}` {problem}{result}")
    })??;
    let shown = settings.into_iter().map(|setting| types::Setting {
        name: setting.name,
        value: setting.value,
        stored: setting.stored,
        accepts: setting.accepts,
    });
    Ok(shown.collect())
}

/// Writes down what a device had stored before glint stored anything in it. Never replaced.
pub fn keep_original(state: &Path, device: &str, settings: &[Setting]) -> Result<(), String> {
    let folder = state.join("original-settings");
    let file = folder.join(format!("{device}.toml"));
    if file.exists() {
        return Ok(());
    }
    let stored = settings.iter().filter(|setting| setting.stored);
    let text = toml::to_string(&tree(stored.map(|s| (&*s.name, &*s.value))));
    let text = text.map_err(|e| e.to_string())?;
    let written = std::fs::create_dir_all(&folder).and_then(|()| replace(&file, text.as_bytes()));
    written.map_err(|e| format!("no backup in {}: {e}", file.display()))
}
