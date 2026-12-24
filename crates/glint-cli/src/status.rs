use std::fmt::{Display, Write};

use glint_client::types::{Channel, Device, Role, State};
use glint_daemon::sys::paths;

use crate::table::table;

pub fn text(devices: &[Device]) -> String {
    let (unsupported, devices): (Vec<_>, Vec<_>) =
        devices.iter().partition(|d| d.state == State::Unsupported);
    let mut text = alarms(&devices);

    let rows: Vec<_> = devices
        .iter()
        .map(|d| [d.name.clone(), state(d.state).into(), d.model.clone()])
        .collect();
    if rows.is_empty() {
        text += "No supported devices.\n";
    } else {
        text += &table(["DEVICE", "STATE", "MODEL"], &rows);
    }

    let channels = devices
        .iter()
        .flat_map(|d| d.channels.iter().map(move |c| (d, c)));
    let rows: Vec<_> = channels.map(|(d, c)| channel(d, c)).collect();
    if !rows.is_empty() {
        let head = ["DEVICE", "CHANNEL", "ROLE", "SPEED", "RPM"];
        text = text + "\n" + &table(head, &rows);
    }

    let sensors = devices
        .iter()
        .flat_map(|d| d.sensors.iter().map(move |s| (d, s)));
    let rows: Vec<_> = sensors
        .map(|(d, s)| {
            let celsius = s.celsius.map(|c| format!("{c:.1} C"));
            [d.name.clone(), s.name.clone(), or_dash(celsius)]
        })
        .collect();
    if !rows.is_empty() {
        text = text + "\n" + &table(["DEVICE", "SENSOR", "TEMPERATURE"], &rows);
    }

    if devices.iter().flat_map(|d| &d.channels).any(|c| c.asked) {
        text += &format!(
            "\npump?: counts as a pump until {} says what is connected.\n",
            paths().config.display()
        );
    }
    if devices.iter().any(|d| d.state == State::Disabled) {
        text += &format!(
            "\nDisabled devices get no data. Enable them in {}, then run {}.\n",
            paths().config.display(),
            glint_client::as_admin("glint reload")
        );
    }
    if !unsupported.is_empty() {
        let count = unsupported.len();
        let _ = write!(
            text,
            "\nDevices without a data file: {count}. `glint scan` lists them.\n"
        );
    }
    text
}

/// What needs attention, with an empty line after it.
fn alarms(devices: &[&Device]) -> String {
    let mut text = String::new();
    for device in devices {
        for channel in device.channels.iter().filter(|c| c.stalled) {
            let _ = writeln!(
                text,
                "ALARM: `{}` of {} does not turn and is held at 100 percent. Check its cable.",
                channel.name, device.name
            );
        }
        if let Some(error) = &device.error {
            let _ = writeln!(text, "ERROR: {}: {error}", device.name);
        }
    }
    if !text.is_empty() {
        text.push('\n');
    }
    text
}

fn channel(device: &Device, channel: &Channel) -> [String; 5] {
    let role = match channel.role {
        _ if channel.asked => "pump?",
        Role::Pump => "pump",
        Role::Fan => "fan",
    };
    [
        device.name.clone(),
        channel.name.clone(),
        role.into(),
        or_dash(channel.percent.map(|p| format!("{p}%"))),
        or_dash(channel.rpm),
    ]
}

fn or_dash(value: Option<impl Display>) -> String {
    value.map_or_else(|| "-".into(), |v| v.to_string())
}

fn state(state: State) -> &'static str {
    match state {
        State::Unsupported => "unsupported",
        State::Disabled => "disabled",
        State::Running => "running",
        State::Released => "released",
        State::Failed => "failed",
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use glint_client::types::Sensor;

    use super::*;

    fn device(name: &str, state: State) -> Device {
        Device {
            name: name.into(),
            model: format!("Model of {name}"),
            state,
            error: None,
            risk: None,
            verification: None,
            release: None,
            firmware: None,
            zones: Vec::new(),
            channels: Vec::new(),
            sensors: Vec::new(),
            screen: None,
            storing: None,
        }
    }

    fn channel(name: &str, role: Role, percent: Option<u8>, rpm: Option<u16>) -> Channel {
        Channel {
            name: name.into(),
            role,
            asked: false,
            percent,
            rpm,
            stalled: false,
        }
    }

    #[cfg(unix)]
    fn sensor(name: &str, celsius: Option<f64>) -> Sensor {
        Sensor {
            name: name.into(),
            celsius,
        }
    }

    // Pins Linux paths and messages.
    #[cfg(unix)]
    #[test]
    fn status() {
        let mut hub = device("hub", State::Running);
        hub.channels = vec![
            channel("pump", Role::Pump, Some(80), Some(2400)),
            channel("fan 1", Role::Fan, Some(35), Some(900)),
            Channel {
                asked: true,
                ..channel("fan 2", Role::Pump, Some(100), None)
            },
        ];
        hub.sensors = vec![sensor("coolant", Some(31.25)), sensor("probe 1", None)];
        let devices = [
            hub,
            device("memory-slot0", State::Disabled),
            device("unknown", State::Unsupported),
        ];
        insta::assert_snapshot!(text(&devices));
    }

    #[test]
    fn status_with_alarms() {
        let mut hub = device("hub", State::Running);
        hub.channels = vec![Channel {
            stalled: true,
            ..channel("pump", Role::Pump, Some(100), Some(0))
        }];
        let mut lights = device("lights", State::Failed);
        lights.error = Some("gave up after 6 failed writes".into());
        insta::assert_snapshot!(text(&[hub, lights]));
    }

    #[test]
    fn status_without_devices() {
        assert_eq!(text(&[]), "No supported devices.\n");
    }
}
