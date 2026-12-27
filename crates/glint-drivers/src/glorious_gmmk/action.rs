//! What a key does, as text and as stored by the keyboard.

use glint_core::keys::{self, Step};

/// Kind and value of a key.
pub type Slot = [u8; 2];

const KEY: u8 = 1;
const MODIFIER: u8 = 2;
const MEDIA: u8 = 3;
const MACRO: u8 = 5;
/// Plus the modifiers that are held with a key. Only the left ones have a bit.
const COMBINATION: u8 = 0xe0;
const LEFT: u8 = 0x0f;
const FN: Slot = [KEY, 0xa0];
/// What the keyboard has where there is no key.
const UNUSED: Slot = [0xff, 0xff];

const NAMED: &[(Slot, &str)] = &[
    ([KEY, 0], "none"),
    (FN, "fn"),
    ([8, 1], "previous-profile"),
    ([8, 2], "next-profile"),
    ([8, 3], "previous-layer"),
    ([8, 4], "next-layer"),
    ([9, 1], "mouse-left"),
    ([9, 2], "mouse-right"),
    ([9, 3], "mouse-middle"),
    ([9, 4], "mouse-back"),
    ([9, 5], "mouse-forward"),
    ([9, 6], "scroll-up"),
    ([9, 7], "scroll-down"),
];

/// The media functions the keyboard has, by their place in its list.
const MEDIA_USAGES: [u16; 18] = [
    0x183, 0x0cd, 0x0e2, 0x0e9, 0x0ea, 0x0b7, 0x0b6, 0x0b5, 0x223, 0x227, 0x226, 0x224, 0x225,
    0x22a, 0x221, 0x194, 0x192, 0x18a,
];

pub const ACCEPTS: &str = "`key ctrl+c`, `media volume-up`, mouse-left, mouse-right, \
    mouse-middle, mouse-back, mouse-forward, scroll-up, scroll-down, next-profile, \
    previous-profile, next-layer, previous-layer, fn, none, or a macro such as \
    `macro +shift +a 50ms -a -shift`, also `macro-while-held` and `macro-toggle`";

/// How often a macro runs.
const MODES: &[(u16, &str)] = &[
    (1, "macro"),
    (0xffff, "macro-while-held"),
    (0, "macro-toggle"),
];

const PRESSED: u8 = 0x80;
const LONGEST: u16 = 0x7fff;
/// The keyboard needs an empty step at the end.
const MOST_STEPS: usize = 81;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Slot(Slot),
    /// The steps are stored elsewhere, and the slot has their number.
    Macro { mode: u16, steps: Vec<u8> },
}

/// The number of the macro of a slot.
pub fn macro_number(slot: Slot) -> Option<u8> {
    match slot {
        [MACRO, number] => Some(number),
        _ => None,
    }
}

pub fn macro_slot(number: u8) -> Slot {
    [MACRO, number]
}

/// The text of a slot that is no macro. `None` for something glint does not know.
pub fn text(slot: Slot) -> Option<String> {
    if let Some((_, name)) = NAMED.iter().find(|(known, _)| *known == slot) {
        return Some((*name).into());
    }
    match slot {
        UNUSED => Some("none".into()),
        [KEY, key @ (4..=0x9f | 0xe0..=0xe7)] | [MODIFIER, key @ 0xe0..=0xe7] => {
            Some(format!("key {}", keys::key_name(key)))
        }
        [MEDIA, index] => {
            let usage = MEDIA_USAGES.get(usize::from(index))?;
            Some(format!("media {}", keys::media_name(*usage)))
        }
        [kind @ 0xe1..=0xef, key @ 4..=0x9f] => {
            Some(format!("key {}", keys::combination_name(kind & LEFT, key)))
        }
        _ => None,
    }
}

pub fn parse(text: &str) -> Result<Action, String> {
    let (kind, rest) = text.split_once(' ').unwrap_or((text, ""));
    let unknown = || format!("`{text}` is not one of: {ACCEPTS}");
    if let Some((mode, _)) = MODES.iter().find(|(_, name)| *name == kind) {
        let steps = parse_macro(rest)?;
        return Ok(Action::Macro { mode: *mode, steps });
    }
    let slot = match (kind, rest) {
        ("key", keys) => match keys::combination(keys).ok_or_else(unknown)? {
            (0, key @ 4..=0x9f) => [KEY, key],
            (modifier, 0) if modifier.is_power_of_two() => {
                let bit = u8::try_from(modifier.trailing_zeros()).unwrap_or(0);
                [MODIFIER, 0xe0 + bit]
            }
            (held @ 1..=LEFT, key @ 4..=0x9f) => [COMBINATION | held, key],
            _ => {
                return Err(format!(
                    "the keyboard cannot store `{text}`, only one key with ctrl, shift, alt and super"
                ));
            }
        },
        ("media", name) => {
            let usage = keys::media(name).ok_or_else(unknown)?;
            let index = MEDIA_USAGES.iter().position(|known| *known == usage);
            let index = index.and_then(|index| u8::try_from(index).ok());
            [MEDIA, index.ok_or_else(unknown)?]
        }
        (name, "") => {
            let named = NAMED.iter().find(|(_, known)| *known == name);
            named.ok_or_else(unknown)?.0
        }
        _ => return Err(unknown()),
    };
    Ok(Action::Slot(slot))
}

/// The text of a macro. `None` if glint does not know a part of it.
pub fn macro_text(mode: u16, stored: &[u8]) -> Option<String> {
    let (_, name) = MODES.iter().find(|(known, _)| *known == mode)?;
    let mut text = String::from(*name);
    for step in stored.as_chunks::<3>().0 {
        let [high, low, key] = *step;
        if key == 0 {
            break;
        }
        if !matches!(key, 4..=0x9f | 0xe0..=0xe7) {
            return None;
        }
        let step = if high & PRESSED != 0 {
            Step::Press(key)
        } else {
            Step::Release(key)
        };
        text += &format!(" {step}");
        // The keyboard always waits this long.
        match u16::from_be_bytes([high & !PRESSED, low]) {
            0 | 1 => {}
            time => text += &format!(" {}", Step::Wait(time)),
        }
    }
    Some(text)
}

/// Each step has the time after it.
fn parse_macro(text: &str) -> Result<Vec<u8>, String> {
    let mut steps: Vec<(u8, u8, u16)> = Vec::new();
    for step in keys::steps(text)? {
        match step {
            Step::Press(key) => steps.push((PRESSED, key, 0)),
            Step::Release(key) => steps.push((0, key, 0)),
            Step::Wait(time) => {
                let last = steps.last_mut();
                let (.., wait) = last.ok_or("a macro of this keyboard begins with a key")?;
                let sum = wait.checked_add(time).filter(|sum| *sum <= LONGEST);
                *wait = sum.ok_or_else(|| format!("a macro waits at most {LONGEST}ms at once"))?;
            }
        }
    }
    if steps.len() > MOST_STEPS {
        return Err(format!("the macro has more than {MOST_STEPS} keys"));
    }
    if let Some((.., key, _)) = steps.iter().find(|(_, key, _)| matches!(key, 0xa0..=0xdf)) {
        return Err(format!("a macro cannot have {}", keys::key_name(*key)));
    }
    let bytes = steps.into_iter().flat_map(|(pressed, key, wait)| {
        let [high, low] = wait.max(1).to_be_bytes();
        [pressed | high, low, key]
    });
    Ok(bytes.collect())
}
