//! Writes a picture into the memory of a panel and waits for the end.

use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, absolute};
use std::thread::sleep;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use glint_client::Client;
use glint_client::types::State;

/// Restarts the daemon.
#[cfg(unix)]
const RESTART: &str = "`sudo systemctl restart glintd`";
#[cfg(windows)]
const RESTART: &str = "`sc.exe stop glintd` and `sc.exe start glintd` as administrator";

pub fn confirm(
    device: &str,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> io::Result<bool> {
    write!(
        output,
        "This replaces the picture that `{device}` has stored, and glint cannot read it back.\n\
         It takes minutes. Do not suspend, restart or switch off the computer or glintd meanwhile.\n\
         The memory of the panel wears out, so do not do this often.\n\
         Write it? [y/N] "
    )?;
    output.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}

pub fn run(client: &mut Client, device: &str, file: &Path) -> Result<()> {
    let path = absolute(file)?;
    let path = path.to_str().context("the path is not UTF-8")?;
    client.store_picture(device, path)?;
    let mut shown = None;
    loop {
        let devices = client.devices()?;
        let Some(status) = devices.iter().find(|d| d.name == device) else {
            bail!("`{device}` is gone");
        };
        if status.state != State::Running {
            let error = status.error.as_deref().unwrap_or("glint gave it back");
            bail!(
                "the picture is incomplete: {error}\n\
                 Wait a minute, run {RESTART} and store it again."
            );
        }
        let Some(percent) = status.storing else {
            if let Some(error) = &status.error {
                bail!("{error}");
            }
            eprintln!("\nStored. Look at the panel, because glint cannot check the picture.");
            return Ok(());
        };
        if shown != Some(percent) {
            let start = if io::stderr().is_terminal() {
                // Also clears the line.
                "\r\x1b[K"
            } else {
                "\n"
            };
            let progress = match percent {
                0 => "Erasing the old picture, up to two minutes".into(),
                _ => format!("{percent} percent"),
            };
            eprint!("{start}{progress}");
            shown = Some(percent);
        }
        sleep(Duration::from_millis(500));
    }
}
