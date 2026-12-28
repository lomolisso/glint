//! The profiles in the memory of a mouse: what they say as settings, and how a change looks.
//!
//! Sector 0 lists the profiles. Each has a sector of its own, macros are behind them. Every sector
//! ends with a checksum. Copies from the factory are read only.
//!
//! A change can be cut off, so nothing in use is lost before its replacement is there: new macros go
//! into free sectors, then the profiles, then the list.

use std::collections::{BTreeMap, BTreeSet};

use glint_core::device::{Setting, Values};

use super::Params;
use super::action::{self, Action};
use super::light;
use super::wire::{DpiRange, Geometry};

const DIRECTORY: u16 = 0;
/// Added to the number of a profile, this is its copy from the factory.
const FACTORY: u16 = 0x0100;
const DPI_STEPS: usize = 5;
const DPI: usize = 3;
const DEFAULT_DPI: usize = 1;
const SHIFT_DPI: usize = 2;
const BUTTONS: usize = 32;
const SHIFTED: usize = 96;
const NAME: std::ops::Range<usize> = 160..208;
const LIGHTS: usize = 208;
/// Reports per second and the milliseconds between them, as stored.
const RATES: &[(&str, u8)] = &[("1000", 1), ("500", 2), ("250", 4), ("125", 8)];

pub type Sector = Vec<u8>;

/// CRC-CCITT.
fn checksum(data: &[u8]) -> [u8; 2] {
    let crc = data.iter().fold(0xffff_u16, |crc, byte| {
        (0..8).fold(crc ^ u16::from(*byte) << 8, |crc, _| {
            let carry = crc & 0x8000 != 0;
            crc << 1 ^ if carry { 0x1021 } else { 0 }
        })
    });
    crc.to_be_bytes()
}

pub fn is_valid(sector: &[u8]) -> bool {
    let split = sector.split_last_chunk::<2>();
    split.is_some_and(|(data, sum)| checksum(data) == *sum)
}

fn sign(sector: &mut [u8]) {
    if let Some((data, sum)) = sector.split_last_chunk_mut::<2>() {
        *sum = checksum(data);
    }
}

fn slot<const N: usize>(sector: &[u8], at: usize) -> Option<[u8; N]> {
    sector.get(at..)?.first_chunk().copied()
}

fn put(sector: &mut [u8], at: usize, bytes: &[u8]) -> Result<(), String> {
    let place = sector.get_mut(at..at + bytes.len());
    place.ok_or("a sector is too short")?.copy_from_slice(bytes);
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A part of a profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Enabled,
    Name,
    Rate,
    Dpi,
    /// One of the steps, whose number is at this place.
    DpiStep(usize),
    /// A button, by the place of its slot.
    Button(usize),
    Light(usize),
}

/// The names of the settings of one profile, without the profile.
fn fields(params: &Params) -> Vec<(String, Field)> {
    let mut fields = vec![
        ("enabled".to_string(), Field::Enabled),
        ("name".into(), Field::Name),
        ("polling-rate".into(), Field::Rate),
        ("dpi".into(), Field::Dpi),
        ("default-dpi".into(), Field::DpiStep(DEFAULT_DPI)),
        ("shift-dpi".into(), Field::DpiStep(SHIFT_DPI)),
    ];
    for (group, start) in [("button", BUTTONS), ("g-shift", SHIFTED)] {
        for (n, name) in params.buttons.iter().enumerate() {
            fields.push((format!("{group}.{name}"), Field::Button(start + 4 * n)));
        }
    }
    for (n, name) in params.stored_lights.iter().enumerate() {
        fields.push((format!("light.{name}"), Field::Light(LIGHTS + 11 * n)));
    }
    fields
}

/// Sectors that were read. Clones are changed, then compared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Memory {
    pub geometry: Geometry,
    sectors: BTreeMap<u16, Sector>,
    /// Sectors that are not in the mouse as they are here. The next change writes them too.
    missing: BTreeSet<u16>,
}

impl Memory {
    /// Reads the directory, the profiles and the macros they use. What was never written, or only
    /// in part, comes from the factory.
    pub fn load<E>(
        geometry: Geometry,
        mut read: impl FnMut(u16) -> Result<Sector, E>,
    ) -> Result<Self, E> {
        let mut memory = Self {
            geometry,
            sectors: BTreeMap::new(),
            missing: BTreeSet::new(),
        };
        let mut directory = read(DIRECTORY)?;
        if !is_valid(&directory) {
            directory = new_directory(geometry);
            memory.missing.insert(DIRECTORY);
        }
        memory.sectors.insert(DIRECTORY, directory);
        for (_, number) in memory.listed() {
            let mut data = read(number)?;
            if !is_valid(&data) {
                data = read(FACTORY + number)?;
                sign(&mut data);
                memory.missing.insert(number);
            }
            memory.sectors.insert(number, data);
        }
        loop {
            let used = memory.macro_sectors();
            let Some(number) = used.into_iter().find(|n| !memory.sectors.contains_key(n)) else {
                break;
            };
            memory.sectors.insert(number, read(number)?);
        }
        Ok(memory)
    }

    /// The mouse has this sector now.
    pub fn insert(&mut self, number: u16, sector: Sector) {
        self.sectors.insert(number, sector);
        self.missing.remove(&number);
    }

    /// Nobody knows what the mouse has in this sector.
    pub fn lose(&mut self, number: u16) {
        self.missing.insert(number);
    }

    fn sector(&self, number: u16) -> &[u8] {
        self.sectors.get(&number).map_or(&[], Vec::as_slice)
    }

    /// Place in the directory and sector of each profile in it.
    fn listed(&self) -> Vec<(usize, u16)> {
        let entries = self.sector(DIRECTORY).as_chunks::<4>().0.iter();
        let numbers = entries.map(|[high, low, ..]| u16::from_be_bytes([*high, *low]));
        let good = 1..=self.geometry.profiles;
        let mut seen = BTreeSet::new();
        numbers
            .take_while(|number| good.contains(number) && seen.insert(*number))
            .enumerate()
            .collect()
    }

    /// Where the macro of each button is that has one.
    fn macros(&self) -> Vec<((u16, usize), (u16, usize))> {
        let mut macros = Vec::new();
        for (_, profile) in self.listed() {
            for start in [BUTTONS, SHIFTED] {
                for at in (start..).step_by(4).take(self.geometry.buttons) {
                    let slot = slot(self.sector(profile), at);
                    if let Some(place) = slot.and_then(action::macro_place) {
                        macros.push(((profile, at), place));
                    }
                }
            }
        }
        macros
    }

    /// A macro that glint does not understand can go on in another sector. So whatever looks like
    /// a jump in it counts too.
    fn macro_sectors(&self) -> BTreeSet<u16> {
        let own = self.geometry.profiles + 1..self.geometry.sectors;
        let macros = self.macros().into_iter().map(|(_, place)| place);
        let mut macros: Vec<_> = macros.filter(|(sector, _)| own.contains(sector)).collect();
        let mut used: BTreeSet<_> = macros.iter().map(|(sector, _)| *sector).collect();
        macros.retain(|place| self.macro_bytes(*place).is_none());
        while let Some((sector, offset)) = macros.pop() {
            let steps = self.sector(sector).get(offset..).unwrap_or_default();
            for next in action::jumps(steps).filter(|next| own.contains(next)) {
                if used.insert(next) {
                    macros.push((next, 0));
                }
            }
        }
        used
    }

    fn macro_bytes(&self, (sector, offset): (u16, usize)) -> Option<&[u8]> {
        let own = sector > self.geometry.profiles;
        // The checksum is no part of it.
        let (memory, _) = self.sector(sector).split_last_chunk::<2>()?;
        action::macro_bytes(memory.get(offset..)?).filter(|_| own)
    }

    fn text(&self, place: usize, sector: u16, field: Field) -> String {
        let data = self.sector(sector);
        let byte = |at: usize| data.get(at).copied().unwrap_or_default();
        match field {
            Field::Enabled => {
                let state = self.sector(DIRECTORY).get(place * 4 + 2);
                if state == Some(&1) { "yes" } else { "no" }.into()
            }
            Field::Name => {
                let units = data.get(NAME).unwrap_or_default().as_chunks::<2>().0;
                let units = units.iter().map(|unit| u16::from_le_bytes(*unit));
                let units = units.take_while(|unit| ![0, 0xffff].contains(unit));
                char::decode_utf16(units)
                    .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                    .collect()
            }
            Field::Rate => {
                let known = RATES.iter().find(|(_, interval)| *interval == byte(0));
                known.map_or_else(|| raw(&[byte(0)]), |(rate, _)| (*rate).into())
            }
            Field::Dpi => {
                let steps: Vec<_> = steps(data).iter().map(ToString::to_string).collect();
                steps.join(" ")
            }
            Field::DpiStep(at) => {
                let step = steps(data).get(usize::from(byte(at))).copied();
                step.map_or_else(|| "none".into(), |dpi| dpi.to_string())
            }
            Field::Button(at) => {
                let slot = slot(data, at).unwrap_or_default();
                let bytes = action::macro_place(slot).and_then(|place| self.macro_bytes(place));
                let text = bytes
                    .map(action::macro_text)
                    .or_else(|| action::text(slot));
                text.unwrap_or_else(|| raw(&slot))
            }
            Field::Light(at) => {
                let slot = slot(data, at).unwrap_or_default();
                light::text(slot).unwrap_or_else(|| raw(&slot))
            }
        }
    }

    pub fn settings(&self, params: &Params, range: DpiRange) -> Vec<Setting> {
        let mut settings = Vec::new();
        for (place, sector) in self.listed() {
            for (name, field) in fields(params) {
                settings.push(Setting {
                    name: format!("profile-{}.{name}", place + 1),
                    value: self.text(place, sector, field),
                    stored: true,
                    accepts: accepts(field, range),
                });
            }
        }
        settings
    }

    fn find(&self, params: &Params, name: &str) -> Option<(usize, u16, Field)> {
        let (profile, rest) = name.strip_prefix("profile-")?.split_once('.')?;
        let fields = fields(params);
        let (_, field) = fields.into_iter().find(|(name, _)| name == rest)?;
        let mut profiles = self.listed().into_iter();
        let (place, sector) = profiles.find(|(place, _)| (place + 1).to_string() == profile)?;
        Some((place, sector, field))
    }

    pub fn has(&self, params: &Params, name: &str) -> bool {
        self.find(params, name).is_some()
    }

    /// The memory with the new values, or why that is not possible. Names of other settings are
    /// left out.
    pub fn with(&self, params: &Params, range: DpiRange, values: &Values) -> Result<Self, String> {
        let mut new = self.clone();
        let mut macros = BTreeMap::new();
        for (name, value) in values {
            let Some((place, sector, field)) = self.find(params, name) else {
                continue;
            };
            if *value != self.text(place, sector, field) {
                let result = new.set(place, sector, field, range, value, &mut macros);
                result.map_err(|e| format!("{name}: {e}"))?;
            }
        }
        for (place, sector) in self.listed() {
            new.set_dpi_steps(self, params, values, place, sector)?;
            let clicks = |memory: &Self| {
                let mut slots = (BUTTONS..).step_by(4).take(self.geometry.buttons);
                slots.any(|at| slot(memory.sector(sector), at) == Some(action::LEFT_CLICK))
            };
            if clicks(self) && !clicks(&new) {
                let profile = place + 1;
                return Err(format!("a button of profile-{profile} must stay mouse-left"));
            }
        }
        let on = |(place, _): &(usize, u16)| new.sector(DIRECTORY).get(place * 4 + 2) == Some(&1);
        if new.sector(DIRECTORY) != self.sector(DIRECTORY) && !new.listed().iter().any(on) {
            return Err("one profile must stay enabled".into());
        }
        if !macros.is_empty() {
            new.place_macros(self, macros)?;
        }
        for (number, sector) in &mut new.sectors {
            if self.sectors.get(number) != Some(sector) {
                sign(sector);
            }
        }
        Ok(new)
    }

    /// Steps of the DPI list are left for [`Self::set_dpi_steps`], macros for
    /// [`Self::place_macros`].
    fn set(
        &mut self,
        place: usize,
        sector: u16,
        field: Field,
        range: DpiRange,
        value: &str,
        macros: &mut BTreeMap<(u16, usize), Vec<u8>>,
    ) -> Result<(), String> {
        let number = if field == Field::Enabled { DIRECTORY } else { sector };
        let data = self.sectors.get_mut(&number).ok_or("no such sector")?;
        match field {
            Field::Enabled => {
                let state = match value {
                    "yes" => 1,
                    "no" => 0,
                    _ => return Err(format!("`{value}` is not yes or no")),
                };
                put(data, place * 4 + 2, &[state])
            }
            Field::Name => {
                let mut units: Vec<_> = value.encode_utf16().collect();
                let good = units.len() < NAME.len() / 2 && !value.contains(char::is_control);
                if !good || units.contains(&0xffff) {
                    return Err(format!("`{value}` is not a name of at most 23 letters"));
                }
                units.resize(NAME.len() / 2, 0);
                let bytes: Vec<_> = units.into_iter().flat_map(u16::to_le_bytes).collect();
                put(data, NAME.start, &bytes)
            }
            Field::Rate => {
                let rate = RATES.iter().find(|(rate, _)| *rate == value);
                let (_, interval) = rate.ok_or_else(|| {
                    format!("`{value}` is not one of: {}", accepts(field, range))
                })?;
                put(data, 0, &[*interval])
            }
            Field::Dpi => {
                let steps = value.split_whitespace().map(|dpi| range.parse(dpi));
                let mut steps = steps.collect::<Result<Vec<_>, _>>()?;
                if !(1..=DPI_STEPS).contains(&steps.len()) {
                    return Err(format!("expected 1 to {DPI_STEPS} numbers"));
                }
                steps.resize(DPI_STEPS, 0);
                let bytes: Vec<_> = steps.into_iter().flat_map(u16::to_le_bytes).collect();
                put(data, DPI, &bytes)
            }
            Field::DpiStep(_) => Ok(()),
            Field::Button(at) => {
                match action::parse(value)? {
                    Action::Slot(slot) => put(data, at, &slot)?,
                    Action::Macro(bytes) => drop(macros.insert((sector, at), bytes)),
                }
                Ok(())
            }
            Field::Light(at) => put(data, at, &light::parse(value)?),
        }
    }

    /// The mouse stores the number of a step, the user names its DPI. So a new list also moves
    /// the steps that stay the same.
    fn set_dpi_steps(
        &mut self,
        old: &Self,
        params: &Params,
        values: &Values,
        place: usize,
        sector: u16,
    ) -> Result<(), String> {
        for (name, field) in fields(params) {
            let Field::DpiStep(at) = field else { continue };
            let name = format!("profile-{}.{name}", place + 1);
            let before = old.text(place, sector, field);
            let wanted = values.get(&name).unwrap_or(&before);
            let steps = steps(self.sector(sector));
            if *wanted == before && steps == self::steps(old.sector(sector)) {
                continue;
            }
            let step = steps.iter().position(|dpi| dpi.to_string() == *wanted);
            let number = match step.and_then(|step| u8::try_from(step).ok()) {
                Some(number) => number,
                // It pointed at nothing, and goes on to do so.
                None if *wanted == before && before == "none" => {
                    let data = self.sector(sector);
                    let number = data.get(at).copied().unwrap_or_default();
                    if usize::from(number) < steps.len() { u8::MAX } else { number }
                }
                None => {
                    let list = self.text(place, sector, Field::Dpi);
                    return Err(format!("{name}: {wanted} is not in the DPI list `{list}`"));
                }
            };
            let data = self.sectors.get_mut(&sector).ok_or("no such sector")?;
            put(data, at, &[number])?;
        }
        Ok(())
    }

    /// Puts all macros into sectors that are free now, equal ones once, and points the buttons at
    /// them. One that glint does not understand stays where it is.
    fn place_macros(
        &mut self,
        old: &Self,
        mut new: BTreeMap<(u16, usize), Vec<u8>>,
    ) -> Result<(), String> {
        for (button, place) in self.macros() {
            if let Some(bytes) = old.macro_bytes(place) {
                new.entry(button).or_insert_with(|| bytes.to_vec());
            }
        }
        let used = old.macro_sectors();
        let own = self.geometry.profiles + 1..self.geometry.sectors;
        let mut free = own.filter(|number| !used.contains(number));
        let mut next = || free.next().ok_or("the macros do not fit into the mouse");
        let mut places = BTreeMap::new();
        let mut number = next()?;
        let mut sector: Sector = Vec::new();
        let space = self.geometry.size - 2;
        let mut filled = Vec::new();
        for ((profile, at), bytes) in new {
            let place = match places.get(&bytes) {
                Some(place) => *place,
                None => {
                    if bytes.len() > space {
                        return Err(format!("a macro is longer than {} steps", space / 3));
                    }
                    if sector.len() + bytes.len() > space {
                        filled.push((number, std::mem::take(&mut sector)));
                        number = next()?;
                    }
                    let place = (number, sector.len());
                    sector.extend(&bytes);
                    places.insert(bytes, place);
                    place
                }
            };
            let slot = action::macro_slot(place.0, place.1).ok_or("a macro is out of reach")?;
            let data = self.sectors.get_mut(&profile).ok_or("no such sector")?;
            put(data, at, &slot)?;
        }
        filled.push((number, sector));
        for (number, mut sector) in filled {
            sector.resize(self.geometry.size, 0xff);
            self.sectors.insert(number, sector);
        }
        Ok(())
    }

    /// The sectors to write for `new`, in the order in which G HUB does it: macros, profiles and
    /// the directory at the end. So nothing points at what is not there yet.
    ///
    /// Missing sectors come with any change, or alone to `repair`.
    pub fn changes(&self, new: &Self, repair: bool) -> Vec<(u16, Sector)> {
        let differs = |number: &u16| self.sectors.get(number) != new.sectors.get(number);
        let any = repair || new.sectors.keys().any(differs);
        let changed = new.sectors.iter();
        let changed = changed.filter(|(n, _)| differs(n) || any && self.missing.contains(n));
        let mut changed: Vec<_> = changed.map(|(n, data)| (*n, data.clone())).collect();
        changed.sort_by_key(|(number, _)| match *number {
            DIRECTORY => 2,
            n if n <= self.geometry.profiles => 1,
            _ => 0,
        });
        changed
    }

    /// The DPI a profile starts with.
    pub fn default_dpi(&self, profile: u16) -> Option<u16> {
        let data = self.sectors.get(&profile)?;
        let step = usize::from(*data.get(DEFAULT_DPI)?);
        steps(data).get(step).copied()
    }
}

/// A list as G HUB writes it, with every profile enabled, as from the factory.
fn new_directory(geometry: Geometry) -> Sector {
    let entries = (1..=geometry.profiles).flat_map(|number| {
        let [high, low] = number.to_be_bytes();
        [high, low, 1, 0]
    });
    let mut directory: Sector = entries.chain([0xff, 0xff, 0, 0]).collect();
    directory.resize(geometry.size, 0xff);
    sign(&mut directory);
    directory
}

/// The DPI list. Unused places at its end are 0.
fn steps(profile: &[u8]) -> Vec<u16> {
    let steps = profile.get(DPI..DPI + 2 * DPI_STEPS).unwrap_or_default();
    let steps = steps.as_chunks::<2>().0.iter().map(|s| u16::from_le_bytes(*s));
    steps.take_while(|dpi| *dpi != 0).collect()
}

fn raw(bytes: &[u8]) -> String {
    format!("raw {}", hex(bytes))
}

fn accepts(field: Field, range: DpiRange) -> String {
    match field {
        Field::Enabled => "yes or no".into(),
        Field::Name => "at most 23 letters".into(),
        Field::Rate => {
            let rates: Vec<_> = RATES.iter().map(|(rate, _)| *rate).collect();
            format!("{} reports per second", rates.join(", "))
        }
        Field::Dpi => format!("1 to {DPI_STEPS} numbers, {range}"),
        Field::DpiStep(_) => "a number from the DPI list of the profile".into(),
        Field::Button(_) => action::ACCEPTS.into(),
        Field::Light(_) => light::ACCEPTS.into(),
    }
}
