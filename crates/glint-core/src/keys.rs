//! Names of keys and media functions, with their numbers from the USB HID usage tables.

use std::fmt;

/// Keys by HID usage, page 7.
const KEYS: &[(u8, &str)] = &[
    (0x28, "enter"),
    (0x29, "esc"),
    (0x2a, "backspace"),
    (0x2b, "tab"),
    (0x2c, "space"),
    (0x2d, "minus"),
    (0x2e, "equal"),
    (0x2f, "left-bracket"),
    (0x30, "right-bracket"),
    (0x31, "backslash"),
    (0x33, "semicolon"),
    (0x34, "quote"),
    (0x35, "grave"),
    (0x36, "comma"),
    (0x37, "period"),
    (0x38, "slash"),
    (0x39, "caps-lock"),
    (0x46, "print-screen"),
    (0x47, "scroll-lock"),
    (0x48, "pause"),
    (0x49, "insert"),
    (0x4a, "home"),
    (0x4b, "page-up"),
    (0x4c, "delete"),
    (0x4d, "end"),
    (0x4e, "page-down"),
    (0x4f, "right"),
    (0x50, "left"),
    (0x51, "down"),
    (0x52, "up"),
    (0x53, "num-lock"),
    (0x54, "keypad-slash"),
    (0x55, "keypad-asterisk"),
    (0x56, "keypad-minus"),
    (0x57, "keypad-plus"),
    (0x58, "keypad-enter"),
    (0x63, "keypad-period"),
    (0x64, "non-us-backslash"),
    (0x65, "menu"),
];

/// Modifier keys. Position n is bit n of a modifier byte and usage 0xe0 + n.
const MODIFIERS: [&str; 8] = [
    "ctrl",
    "shift",
    "alt",
    "super",
    "right-ctrl",
    "right-shift",
    "right-alt",
    "right-super",
];

/// Media functions by HID usage, page 12.
const MEDIA: &[(u16, &str)] = &[
    (0xb5, "next-track"),
    (0xb6, "previous-track"),
    (0xb7, "stop"),
    (0xcd, "play-pause"),
    (0xe2, "mute"),
    (0xe9, "volume-up"),
    (0xea, "volume-down"),
    (0x183, "media-player"),
    (0x18a, "mail"),
    (0x192, "calculator"),
    (0x194, "files"),
    (0x221, "search"),
    (0x223, "browser-home"),
    (0x224, "browser-back"),
    (0x225, "browser-forward"),
    (0x226, "browser-stop"),
    (0x227, "browser-refresh"),
];

fn hex(name: &str) -> Option<u16> {
    u16::from_str_radix(name.strip_prefix("0x")?, 16).ok()
}

/// The name of a key without its modifiers, or its number as `0x..`.
pub fn key_name(usage: u8) -> String {
    match usage {
        0x04..=0x1d => char::from(b'a' + usage - 0x04).into(),
        0x1e..=0x26 => char::from(b'1' + usage - 0x1e).into(),
        0x27 => "0".into(),
        0x3a..=0x45 => format!("f{}", usage - 0x3a + 1),
        0x68..=0x73 => format!("f{}", usage - 0x68 + 13),
        0x59..=0x61 => format!("keypad-{}", usage - 0x59 + 1),
        0x62 => "keypad-0".into(),
        0xe0..=0xe7 => MODIFIERS
            .get(usize::from(usage - 0xe0))
            .map_or_else(String::new, ToString::to_string),
        _ => match KEYS.iter().find(|(number, _)| *number == usage) {
            Some((_, name)) => (*name).into(),
            None => format!("{usage:#04x}"),
        },
    }
}

/// The usage of a key, by name or as `0x..`.
pub fn key(name: &str) -> Option<u8> {
    let known = (0x04..=0xe7).find(|usage| key_name(*usage) == name);
    known.or_else(|| hex(name)?.try_into().ok().filter(|usage| *usage >= 0x04))
}

/// The bit of a modifier key in a modifier byte, 0 for any other key.
pub fn modifier_bit(usage: u8) -> u8 {
    match usage {
        0xe0..=0xe7 => 1 << (usage - 0xe0),
        _ => 0,
    }
}

/// Such as `ctrl+shift+a`. Without a usage only the modifiers.
pub fn combination_name(modifiers: u8, usage: u8) -> String {
    let held = (0xe0..=0xe7).filter(|m| modifiers & modifier_bit(*m) != 0);
    let last = (usage != 0).then_some(usage);
    let names: Vec<_> = held.chain(last).map(key_name).collect();
    names.join("+")
}

/// Modifier byte and usage of something like `ctrl+shift+a`. Modifiers alone have usage 0, because
/// a report has no other place for them.
pub fn combination(text: &str) -> Option<(u8, u8)> {
    let (held, last) = match text.rsplit_once('+') {
        Some((held, last)) => (Some(held), last),
        None => (None, text),
    };
    let mut modifiers = 0;
    for name in held.into_iter().flat_map(|held| held.split('+')) {
        match modifier_bit(key(name)?) {
            0 => return None,
            bit => modifiers |= bit,
        }
    }
    let last = key(last)?;
    match modifier_bit(last) {
        0 => Some((modifiers, last)),
        bit => Some((modifiers | bit, 0)),
    }
}

/// The name of a media function, or its number as `0x..`.
pub fn media_name(usage: u16) -> String {
    match MEDIA.iter().find(|(number, _)| *number == usage) {
        Some((_, name)) => (*name).into(),
        None => format!("{usage:#06x}"),
    }
}

/// The usage of a media function, by name or as `0x..`.
pub fn media(name: &str) -> Option<u16> {
    let known = MEDIA.iter().find(|(_, known)| *known == name);
    known.map(|(usage, _)| *usage).or_else(|| hex(name))
}

/// A piece of a macro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Press(u8),
    Release(u8),
    /// Milliseconds.
    Wait(u16),
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Press(key) => write!(f, "+{}", key_name(*key)),
            Self::Release(key) => write!(f, "-{}", key_name(*key)),
            Self::Wait(time) => write!(f, "{time}ms"),
        }
    }
}

/// Reads steps such as `+shift +a 50ms -a -shift`. Every key must be released again, or it would
/// stay pressed until the device is unplugged.
pub fn steps(text: &str) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    let mut held = Vec::new();
    for word in text.split_whitespace() {
        let unknown = || format!("`{word}` in a macro is not `+key`, `-key` or a time as `50ms`");
        steps.push(if let Some(name) = word.strip_prefix('+') {
            let key = key(name).ok_or_else(unknown)?;
            if held.contains(&key) {
                return Err(format!("the macro presses {name} twice"));
            }
            held.push(key);
            Step::Press(key)
        } else if let Some(name) = word.strip_prefix('-') {
            let key = key(name).ok_or_else(unknown)?;
            let at = held.iter().position(|h| *h == key);
            held.remove(at.ok_or_else(|| format!("the macro releases {name} before pressing it"))?);
            Step::Release(key)
        } else {
            let time = word.strip_suffix("ms").and_then(|n| n.parse().ok());
            Step::Wait(time.ok_or_else(unknown)?)
        });
    }
    match held.first() {
        Some(key) => Err(format!("the macro never releases {}", key_name(*key))),
        None => Ok(steps),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_leads_back_to_its_number() {
        for usage in 0x04..=0xff {
            assert_eq!(key(&key_name(usage)), Some(usage), "{usage:#x}");
        }
        for usage in 0..=0x300 {
            assert_eq!(media(&media_name(usage)), Some(usage), "{usage:#x}");
        }
    }

    #[test]
    fn combinations() {
        assert_eq!(combination("a"), Some((0, 0x04)));
        assert_eq!(combination("ctrl+shift+f13"), Some((0b11, 0x68)));
        assert_eq!(combination("super+d"), Some((0x08, 0x07)));
        assert_eq!(combination("right-super+0"), Some((0x80, 0x27)));
        assert_eq!(combination_name(0b11, 0x68), "ctrl+shift+f13");
        assert_eq!(combination("ctrl"), Some((0x01, 0)));
        assert_eq!(combination("ctrl+shift"), Some((0x03, 0)));
        assert_eq!(combination_name(0x01, 0), "ctrl");
        assert_eq!(combination_name(0x03, 0), "ctrl+shift");
        for wrong in ["", "+", "ctrl+", "a+b", "nope", "0x", "0x100", "0x00"] {
            assert_eq!(combination(wrong), None, "{wrong}");
        }
    }
}
