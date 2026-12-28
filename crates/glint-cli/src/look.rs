use std::fs;
use std::path::{Path, absolute};

use anyhow::{Context, Result, bail, ensure};
use glint_client::types::{Device, Light, Look, Segment};
use glint_core::Rgb;
use serde::Deserialize;
use toml::Spanned;
use toml::de::{DeTable, DeValue, Deserializer};

/// Reads a look file. Pictures are relative to it.
pub fn read(file: &Path) -> Result<Look> {
    let text =
        fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?;
    let mut look =
        parse(&text).with_context(|| format!("{} is not a valid look", file.display()))?;
    let dir = file.parent().unwrap_or(Path::new(""));
    for screen in &mut look.screens {
        let Some(picture) = &mut screen.picture else {
            continue;
        };
        let path = absolute(dir.join(&picture))?;
        let path = path.to_str().context("a picture path is not UTF-8")?;
        *picture = path.into();
    }
    Ok(look)
}

/// `[gradients]` is known only here. Each light that names one gets its colors.
fn parse(text: &str) -> Result<Look> {
    let mut file = DeTable::parse(text)?;
    let gradients = match file.get_mut().remove("gradients").map(Spanned::into_inner) {
        None => DeTable::new(),
        Some(DeValue::Table(gradients)) => gradients,
        Some(_) => bail!("`gradients` is not a table"),
    };
    if let Some(DeValue::Array(lights)) = file.get_mut().get_mut("lights").map(Spanned::get_mut) {
        let lights = lights.iter_mut().map(Spanned::get_mut);
        for light in lights {
            if let DeValue::Table(light) = light
                && let Some(stops) = light.get_mut("stops")
                && let DeValue::String(name) = stops.get_ref()
            {
                let gradient = gradients.get(name.as_ref());
                *stops = gradient
                    .with_context(|| format!("there is no gradient `{name}`"))?
                    .clone();
            }
        }
    }
    Look::deserialize(Deserializer::from(file)).map_err(|mut error| {
        // Shows the line.
        error.set_input(Some(text));
        error.into()
    })
}

/// `#rrggbb`. The `#` may be missing, since shells take it as the start of a comment.
pub fn color(text: &str) -> Result<String, String> {
    let digits = text.strip_prefix('#').unwrap_or(text);
    Rgb::try_from(format!("#{digits}")).map(String::from)
}

/// The look with all lights replaced by one color. Screens stay.
pub fn one_color(look: Look, devices: &[Device], color: String) -> Result<Look> {
    let zones = devices
        .iter()
        .flat_map(|d| d.zones.iter().map(move |z| (d, z)));
    let order: Vec<_> = zones
        .map(|(device, zone)| Segment {
            device: device.name.clone(),
            zone: zone.name.clone(),
            leds: None,
        })
        .collect();
    ensure!(
        !order.is_empty(),
        "glint controls no device with lights. `glint status` shows which ones are disabled."
    );
    let light = Light {
        effect: "static".into(),
        colors: vec![color],
        speed: None,
        brightness: None,
        sensor: None,
        direction: None,
        stops: Vec::new(),
        order,
    };
    Ok(Look {
        lights: vec![light],
        ..look
    })
}

#[cfg(test)]
mod tests {
    use glint_client::types::{Direction, Gauge, Orbit, Overlay, Panel, Screen, SensorRef, Stop};

    use super::*;

    #[cfg(unix)]
    const FILE: &str = r##"
        [[lights]]
        effect = "liquid-temperature"
        stops = [{ at = 25, color = "#8c1625" }]
        sensor = { device = "hub", sensor = "coolant" }
        order = [{ device = "hub", zone = "pump", leds = [5, 0] }, { device = "hub", zone = "port 1" }]

        [[screens]]
        device = "cap"
        picture = "cat.gif"
    "##;

    // Pins Linux paths and messages.
    #[cfg(unix)]
    #[test]
    fn a_look_file_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("look.toml");
        fs::write(&file, FILE).unwrap();
        let look = read(&file).unwrap();
        let picture = dir.path().join("cat.gif");
        assert_eq!(look.screens[0].picture.as_deref(), picture.to_str());
        assert_eq!(look.lights[0].order[0].leds, Some((5, 0)));

        fs::write(&file, FILE.replace("cat.gif", "/a/cat.gif")).unwrap();
        assert_eq!(
            read(&file).unwrap().screens[0].picture.as_deref(),
            Some("/a/cat.gif")
        );
        fs::write(&file, FILE.replace("stops", "stop")).unwrap();
        assert!(format!("{:#}", read(&file).unwrap_err()).contains("unknown field `stop`"));
    }

    #[test]
    fn a_gradient_is_defined_once() {
        let text = r##"
            [gradients]
            sunset = [{ at = 0, color = "#ff0000" }, { at = 0.5, color = "#0000ff" }]
            [[lights]]
            effect = "flow"
            stops = "sunset"
            order = []
            [[lights]]
            effect = "gradient"
            stops = "sunset"
            order = []
        "##;
        let look = parse(text).unwrap();
        for light in &look.lights {
            let stops: Vec<_> = light.stops.iter().map(|s| (s.at, &*s.color)).collect();
            assert_eq!(stops, [(0.0, "#ff0000"), (0.5, "#0000ff")]);
        }
        let problem = |from, to| format!("{:#}", parse(&text.replace(from, to)).unwrap_err());
        assert!(problem("sunset =", "dawn =").contains("no gradient `sunset`"));
        assert!(problem("at = 0.5", "place = 0.5").contains("line 3"));
        assert!(problem("[gradients]\n", "gradients = 1\n").contains("not a table"));
    }

    #[test]
    fn a_shown_look_can_be_applied() {
        let look = Look {
            lights: vec![Light {
                effect: "rain".into(),
                colors: vec!["#8c1625".into()],
                speed: Some(2.0),
                brightness: Some(50),
                sensor: Some(SensorRef {
                    device: "hub".into(),
                    sensor: "coolant".into(),
                }),
                direction: Some(Direction::Down),
                stops: vec![Stop {
                    at: 0.5,
                    color: "#000000".into(),
                }],
                order: vec![Segment {
                    device: "hub".into(),
                    zone: "pump".into(),
                    leds: Some((3, 0)),
                }],
            }],
            screens: vec![Screen {
                device: "cap".into(),
                picture: Some("/a/b.png".into()),
                rotation: Some(90),
                orbit: Some(Orbit {
                    colors: vec!["#ff0000".into()],
                    speed: Some(8),
                }),
                gauges: vec![Gauge {
                    value: "cpu-load".into(),
                    max: Some(50),
                    ..Gauge::default()
                }],
                ..Screen::default()
            }],
            panels: vec![Panel {
                device: "card".into(),
                layout: Some(2),
                values: Some(vec!["power".into()]),
                cycle: Some(vec![1, 6]),
                overlay: Some(Overlay {
                    color: Some("#ff0000".into()),
                    ..Overlay::default()
                }),
                ..Panel::default()
            }],
        };
        let mut plain = look.clone();
        plain.lights[0].stops.clear();
        plain.lights[0].order.clear();
        for look in [look, plain, Look::default()] {
            let text = toml::to_string(&look).unwrap();
            assert_eq!(toml::from_str::<Look>(&text).unwrap(), look, "{text}");
        }
    }

    #[test]
    fn colors_need_no_hash() {
        assert_eq!(color("8C1625").unwrap(), "#8c1625");
        assert_eq!(color("#8c1625").unwrap(), "#8c1625");
        assert!(color("##8c1625").is_err());
        assert!(color("red").is_err());
    }
}
