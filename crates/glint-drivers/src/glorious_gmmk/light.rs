//! Effects and colors, as text and as stored by the keyboard.

use glint_core::Rgb;

/// Effects by their number, and whether they take a color.
const EFFECTS: [(&str, bool); 19] = [
    ("off", false),
    ("glorious", false),
    ("wave-1", true),
    ("wave-2", true),
    ("spiral", true),
    ("acid", false),
    ("breathing", true),
    ("fixed", true),
    ("ripple", true),
    ("pass-without-trace", true),
    ("fast-run", true),
    ("matrix-1", true),
    ("matrix-2", true),
    ("rainbow", false),
    ("heartbeat", false),
    ("digital", true),
    ("kamehameha", true),
    ("ping-pong", true),
    ("surmount", true),
];

/// Bytes that belong to an effect: 100 minus the speed, brightness in 20 steps, whether it has all
/// colors, and one color.
pub type Data = [u8; 10];

const BREATHING: u8 = 0xfe;
const STEADY: u8 = 0xff;

pub fn accepts() -> String {
    let (colored, others): (Vec<_>, Vec<_>) = EFFECTS.iter().partition(|(_, colored)| *colored);
    let names = |list: Vec<&(&'static str, bool)>| {
        let names: Vec<_> = list.iter().map(|(name, _)| *name).collect();
        names.join(", ")
    };
    format!(
        "`wave-1 #ff0000 speed 50% brightness 100%`, or `rainbow` in place of the color. The same \
         for {}. Without a color: {}. Brightness goes in steps of 5%",
        names(colored),
        names(others)
    )
}

pub fn is_known(effect: u8) -> bool {
    usize::from(effect) < EFFECTS.len()
}

/// `None` for something glint does not know. The keyboard and its Fn keys use only the brightness
/// of the layer, `level`. The one of the effect can be out of date.
pub fn text(effect: u8, level: u8, data: Data) -> Option<String> {
    let (name, colored) = EFFECTS.get(usize::from(effect))?;
    if effect == 0 {
        return Some((*name).into());
    }
    let [slow, _, all_colors, .., r, g, b] = data;
    let speed = 100_u8.checked_sub(slow)?;
    let brightness = level.checked_mul(5).filter(|percent| *percent <= 100)?;
    let color = match (colored, all_colors) {
        (false, _) => String::new(),
        (true, 0) => format!(" #{r:02x}{g:02x}{b:02x}"),
        (true, 1) => " rainbow".into(),
        _ => return None,
    };
    Some(format!("{name}{color} speed {speed}% brightness {brightness}%"))
}

/// The number of the effect, and its bytes. `off` leaves them as they are.
pub fn parse(text: &str) -> Result<(u8, Option<Data>), String> {
    let parsed = || {
        let words: Vec<_> = text.split_whitespace().collect();
        let (name, rest) = words.split_first()?;
        let effect = EFFECTS.iter().position(|(known, _)| known == name)?;
        let (_, colored) = EFFECTS.get(effect)?;
        let effect = u8::try_from(effect).ok()?;
        if effect == 0 {
            return rest.is_empty().then_some((effect, None));
        }
        let (color, rest) = match (colored, rest) {
            (true, [color, rest @ ..]) => (Some(*color), rest),
            (true, []) => return None,
            (false, rest) => (None, rest),
        };
        let percent = |text: &str| {
            let percent = text.strip_suffix('%')?.parse::<u8>().ok()?;
            (percent <= 100).then_some(percent)
        };
        let ["speed", speed, "brightness", brightness] = rest else {
            return None;
        };
        let (speed, brightness) = (percent(speed)?, percent(brightness)?);
        if brightness % 5 != 0 {
            return None;
        }
        let (slow, level) = (100 - speed, brightness / 5);
        let data = match color {
            // As Glorious CORE does. Without it, `heartbeat` would be black.
            None | Some("rainbow") => [slow, level, 1, 0, 1, 0, 0, 0, 0, 0],
            Some(color) => {
                let Rgb { r, g, b } = Rgb::try_from(color.to_string()).ok()?;
                [slow, level, 0, 0, 0, 0, 0, r, g, b]
            }
        };
        Some((effect, Some(data)))
    };
    parsed().ok_or_else(|| format!("`{text}` is not {}", accepts()))
}

/// The color of one light, which covers the effect.
pub type Color = [u8; 5];

pub const COLOR_ACCEPTS: &str = "`#ff0000`, `breathing #ff0000`, or none to show the effect";

pub fn color_text(color: Color) -> Option<String> {
    match color {
        // Never written, or no color.
        [0xff, 0xff, 0xff, 0xff, 0xff] | [0, ..] => Some("none".into()),
        [STEADY, _, r, g, b] => Some(format!("#{r:02x}{g:02x}{b:02x}")),
        [BREATHING, _, r, g, b] => Some(format!("breathing #{r:02x}{g:02x}{b:02x}")),
        _ => None,
    }
}

pub fn parse_color(text: &str, index: u8) -> Result<Color, String> {
    let (kind, color) = match text.split_once(' ') {
        Some(("breathing", color)) => (BREATHING, color.trim()),
        _ => (STEADY, text),
    };
    if text == "none" {
        return Ok([0; 5]);
    }
    let color = Rgb::try_from(color.to_string());
    let Rgb { r, g, b } = color.map_err(|_| format!("`{text}` is not {COLOR_ACCEPTS}"))?;
    Ok([kind, index, r, g, b])
}
