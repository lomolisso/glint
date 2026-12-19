use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "glint",
    version,
    about = "Controls lights, fans, pumps and screens"
)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List devices and whether glint supports them
    Scan,
    /// Check a device data file
    Check { file: PathBuf },
    /// Return devices to their own control after a crash
    Release,
}

fn main() -> Result<()> {
    match Args::parse().command {
        Command::Scan => bail!("scan is not implemented yet"),
        Command::Check { file } => check(&file),
        Command::Release => glint_daemon::release(),
    }
}

fn check(file: &std::path::Path) -> Result<()> {
    let text =
        std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?;
    match glint_core::data::lint(&text, glint_drivers::DRIVERS) {
        Ok((info, _)) => println!("{}: good, describes {}", file.display(), info.name),
        Err(message) => bail!("{}: {message}", file.display()),
    }
    Ok(())
}
