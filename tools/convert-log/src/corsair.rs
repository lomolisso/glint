//! Where operations start and end in Corsair traffic.

use glint_core::recording::{Kind, Transfer};

use crate::convert::Cut;

/// Commander Core and Commander Core XT.
pub fn hub(request: &Transfer, running: Option<&str>) -> Option<Cut> {
    let endpoint = |id: u8| {
        Some(match id {
            0x17 => "read-speeds",
            0x18 => "set-speed",
            0x1a => "read-channels",
            0x1d => "external-leds",
            0x1e => "led-port-types",
            0x20 => "read-led-ports",
            0x21 => "read-temperatures",
            0x22 => "open-colors",
            _ => return None,
        })
    };
    let [0, 8, command @ ..] = request.data.as_slice() else {
        return None;
    };
    Some(match command {
        [0x02, 0x13, ..] => Cut::Start("firmware"),
        [0x02, 0x57, ..] => Cut::Start("pump-version"),
        [0x02, 0x58, ..] => Cut::Start("radiator-size"),
        [0x01, 0x03, 0x00, 0x02, ..] => Cut::Start("software-mode"),
        [0x01, 0x03, 0x00, 0x01, ..] => Cut::Start("release"),
        [0x14, ..] if running == Some("start-led-ports") => Cut::Continue,
        [0x14, ..] => Cut::Start("start-led-ports"),
        [0x15, 0x01, ..] => Cut::Start("restart-led-ports"),
        // A transaction closes its endpoint before and after.
        [0x05, 0x01, 0x01, id, ..] if running.is_some() && running == endpoint(*id) => Cut::End,
        [0x05, 0x01, 0x01, id, ..] => Cut::Start(endpoint(*id)?),
        // The color endpoint stays open.
        [0x0d, 0x00, 0x22, ..] => Cut::End,
        [0x0d, 0x01, ..] | [0x08, 0x01, ..] | [0x06, 0x01, ..] => Cut::Continue,
        [0x06, 0x00, ..] => Cut::Start("color-frame"),
        [0x07, 0x00, ..] => Cut::Continue,
        _ => return None,
    })
}

/// The LCD cap.
pub fn lcd(request: &Transfer, running: Option<&str>) -> Option<Cut> {
    Some(match (request.kind, request.data.as_slice()) {
        (Kind::Out, [0x02, 0x05, _, _, 0, ..]) => Cut::Start("lcd-frame"),
        (Kind::Out, [0x02, 0x05, ..]) => Cut::Continue,
        (Kind::SetFeature, [0x03, 0x1e, ..]) => Cut::Start("release"),
        (Kind::SetFeature, [0x03, 0x1d, ..]) => Cut::Continue,
        (Kind::SetFeature, [0x03, 0x0b, ..]) if running == Some("release") => Cut::End,
        (Kind::SetFeature, [0x03, 0x0b, ..]) => Cut::Start("lcd-backlight"),
        (Kind::SetFeature, [0x03, 0x0c, ..]) => Cut::Start("lcd-rotation"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use glint_core::recording::Transfer;

    use super::*;
    use crate::convert::{Step, cut};

    fn names(
        requests: &[(Kind, &[u8])],
        classify: crate::convert::Classify,
    ) -> Vec<(String, usize)> {
        let step = |(kind, data): &(Kind, &[u8])| Step::Transfer(0.0, Transfer::new(*kind, *data));
        let operations = cut(requests.iter().map(step).collect(), classify).unwrap();
        let count = |op: glint_core::recording::Operation| (op.name, op.transfers.len());
        operations.into_iter().map(count).collect()
    }

    #[test]
    fn hub_traffic_is_cut_at_transactions() {
        let (out, reply) = (Kind::Out, (Kind::In, &[0_u8, 5][..]));
        let requests: &[(Kind, &[u8])] = &[
            (out, &[0, 8, 0x14, 1, 1]),
            reply,
            (out, &[0, 8, 0x14, 2, 1]),
            reply,
            (out, &[0, 8, 5, 1, 1, 0x18]),
            (out, &[0, 8, 0x0d, 1, 0x18]),
            (out, &[0, 8, 6, 1, 7]),
            (out, &[0, 8, 5, 1, 1, 0x18]),
            reply,
            (out, &[0, 8, 5, 1, 1, 0x22]),
            (out, &[0, 8, 0x0d, 0, 0x22]),
            (out, &[0, 8, 6, 0]),
            (out, &[0, 8, 7, 0]),
            (out, &[0, 8, 6, 0]),
        ];
        let expected = [
            ("start-led-ports", 4),
            ("set-speed", 5),
            ("open-colors", 2),
            ("color-frame", 2),
            ("color-frame", 1),
        ];
        assert_eq!(
            names(requests, hub),
            expected.map(|(n, c)| (n.to_string(), c))
        );
    }

    #[test]
    fn lcd_traffic_is_cut_at_frames() {
        let (out, feature) = (Kind::Out, Kind::SetFeature);
        let requests: &[(Kind, &[u8])] = &[
            (feature, &[3, 0x0b, 0x40, 1]),
            (out, &[2, 5, 0, 0, 0]),
            (out, &[2, 5, 0, 1, 1]),
            (out, &[2, 5, 0, 1, 0]),
            (feature, &[3, 0x1e, 1, 1]),
            (feature, &[3, 0x1d, 0, 1]),
            (feature, &[3, 0x0b, 0x40, 1]),
        ];
        let expected = [
            ("lcd-backlight", 1),
            ("lcd-frame", 2),
            ("lcd-frame", 1),
            ("release", 3),
        ];
        assert_eq!(
            names(requests, lcd),
            expected.map(|(n, c)| (n.to_string(), c))
        );
    }
}
