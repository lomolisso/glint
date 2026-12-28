//! What a button does, as text and as stored by the mouse.

use glint_core::keys::{self, Step};

/// 4 bytes per button.
pub type Slot = [u8; 4];

const UNSET: Slot = [0xff; 4];
const MOUSE: &[(u16, &str)] = &[
    (0x01, "mouse-left"),
    (0x02, "mouse-right"),
    (0x04, "mouse-middle"),
    (0x08, "mouse-back"),
    (0x10, "mouse-forward"),
];
const SPECIAL: &[(u8, &str)] = &[
    (0x00, "none"),
    (0x01, "scroll-left"),
    (0x02, "scroll-right"),
    (0x03, "dpi-up"),
    (0x04, "dpi-down"),
    (0x07, "dpi-shift"),
    (0x0a, "next-profile"),
    (0x0b, "g-shift"),
];
pub const LEFT_CLICK: Slot = [0x80, 0x01, 0x00, 0x01];

pub const ACCEPTS: &str = "mouse-left, mouse-right, mouse-middle, mouse-back, mouse-forward, \
    scroll-left, scroll-right, dpi-up, dpi-down, dpi-shift, next-profile, g-shift, none, unset, \
    `key ctrl+c`, `media volume-up`, or a macro such as `macro +shift +a 50ms -a -shift`";

const PRESS: u8 = 0x43;
const RELEASE: u8 = 0x44;
const DELAY: u8 = 0x40;
/// Goes on in another sector. Known from libratbag, not seen in a recording.
const JUMP: u8 = 0x60;
const END: u8 = 0xff;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Slot(Slot),
    /// Steps up to the end mark. They are stored elsewhere, and the slot points at them.
    Macro(Vec<u8>),
}

/// Where the macro of a slot is: sector and offset.
pub fn macro_place(slot: Slot) -> Option<(u16, usize)> {
    match slot {
        [0, sector, 0, offset] => Some((sector.into(), offset.into())),
        _ => None,
    }
}

/// The slot for a macro, if the place can be written down.
pub fn macro_slot(sector: u16, offset: usize) -> Option<Slot> {
    Some([0, sector.try_into().ok()?, 0, offset.try_into().ok()?])
}

/// The text of a slot that is no macro. `None` for something glint does not know.
pub fn text(slot: Slot) -> Option<String> {
    let named = |name: &&str| (*name).to_string();
    match slot {
        UNSET => Some("unset".into()),
        [0x80, 0x01, high, low] => {
            let mask = u16::from_be_bytes([high, low]);
            let mouse = MOUSE.iter().find(|(m, _)| *m == mask);
            mouse.map(|(_, name)| named(name))
        }
        // Modifiers have their own byte, also alone.
        [0x80, 0x02, modifiers, key @ (0 | 4..=0xdf)] if modifiers != 0 || key != 0 => {
            Some(format!("key {}", keys::combination_name(modifiers, key)))
        }
        [0x80, 0x03, high, low] => {
            let usage = u16::from_be_bytes([high, low]);
            Some(format!("media {}", keys::media_name(usage)))
        }
        // The factory fills the rest with ff, G HUB with 00.
        [0x90, number, 0xff, 0xff] | [0x90, number, 0, 0] => {
            let special = SPECIAL.iter().find(|(n, _)| *n == number);
            special.map(|(_, name)| named(name))
        }
        _ => None,
    }
}

pub fn parse(text: &str) -> Result<Action, String> {
    let (kind, rest) = text.split_once(' ').unwrap_or((text, ""));
    let unknown = || format!("`{text}` is not one of: {ACCEPTS}");
    let slot = match (kind, rest) {
        ("macro", steps) => return parse_macro(steps).map(Action::Macro),
        ("key", keys) => {
            let (modifiers, key) = keys::combination(keys).ok_or_else(unknown)?;
            [0x80, 0x02, modifiers, key]
        }
        ("media", name) => {
            let [high, low] = keys::media(name).ok_or_else(unknown)?.to_be_bytes();
            [0x80, 0x03, high, low]
        }
        ("unset", "") => UNSET,
        (name, "") => {
            let mouse = MOUSE.iter().find(|(_, known)| *known == name);
            let special = SPECIAL.iter().find(|(_, known)| *known == name);
            match (mouse, special) {
                (Some((mask, _)), _) => {
                    let [high, low] = mask.to_be_bytes();
                    [0x80, 0x01, high, low]
                }
                (_, Some((number, _))) => [0x90, *number, 0, 0],
                _ => return Err(unknown()),
            }
        }
        _ => return Err(unknown()),
    };
    Ok(Action::Slot(slot))
}

/// The bytes of a macro with its end mark, from memory that begins with it. `None` if a step is
/// unknown or the end is missing.
pub fn macro_bytes(memory: &[u8]) -> Option<&[u8]> {
    let mut length = 0;
    loop {
        match memory.get(length..)? {
            [END, ..] => return memory.get(..=length),
            [PRESS | RELEASE, modifiers, key, ..] if *modifiers == keys::modifier_bit(*key) => {}
            [DELAY, _, _, ..] => {}
            _ => return None,
        }
        length += 3;
    }
}

/// The sectors of everything that can be a jump.
pub fn jumps(memory: &[u8]) -> impl Iterator<Item = u16> {
    let steps = memory.windows(3);
    steps.filter_map(|step| match *step {
        [JUMP, _, sector] => Some(sector.into()),
        _ => None,
    })
}

/// The text of what [`macro_bytes`] returned.
pub fn macro_text(bytes: &[u8]) -> String {
    let mut text = String::from("macro");
    for step in bytes.as_chunks::<3>().0 {
        let step = match *step {
            [PRESS, _, key] => Step::Press(key),
            [RELEASE, _, key] => Step::Release(key),
            [_, high, low] => Step::Wait(u16::from_be_bytes([high, low])),
        };
        text += &format!(" {step}");
    }
    text
}

fn parse_macro(steps: &str) -> Result<Vec<u8>, String> {
    let steps = keys::steps(steps)?.into_iter().flat_map(|step| match step {
        Step::Press(key) => [PRESS, keys::modifier_bit(key), key],
        Step::Release(key) => [RELEASE, keys::modifier_bit(key), key],
        Step::Wait(time) => {
            let [high, low] = time.to_be_bytes();
            [DELAY, high, low]
        }
    });
    Ok(steps.chain([END]).collect())
}
