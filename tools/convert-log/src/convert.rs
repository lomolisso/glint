//! The parts that do not depend on a protocol.

use std::collections::HashMap;

use anyhow::{Context, Result, bail};
use glint_core::recording::{Kind, Operation, Recording, Transfer, unhex};

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// What the reference program was asked to do.
    Marker(String),
    Transfer(f64, Transfer),
}

/// What a request means for cutting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// Starts an operation.
    Start(&'static str),
    /// Belongs to the running operation.
    Continue,
    /// Last request of the running operation.
    End,
}

/// Classifies a request. Gets the name of the running operation, if there is one.
pub type Classify = fn(&Transfer, Option<&str>) -> Option<Cut>;

/// Reads the lines of one node, and all markers.
pub fn parse(text: &str, node: &str) -> Result<Vec<Step>> {
    let mut steps = Vec::new();
    for (number, line) in (1..).zip(text.lines()) {
        if let Some(marker) = line.strip_prefix("# ") {
            // Drop the time, the status, readings and anything in JSON.
            let text = marker.split_once(' ').map_or("", |(_, text)| text);
            let text = text.split(" status=").next().unwrap_or_default();
            let text = text.split(", CPU").next().unwrap_or_default();
            if !text.contains('[') && !text.contains('{') {
                steps.push(Step::Marker(text.into()));
            }
            continue;
        }
        let step = (|| {
            let mut words = line.split_whitespace();
            let time: f64 = words.next().context("no time")?.parse()?;
            if words.next().context("no node")? != node {
                return Ok(None);
            }
            let kind = match words.next().context("no operation")? {
                "write" => Kind::Out,
                "read" => Kind::In,
                "set-feature" => Kind::SetFeature,
                "get-feature" => Kind::GetFeature,
                other => bail!("unknown operation `{other}`"),
            };
            let data = unhex(words.next().context("no data")?).context("bad hex")?;
            Ok(Some(Step::Transfer(time, Transfer::new(kind, data))))
        })();
        steps.extend(step.with_context(|| format!("line {number}"))?);
    }
    Ok(steps)
}

/// Overwrites serial numbers everywhere.
pub fn mask(steps: &mut [Step], serials: &[String]) {
    for step in steps {
        for serial in serials {
            match step {
                Step::Marker(text) => *text = text.replace(serial, "serial"),
                Step::Transfer(_, transfer) => transfer.mask(serial),
            }
        }
    }
}

/// Cuts the traffic into operations. A request nobody knows is an error, so nothing is lost
/// without notice.
pub fn cut(steps: Vec<Step>, classify: Classify) -> Result<Vec<Operation>> {
    let mut operations: Vec<Operation> = Vec::new();
    let mut note = String::new();
    let mut running = false;
    for step in steps {
        let (time, transfer) = match step {
            Step::Marker(text) => {
                // Markers are written once the request was accepted, so its first traffic may
                // come before them.
                note = format!("after `{text}`");
                continue;
            }
            Step::Transfer(time, transfer) => (time, transfer),
        };
        if transfer.kind != Kind::In {
            let current = operations
                .last()
                .filter(|_| running)
                .map(|op| op.name.as_str());
            let cut = classify(&transfer, current)
                .with_context(|| format!("unknown request at {time}: {transfer}"))?;
            match cut {
                Cut::Start(name) => {
                    operations.push(Operation {
                        name: name.into(),
                        note: note.clone(),
                        transfers: Vec::new(),
                    });
                    running = true;
                }
                Cut::Continue | Cut::End if !running => {
                    bail!("request outside of an operation at {time}: {transfer}")
                }
                Cut::Continue => {}
                Cut::End => running = false,
            }
        }
        operations
            .last_mut()
            .with_context(|| format!("reply before any request at {time}"))?
            .transfers
            .push((time, transfer));
    }
    Ok(operations)
}

/// Names that are worth keeping once per marker. All others are the same every time.
const PER_MARKER: [&str; 3] = ["color-frame", "set-speed", "lcd-rotation"];

/// Keeps the first operations of each kind and starts the clock at zero.
pub fn select(operations: Vec<Operation>, keep: usize) -> Recording {
    let start = operations
        .first()
        .and_then(|op| op.transfers.first())
        .map_or(0.0, |(time, _)| *time);
    let mut seen: HashMap<(String, String), usize> = HashMap::new();
    let mut kept = Vec::new();
    for mut op in operations {
        let per_marker = PER_MARKER.contains(&op.name.as_str());
        let note = if per_marker {
            op.note.clone()
        } else {
            String::new()
        };
        let count = seen.entry((op.name.clone(), note)).or_default();
        *count += 1;
        if *count <= keep {
            for (time, _) in &mut op.transfers {
                *time -= start;
            }
            kept.push(op);
        }
    }
    Recording { operations: kept }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_serial_is_masked() {
        let transfer = |text: &str| vec![Step::Transfer(0.0, Transfer::new(Kind::In, text))];
        let mut steps = transfer("a AB12 b CD34");
        mask(&mut steps, &["AB12".into(), "CD34".into()]);
        assert_eq!(steps, transfer("a 0000 b 0000"));
        let mut marker = [Step::Marker("speed AB12 75".into())];
        mask(&mut marker, &["AB12".into()]);
        assert_eq!(marker, [Step::Marker("speed serial 75".into())]);
    }

    #[test]
    fn other_nodes_and_json_are_dropped() {
        let log = "# 1.0 static 1,2,3 status=1\n1.1 hidraw4 write 0008\n1.2 hidraw9 write ff\n\
                   # 1.3 rpm [{\"serial\": \"x\"}]\n1.4 hidraw4 read 00\n";
        let steps = parse(log, "hidraw4").unwrap();
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0], Step::Marker("static 1,2,3".into()));
        assert!(parse("1.0 hidraw4 write 0", "hidraw4").is_err());
        assert!(parse("1.0 hidraw4 jump 00", "hidraw4").is_err());
    }

    #[test]
    fn an_unknown_request_is_an_error() {
        let steps = vec![Step::Transfer(0.0, Transfer::new(Kind::Out, [0]))];
        assert!(cut(steps, |_, _| None).is_err());
    }
}
