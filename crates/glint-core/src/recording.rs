//! Recorded device traffic, cut into named operations.
//!
//! ```text
//! # comment
//! @ software-mode | any note
//! 0.000120 out 65 00 08 01 03 00 02
//! 0.001090 in 64 00 01
//! ```
//!
//! A transfer line holds the time in seconds, the kind, the length and the bytes.
//! Trailing zeros are left out, the length gives them back.

use std::fmt;
use std::str::FromStr;

/// Direction and type of a transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// HID output report.
    Out,
    /// HID input report.
    In,
    SetFeature,
    /// The first byte is the report number that was asked for.
    GetFeature,
    /// SMBus, register then value.
    WriteByte,
    ReadByte,
    /// SMBus, register then data.
    WriteBlock,
    /// Raw I2C message.
    RawWrite,
    RawRead,
}

const KINDS: [(Kind, &str); 9] = [
    (Kind::Out, "out"),
    (Kind::In, "in"),
    (Kind::SetFeature, "set-feature"),
    (Kind::GetFeature, "get-feature"),
    (Kind::WriteByte, "write-byte"),
    (Kind::ReadByte, "read-byte"),
    (Kind::WriteBlock, "write-block"),
    (Kind::RawWrite, "raw-write"),
    (Kind::RawRead, "raw-read"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transfer {
    pub kind: Kind,
    pub data: Vec<u8>,
}

impl Transfer {
    pub fn new(kind: Kind, data: impl Into<Vec<u8>>) -> Self {
        Self {
            kind,
            data: data.into(),
        }
    }

    /// Overwrites a serial number sent as text, as UTF-16 or as plain bytes.
    pub fn mask(&mut self, serial: &str) {
        let mut needles: Vec<Vec<u8>> = Vec::new();
        for text in [serial.to_uppercase(), serial.to_lowercase()] {
            needles.push(text.encode_utf16().flat_map(u16::to_le_bytes).collect());
            needles.push(text.into_bytes());
        }
        needles.extend(unhex(serial));
        for needle in needles.iter().filter(|n| !n.is_empty()) {
            for at in 0..self.data.len() {
                let window = self.data.get_mut(at..at + needle.len());
                if let Some(window) = window.filter(|w| *w == needle.as_slice()) {
                    window.fill(b'0');
                }
            }
        }
    }
}

/// Reads pairs of hex digits without spaces.
pub fn unhex(hex: &str) -> Option<Vec<u8>> {
    let byte = |pair: &[u8]| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok();
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    hex.as_bytes().chunks(2).map(byte).collect()
}

impl fmt::Display for Transfer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = KINDS.iter().find(|(k, _)| *k == self.kind);
        write!(
            f,
            "{} {}",
            kind.map_or("?", |(_, name)| name),
            self.data.len()
        )?;
        let used = self.data.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1);
        for byte in self.data.iter().take(used) {
            write!(f, " {byte:02x}")?;
        }
        Ok(())
    }
}

impl FromStr for Transfer {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let mut words = s.split_whitespace();
        let name = words.next().unwrap_or_default();
        let (kind, _) = KINDS
            .iter()
            .find(|(_, n)| *n == name)
            .ok_or_else(|| format!("unknown kind `{name}`"))?;
        let length: u16 = words
            .next()
            .and_then(|w| w.parse().ok())
            .ok_or("missing length")?;
        let mut data = words
            .map(|w| u8::from_str_radix(w, 16).map_err(|_| format!("bad byte `{w}`")))
            .collect::<Result<Vec<_>, _>>()?;
        if data.len() > usize::from(length) {
            return Err(format!("more than {length} bytes"));
        }
        data.resize(length.into(), 0);
        Ok(Self::new(*kind, data))
    }
}

/// One unit of work, such as one color frame. Bytes are compared only inside an operation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Operation {
    pub name: String,
    /// What was going on, for people.
    pub note: String,
    /// Transfers with their time in seconds.
    pub transfers: Vec<(f64, Transfer)>,
}

impl Operation {
    pub fn transfers(&self) -> impl Iterator<Item = &Transfer> {
        self.transfers.iter().map(|(_, t)| t)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Recording {
    pub operations: Vec<Operation>,
}

impl Recording {
    pub fn named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Operation> {
        self.operations.iter().filter(move |op| op.name == name)
    }
}

impl FromStr for Recording {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let mut operations: Vec<Operation> = Vec::new();
        for (number, line) in (1..).zip(text.lines()) {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(title) = line.strip_prefix("@ ") {
                let (name, note) = title.split_once('|').unwrap_or((title, ""));
                operations.push(Operation {
                    name: name.trim().into(),
                    note: note.trim().into(),
                    transfers: Vec::new(),
                });
                continue;
            }
            let transfer = || -> Result<_, String> {
                let (time, rest) = line.split_once(' ').ok_or("incomplete line")?;
                let time: f64 = time.parse().map_err(|_| format!("bad time `{time}`"))?;
                Ok((time, rest.parse()?))
            };
            operations
                .last_mut()
                .ok_or_else(|| format!("line {number}: no operation before the first transfer"))?
                .transfers
                .push(transfer().map_err(|e| format!("line {number}: {e}"))?);
        }
        Ok(Self { operations })
    }
}

impl fmt::Display for Recording {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for op in &self.operations {
            write!(f, "@ {}", op.name)?;
            if !op.note.is_empty() {
                write!(f, " | {}", op.note)?;
            }
            writeln!(f)?;
            for (time, transfer) in &op.transfers {
                writeln!(f, "{time:.6} {transfer}")?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn reads_the_documented_format() {
        let text =
            "# x\n@ software-mode | note\n0.000120 out 6 00 08 01 03 00 02\n0.001090 in 4 00 01\n";
        let recording: Recording = text.parse().unwrap();
        let op = recording.named("software-mode").next().unwrap();
        assert_eq!(op.note, "note");
        assert_eq!(op.transfers[1].1, Transfer::new(Kind::In, [0, 1, 0, 0]));
        assert_eq!(recording.to_string(), text.replace("# x\n", ""));
    }

    #[test]
    fn errors_name_the_line() {
        for (text, expected) in [
            ("0.1 out 1 00", "line 1: no operation"),
            ("@ a\n0.1 out 1 00 01", "line 2: more than 1"),
            ("@ a\n0.1 jump 1 00", "line 2: unknown kind `jump`"),
            ("@ a\n0.1 out 1 xx", "line 2: bad byte `xx`"),
            ("@ a\nx out 1 00", "line 2: bad time `x`"),
        ] {
            let error = text.parse::<Recording>().unwrap_err();
            assert!(error.starts_with(expected), "{error}");
        }
    }

    #[test]
    fn serial_numbers_are_masked_in_every_form() {
        let wide = "AB12CD34".encode_utf16().flat_map(u16::to_le_bytes);
        for form in [
            b"AB12CD34".to_vec(),
            b"ab12cd34".to_vec(),
            wide.collect(),
            vec![0xab, 0x12, 0xcd, 0x34],
        ] {
            let mut transfer = Transfer::new(Kind::In, [&[1, 2][..], &form, &[3]].concat());
            transfer.mask("AB12CD34");
            let expected = [&[1, 2][..], &vec![b'0'; form.len()], &[3]].concat();
            assert_eq!(transfer.data, expected);
        }
    }

    proptest! {
        #[test]
        fn transfers_survive_a_round_trip(data: Vec<u8>, kind in 0..KINDS.len()) {
            let transfer = Transfer::new(KINDS[kind].0, data);
            prop_assert_eq!(transfer.to_string().parse::<Transfer>().unwrap(), transfer);
        }
    }
}
