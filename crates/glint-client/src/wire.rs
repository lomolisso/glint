//! Varlink messages: JSON objects that end with a zero byte.

use std::io::{self, BufRead, Read, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Longer messages are refused.
pub const MAX_MESSAGE: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Call {
    pub method: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub parameters: Value,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub oneway: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub parameters: Value,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub continues: bool,
    /// Full name of the error, such as `dev.glint.Control.Invalid`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Reads one message. `None` if the other side has closed the connection.
pub fn read<T: DeserializeOwned>(from: &mut impl BufRead) -> io::Result<Option<T>> {
    let mut bytes = Vec::new();
    from.take(MAX_MESSAGE).read_until(0, &mut bytes)?;
    if bytes.is_empty() {
        return Ok(None);
    }
    if bytes.pop() != Some(0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too long or cut off",
        ));
    }
    Ok(Some(serde_json::from_slice(&bytes)?))
}

pub fn write(to: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(message)?;
    bytes.push(0);
    to.write_all(&bytes)?;
    to.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_come_back() {
        let call = Call {
            method: "a.B".into(),
            parameters: Value::Null,
            oneway: true,
            more: false,
        };
        let mut bytes = Vec::new();
        write(&mut bytes, &call).unwrap();
        assert_eq!(bytes, b"{\"method\":\"a.B\",\"oneway\":true}\0");
        let mut input = bytes.as_slice();
        assert_eq!(read(&mut input).unwrap(), Some(call));
        assert_eq!(read::<Call>(&mut input).unwrap(), None);
    }

    #[test]
    fn long_and_cut_messages_are_errors() {
        assert!(read::<Call>(&mut &b"{\"method\""[..]).is_err());
        let long = vec![b' '; MAX_MESSAGE as usize + 1];
        assert!(read::<Call>(&mut long.as_slice()).is_err());
    }
}
