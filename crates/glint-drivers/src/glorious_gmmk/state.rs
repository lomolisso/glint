//! Everything the keyboard stores that glint knows, and how a new state gets there.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use glint_core::device::{Setting, Values};

use super::action::{self, Action, Slot};
use super::wire::{self, Block, COLOR_PAGE, COLOR_PAGES, KEYS, Place, Properties, Write};
use super::{Params, light};

type Result<T> = std::result::Result<T, String>;

const PROFILE: &str = "active-profile";
const LAYER: &str = "active-layer";
const POLLING: &str = "polling-rate";
const EFFECT: &str = "effect";
const COLORS: &str = "show-colors";
const LATENCY: &str = "latency";

const RATES: &[(u8, &str)] = &[(0, "1000"), (1, "500"), (2, "250"), (3, "125")];
const LATENCIES: &[(u8, &str)] = &[(2, "2ms"), (8, "8ms"), (16, "16ms")];
const SWITCH: &[(u8, &str)] = &[(0, "no"), (1, "yes")];

/// The block with the properties of all places. A byte behind them is for all places.
const SIDE_LIGHTS: usize = 0x96;
const FULL_LEVEL: u8 = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Layer {
    properties: Properties,
    effect: light::Data,
    kinds: [u8; KEYS],
    values: [u8; KEYS],
    modes: [u16; KEYS],
    colors: [light::Color; KEYS],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    active: [u8; 2],
    polling: u8,
    side_lights: u8,
    layers: BTreeMap<Place, Layer>,
    /// Only those that a key uses.
    macros: BTreeMap<u8, Vec<u8>>,
}

/// Reports that belong together, and what the keyboard has to have afterwards.
#[derive(Debug)]
pub struct Step {
    pub writes: Vec<Write>,
    /// Each with the offset of the bytes.
    pub check: Vec<(Block, usize, Vec<u8>)>,
}

/// The first bytes of an answer.
fn first<const N: usize>(data: &[u8]) -> Result<[u8; N]> {
    let start = data.first_chunk().copied();
    start.ok_or_else(|| "the answer is too short".into())
}

fn named(names: &[(u8, &str)], value: u8) -> String {
    match names.iter().find(|(known, _)| *known == value) {
        Some((_, name)) => (*name).into(),
        None => raw(&[value]),
    }
}

fn number(names: &[(u8, &str)], text: &str) -> Result<u8> {
    let found = names.iter().find(|(_, name)| *name == text);
    let found = found.map(|(number, _)| *number);
    found.ok_or_else(|| format!("`{text}` is not {}", choices(names)))
}

fn choices(names: &[(u8, &str)]) -> String {
    let names: Vec<_> = names.iter().map(|(_, name)| *name).collect();
    names.join(", ")
}

/// Something glint does not know. It stays, but nobody can enter it.
fn raw(bytes: &[u8]) -> String {
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("raw {hex}")
}

impl Layer {
    fn load(
        place: Place,
        properties: Properties,
        read: &mut impl FnMut(Block) -> super::Result<Vec<u8>>,
    ) -> super::Result<Self> {
        let invalid = super::DeviceError::Invalid;
        let effect = properties.effect;
        let effect = if light::is_known(effect) {
            first(&read(Block::Effect(effect, place))?).map_err(invalid)?
        } else {
            [0; 10]
        };
        let table = read(Block::Keys(place))?;
        let kinds = first(&table).map_err(invalid)?;
        let values = first(table.get(KEYS..).unwrap_or_default()).map_err(invalid)?;
        let table: [u8; 2 * KEYS] = first(&read(Block::Modes(place))?).map_err(invalid)?;
        let mut modes = [0; KEYS];
        for (mode, bytes) in modes.iter_mut().zip(table.as_chunks::<2>().0) {
            *mode = u16::from_be_bytes(*bytes);
        }
        let mut table = Vec::new();
        for page in 0..COLOR_PAGES {
            let page: [u8; COLOR_PAGE] =
                first(&read(Block::Colors(place, page))?).map_err(invalid)?;
            table.extend(page);
        }
        let mut colors = [[0; 5]; KEYS];
        for (color, bytes) in colors.iter_mut().zip(table.as_chunks::<5>().0) {
            *color = *bytes;
        }
        Ok(Self {
            properties,
            effect,
            kinds,
            values,
            modes,
            colors,
        })
    }

    fn slot(&self, index: usize) -> Slot {
        let at = |table: &[u8; KEYS]| table.get(index).copied().unwrap_or(0xff);
        [at(&self.kinds), at(&self.values)]
    }

    fn set_slot(&mut self, index: usize, [kind, value]: Slot) {
        for (table, new) in [(&mut self.kinds, kind), (&mut self.values, value)] {
            if let Some(byte) = table.get_mut(index) {
                *byte = new;
            }
        }
    }

    fn key_text(&self, index: usize, macros: &BTreeMap<u8, Vec<u8>>) -> String {
        let slot = self.slot(index);
        let text = match action::macro_number(slot) {
            Some(number) => {
                let mode = self.modes.get(index).copied().unwrap_or(0);
                macros.get(&number).and_then(|steps| action::macro_text(mode, steps))
            }
            None => action::text(slot),
        };
        text.unwrap_or_else(|| raw(&slot))
    }

    fn color_text(&self, index: usize) -> String {
        let color = self.colors.get(index).copied().unwrap_or_default();
        light::color_text(color).unwrap_or_else(|| raw(&color))
    }

    fn effect_text(&self) -> String {
        let Properties { effect, brightness, .. } = self.properties;
        let text = light::text(effect, brightness, self.effect);
        text.unwrap_or_else(|| raw(&[&[effect], self.effect.as_slice()].concat()))
    }

    fn table(&self) -> Vec<u8> {
        [self.kinds, self.values].concat()
    }

    fn mode_table(&self) -> Vec<u8> {
        self.modes.iter().flat_map(|mode| mode.to_be_bytes()).collect()
    }

    /// Everything but the lights and keys, by the end of its name.
    fn shown(&self) -> [(&'static str, String, String); 3] {
        let Properties {
            show_colors,
            latency,
            ..
        } = self.properties;
        [
            (EFFECT, self.effect_text(), light::accepts()),
            (COLORS, named(SWITCH, show_colors), choices(SWITCH)),
            (LATENCY, named(LATENCIES, latency), choices(LATENCIES)),
        ]
    }

    fn set(&mut self, name: &str, text: &str) -> Result<()> {
        match name {
            EFFECT => {
                let (number, data) = light::parse(text)?;
                self.properties.effect = number;
                if let Some(data) = data {
                    self.effect = data;
                    [_, self.properties.brightness, ..] = data;
                }
            }
            COLORS => self.properties.show_colors = number(SWITCH, text)?,
            _ => self.properties.latency = number(LATENCIES, text)?,
        }
        Ok(())
    }
}

impl State {
    pub fn load(mut read: impl FnMut(Block) -> super::Result<Vec<u8>>) -> super::Result<Self> {
        let invalid = super::DeviceError::Invalid;
        let active @ [profile, layer] = first(&read(Block::Active)?).map_err(invalid)?;
        if Place::new(profile, layer).is_none() {
            let message = format!("the keyboard is in profile {profile}, layer {layer}");
            return Err(invalid(message));
        }
        let [polling] = first(&read(Block::Polling)?).map_err(invalid)?;
        let block = read(Block::Properties)?;
        let mut layers = BTreeMap::new();
        for (place, own) in Place::all().zip(block.as_chunks::<{ Properties::LENGTH }>().0) {
            layers.insert(place, Layer::load(place, Properties::read(*own), &mut read)?);
        }
        let mut state = Self {
            active,
            polling,
            side_lights: block.get(SIDE_LIGHTS).copied().unwrap_or(0),
            layers,
            macros: BTreeMap::new(),
        };
        for number in state.used_macros() {
            state.macros.insert(number, read(Block::Macro(number))?);
        }
        Ok(state)
    }

    fn used_macros(&self) -> BTreeSet<u8> {
        let layers = self.layers.values();
        let slots = layers.flat_map(|layer| (0..KEYS).map(|index| layer.slot(index)));
        slots.filter_map(action::macro_number).collect()
    }

    pub fn settings(&self, params: &Params) -> Vec<Setting> {
        let setting = |name: String, value: String, accepts: String| Setting {
            name,
            value,
            stored: true,
            accepts,
        };
        let [profile, layer] = self.active;
        let mut settings = vec![
            setting(PROFILE.into(), profile.to_string(), "1, 2, 3".into()),
            setting(LAYER.into(), layer.to_string(), "1, 2, 3".into()),
            setting(POLLING.into(), named(RATES, self.polling), choices(RATES)),
        ];
        for (place, layer) in &self.layers {
            let group = group(*place);
            for (name, value, accepts) in layer.shown() {
                settings.push(setting(format!("{group}.{name}"), value, accepts));
            }
            for (name, index) in &params.keys {
                let text = layer.key_text(usize::from(*index), &self.macros);
                let accepts = action::ACCEPTS.into();
                settings.push(setting(format!("{group}.key.{name}"), text, accepts));
            }
            for (name, index) in params.lights() {
                let text = layer.color_text(usize::from(index));
                let accepts = light::COLOR_ACCEPTS.into();
                settings.push(setting(format!("{group}.color.{name}"), text, accepts));
            }
        }
        settings
    }

    /// The state with new values. One that is already there is always accepted.
    pub fn with(&self, params: &Params, values: &Values) -> Result<Self> {
        let old = self.settings(params);
        let old: BTreeMap<_, _> = old.iter().map(|s| (&*s.name, &*s.value)).collect();
        let mut new = self.clone();
        for (name, value) in values {
            if old.get(&**name) != Some(&&**value) {
                new.set(params, name, value).map_err(|e| format!("{name}: {e}"))?;
            }
        }
        let used = new.used_macros();
        new.macros.retain(|number, _| used.contains(number));
        Ok(new)
    }

    fn set(&mut self, params: &Params, name: &str, value: &str) -> Result<()> {
        let unknown = || "is not a setting of this keyboard".to_string();
        let [profile, layer] = &mut self.active;
        let digit = || match value {
            "1" => Ok(1),
            "2" => Ok(2),
            "3" => Ok(3),
            _ => Err(format!("`{value}` is not 1, 2, 3")),
        };
        match name {
            PROFILE => *profile = digit()?,
            LAYER => *layer = digit()?,
            POLLING => self.polling = number(RATES, value)?,
            _ => {
                let (place, rest) = split(name).ok_or_else(unknown)?;
                let layer = self.layers.get_mut(&place).ok_or_else(unknown)?;
                if let Some(key) = rest.strip_prefix("key.") {
                    let index = usize::from(*params.keys.get(key).ok_or_else(unknown)?);
                    match action::parse(value)? {
                        Action::Slot(slot) => layer.set_slot(index, slot),
                        Action::Macro { mode, steps } => {
                            if let Some(old) = layer.modes.get_mut(index) {
                                *old = mode;
                            }
                            let number = self.place_macro(steps)?;
                            if let Some(layer) = self.layers.get_mut(&place) {
                                layer.set_slot(index, action::macro_slot(number));
                            }
                        }
                    }
                } else if let Some(light) = rest.strip_prefix("color.") {
                    let index = params.lights().find(|(known, _)| *known == light);
                    let (_, index) = index.ok_or_else(unknown)?;
                    let color = light::parse_color(value, index)?;
                    if let Some(old) = layer.colors.get_mut(usize::from(index)) {
                        *old = color;
                    }
                } else {
                    layer.set(rest, value)?;
                }
            }
        }
        Ok(())
    }

    /// The number of a macro with these steps. A new one gets a number that no key had before, so
    /// the old macros work until the keys change.
    fn place_macro(&mut self, steps: Vec<u8>) -> Result<u8> {
        let mut padded = steps;
        padded.resize(wire::LENGTH - 8, 0);
        if let Some((number, _)) = self.macros.iter().find(|(_, known)| **known == padded) {
            return Ok(*number);
        }
        let free = (1..=u8::MAX).find(|number| !self.macros.contains_key(number));
        let free = free.ok_or("the keyboard has no room for more macros")?;
        self.macros.insert(free, padded);
        Ok(free)
    }

    /// What has to be sent to get to `new`. `reload` also makes the keyboard load what it has.
    pub fn steps(&self, new: &Self, reload: bool) -> VecDeque<Step> {
        let mut steps = VecDeque::new();
        for (number, data) in &new.macros {
            if self.macros.get(number) != Some(data) {
                steps.push_back(Step {
                    writes: vec![wire::macro_steps(*number, data)],
                    check: vec![(Block::Macro(*number), 0, data.clone())],
                });
            }
        }
        for ((place, old), layer) in self.layers.iter().zip(new.layers.values()) {
            steps.extend(layer.steps(old, *place, new.side_lights));
        }
        if self.polling != new.polling {
            steps.push_back(Step {
                writes: vec![wire::polling(new.polling)],
                check: vec![(Block::Polling, 0, vec![new.polling])],
            });
        }
        let [profile, layer] = new.active;
        if (reload || !steps.is_empty() || self.active != new.active)
            && let Some(active) = Place::new(profile, layer)
        {
            steps.push_back(Step {
                writes: vec![wire::select(active)],
                check: vec![(Block::Active, 0, new.active.to_vec())],
            });
        }
        steps
    }
}

impl Layer {
    fn steps(&self, old: &Self, place: Place, side_lights: u8) -> Vec<Step> {
        let mut steps = Vec::new();
        if self.modes != old.modes {
            let table = self.mode_table();
            steps.push(Step {
                writes: vec![wire::modes(place, &table)],
                check: vec![(Block::Modes(place), 0, table)],
            });
        }
        if (self.kinds, self.values) != (old.kinds, old.values) {
            let table = self.table();
            steps.push(Step {
                writes: vec![wire::keys(place, &table)],
                check: vec![(Block::Keys(place), 0, table)],
            });
        }
        if self.colors != old.colors {
            steps.push(self.color_step(place));
        }
        if (self.properties, self.effect) != (old.properties, old.effect) {
            let own = &self.properties;
            let effect = own.effect;
            // The second goes to the place of the first.
            let mut writes = vec![wire::properties(place, own, side_lights)];
            let at = Properties::LENGTH * place.index();
            let head = vec![effect, own.lock, own.show_colors];
            let rest = vec![own.brightness, own.other, own.latency];
            let mut check = vec![
                (Block::Properties, at + 2, head),
                (Block::Properties, at + 7, rest),
            ];
            let known = effect != 0 && light::is_known(effect);
            if known && (effect, self.effect) != (old.properties.effect, old.effect) {
                writes.push(wire::effect(effect, &self.effect));
                check.push((Block::Effect(effect, place), 0, self.effect.to_vec()));
            }
            steps.push(Step { writes, check });
        }
        steps
    }

    fn color_step(&self, place: Place) -> Step {
        let level = self.properties.color_level;
        let level = if (1..=FULL_LEVEL).contains(&level) {
            level
        } else {
            FULL_LEVEL
        };
        // Places that were never written would be white.
        let clean = |color: &light::Color| if *color == [0xff; 5] { [0; 5] } else { *color };
        let table: Vec<u8> = self.colors.iter().flat_map(clean).collect();
        let pages = || (0..COLOR_PAGES).zip(table.chunks(COLOR_PAGE));
        Step {
            writes: pages().map(|(page, data)| wire::colors(place, page, level, data)).collect(),
            check: pages().map(|(page, data)| (Block::Colors(place, page), 0, data.to_vec())).collect(),
        }
    }
}

fn group(place: Place) -> String {
    let [profile, layer] = place.numbers();
    format!("profile-{profile}.layer-{layer}")
}

/// The place in the name of a setting, and the rest of the name.
fn split(name: &str) -> Option<(Place, &str)> {
    Place::all().find_map(|place| {
        let rest = name.strip_prefix(&group(place))?.strip_prefix('.')?;
        Some((place, rest))
    })
}

/// Whether there is a setting with this name.
pub fn has(params: &Params, name: &str) -> bool {
    if [PROFILE, LAYER, POLLING].contains(&name) {
        return true;
    }
    let Some((_, rest)) = split(name) else {
        return false;
    };
    match rest.split_once('.') {
        Some(("key", key)) => params.keys.contains_key(key),
        Some(("color", light)) => params.lights().any(|(known, _)| known == light),
        Some(_) => false,
        None => [EFFECT, COLORS, LATENCY].contains(&rest),
    }
}
