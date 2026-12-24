//! What a light does by itself, as text and as stored by the mouse.

use glint_core::Rgb;

/// 11 bytes per light.
pub type Slot = [u8; 11];

pub const ACCEPTS: &str = "off, `fixed #ff0000`, `breathing #ff0000 5000ms 100%` or \
    `cycle 8000ms 100%`, with 1000 to 20000 ms. Without percent the light has its factory brightness";

const FIXED: u8 = 0x01;
const CYCLE: u8 = 0x03;
const BREATHING: u8 = 0x0a;

/// `None` for something glint does not know.
pub fn text(slot: Slot) -> Option<String> {
    let color = |r, g, b| format!("#{r:02x}{g:02x}{b:02x}");
    // The factory leaves the brightness at 0.
    let end = |high, low, brightness| {
        let period = u16::from_be_bytes([high, low]);
        match brightness {
            0 => format!("{period}ms"),
            _ => format!("{period}ms {brightness}%"),
        }
    };
    match slot {
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0] => Some("off".into()),
        [FIXED, r, g, b, 0, 0, 0, 0, 0, 0, 0] => Some(format!("fixed {}", color(r, g, b))),
        [BREATHING, r, g, b, high, low, 0, level, 0, 0, 0] => {
            let (color, end) = (color(r, g, b), end(high, low, level));
            Some(format!("breathing {color} {end}"))
        }
        [CYCLE, 0, 0, 0, 0, 0, high, low, level, 0, 0] => {
            Some(format!("cycle {}", end(high, low, level)))
        }
        _ => None,
    }
}

pub fn parse(text: &str) -> Result<Slot, String> {
    let slot = || {
        let words: Vec<_> = text.split_whitespace().collect();
        let color = |text: &&str| Rgb::try_from((*text).to_string()).ok();
        let period = |text: &&str| {
            let period = text.strip_suffix("ms")?.parse::<u16>().ok()?;
            let good = (1000..=20000).contains(&period);
            good.then(|| period.to_be_bytes())
        };
        let level = |rest: &[&str]| match rest {
            [] => Some(0),
            [text] => {
                let level = text.strip_suffix('%')?.parse::<u8>().ok()?;
                (1..=100).contains(&level).then_some(level)
            }
            _ => None,
        };
        Some(match words.as_slice() {
            ["off"] => [0; 11],
            ["fixed", c] => {
                let c = color(c)?;
                [FIXED, c.r, c.g, c.b, 0, 0, 0, 0, 0, 0, 0]
            }
            ["breathing", c, p, l @ ..] => {
                let (c, [high, low]) = (color(c)?, period(p)?);
                [BREATHING, c.r, c.g, c.b, high, low, 0, level(l)?, 0, 0, 0]
            }
            ["cycle", p, l @ ..] => {
                let [high, low] = period(p)?;
                [CYCLE, 0, 0, 0, 0, 0, high, low, level(l)?, 0, 0]
            }
            _ => return None,
        })
    };
    slot().ok_or_else(|| format!("`{text}` is not one of: {ACCEPTS}"))
}
