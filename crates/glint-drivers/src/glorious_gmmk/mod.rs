//! Glorious GMMK keyboards with the firmware they are sold with: what they store.
//!
//! No other project documents this protocol. It was worked out from Glorious CORE and from the
//! firmware of the keyboard.
//!
//! The keyboard plays its effects by itself. It has no command for colors that are not stored, so
//! glint never streams to it: every change goes to flash memory, which wears out.

mod action;
mod light;
mod state;
#[cfg(test)]
pub(crate) mod tests;
pub mod wire;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use glint_core::data;
use glint_core::device::{Setting, Settings, Values};
use glint_core::transport::HidIo;
use glint_core::{Device, DeviceError, Driver, Info, Open, Probe, ReleaseKind, TransportError};

use state::{State, Step};
use wire::{Block, Write};

type Result<T> = std::result::Result<T, DeviceError>;

/// How often and how long to wait for an answer.
const TRIES: u32 = 50;
const WAIT: Duration = Duration::from_millis(5);
const LOOK_EVERY: Duration = Duration::from_secs(5);

pub const DRIVER: Driver = Driver {
    protocol: "glorious-gmmk",
    probe: Probe::Read,
    release: ReleaseKind::Unneeded,
    cooling: false,
    risk: None,
    // Without lights it has no meaning.
    max_fps: 1,
    open: Open::Hid(open),
    check: data::check::<Params>,
    schema: data::schema::<Params>,
};

#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Params {
    /// Names of the keys, with their place in the tables of the keyboard.
    pub keys: BTreeMap<String, u8>,
    /// Lights that are not under a key, with their place in the same tables.
    pub other_lights: BTreeMap<String, u8>,
    /// Keys without a light.
    #[serde(default)]
    pub dark_keys: BTreeSet<String>,
}

impl Params {
    fn lights(&self) -> impl Iterator<Item = (&str, u8)> {
        let keys = self.keys.iter().filter(|(k, _)| !self.dark_keys.contains(*k));
        keys.chain(&self.other_lights).map(|(name, index)| (&**name, *index))
    }
}

impl data::Params for Params {
    fn validate(&self) -> std::result::Result<(), String> {
        let good = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        let mut places = BTreeSet::new();
        for (name, index) in self.keys.iter().chain(&self.other_lights) {
            if name.is_empty() || !name.chars().all(good) {
                return Err(format!("`{name}` may only have a-z, 0-9 and -"));
            }
            if usize::from(*index) >= wire::KEYS || !places.insert(index) {
                return Err(format!("the place of `{name}` is used twice or over 119"));
            }
        }
        if let Some(name) = self.other_lights.keys().find(|n| self.keys.contains_key(*n)) {
            return Err(format!("`{name}` is a key and another light"));
        }
        if let Some(name) = self.dark_keys.iter().find(|n| !self.keys.contains_key(*n)) {
            return Err(format!("`dark-keys` has `{name}`, which is not in `keys`"));
        }
        Ok(())
    }
}

struct Keyboard {
    io: Box<dyn HidIo>,
    params: Params,
    steps: VecDeque<Step>,
    /// A change was cut off, so the keyboard may not have loaded what is stored.
    reload: bool,
}

fn open(io: Box<dyn HidIo>, file: &str) -> Result<Box<dyn Device>> {
    Ok(Box::new(Keyboard {
        io,
        params: data::params(file).map_err(DeviceError::Invalid)?,
        steps: VecDeque::new(),
        reload: false,
    }))
}

impl Keyboard {
    fn read_block(&mut self, block: Block) -> Result<Vec<u8>> {
        self.io.set_feature(&block.request())?;
        for _ in 0..TRIES {
            self.io.pause(WAIT);
            let mut report = [0; wire::LENGTH];
            report[0] = wire::REPORT;
            let length = self.io.get_feature(&mut report)?;
            if length != wire::LENGTH {
                return Err(DeviceError::BadReply {
                    command: "read",
                    got: report.get(..length).unwrap_or(&report).to_vec(),
                });
            }
            if let Some(data) = wire::answer(block, &report) {
                return Ok(data.to_vec());
            }
        }
        Err(TransportError::Timeout.into())
    }

    /// Read every time, because the keyboard also changes itself, with its Fn key.
    fn load(&mut self) -> Result<State> {
        State::load(|block| self.read_block(block))
    }

    fn do_step(&mut self, step: Step) -> Result<()> {
        for Write { report, pause } in step.writes {
            self.io.set_feature(&report)?;
            // The keyboard does not answer, and loses a command that comes too early.
            self.io.pause(pause);
        }
        for (block, offset, expected) in step.check {
            let got = self.read_block(block)?;
            let stored = got.get(offset..).unwrap_or_default();
            if !stored.starts_with(&expected) {
                return Err(DeviceError::BadReply {
                    command: "read back",
                    got,
                });
            }
        }
        Ok(())
    }
}

impl Device for Keyboard {
    /// Also the check that the keyboard speaks this protocol.
    fn init(&mut self) -> Result<Info> {
        self.steps.clear();
        self.read_block(Block::Active)?;
        Ok(Info::default())
    }

    fn release(&mut self, _: Option<&[u8]>) -> Result<()> {
        Ok(())
    }

    fn keepalive_every(&self) -> Option<Duration> {
        Some(LOOK_EVERY)
    }

    /// The keyboard needs none. This only notices that it was unplugged, and sends nothing.
    fn keepalive(&mut self) -> Result<()> {
        Ok(self.io.drain()?)
    }

    fn settings(&mut self) -> Option<&mut dyn Settings> {
        Some(self)
    }
}

impl Settings for Keyboard {
    fn read(&mut self) -> Result<Vec<Setting>> {
        Ok(self.load()?.settings(&self.params))
    }

    fn is_stored(&self, name: &str) -> Option<bool> {
        state::has(&self.params, name).then_some(true)
    }

    fn start_change(&mut self, values: &Values) -> Result<()> {
        self.steps.clear();
        let old = self.load()?;
        let new = old.with(&self.params, values);
        let new = new.map_err(DeviceError::Invalid)?;
        self.steps = old.steps(&new, self.reload);
        Ok(())
    }

    fn change_step(&mut self) -> Result<bool> {
        if let Some(step) = self.steps.pop_front() {
            self.reload = true;
            if let Err(error) = self.do_step(step) {
                self.steps.clear();
                return Err(error);
            }
        }
        if self.steps.is_empty() {
            self.reload = false;
        }
        Ok(self.steps.is_empty())
    }
}
