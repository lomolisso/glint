//! Turns a log of hidraw calls into a glint recording: cuts it into named operations, keeps a
//! few of each, masks serial numbers and starts the clock at zero.
//!
//! Log lines are `<seconds> <node> <write|read|set-feature|get-feature> <hex>`.
//! Lines that start with `#` mark what the reference program was asked to do.

mod convert;
mod corsair;

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Parser, ValueEnum};

#[derive(Clone, Copy, ValueEnum)]
enum Protocol {
    CorsairHub,
    CorsairLcd,
}

#[derive(Parser)]
#[command(about = "Converts a log of hidraw calls into a glint recording")]
struct Args {
    log: PathBuf,
    /// Output file.
    #[arg(short, long)]
    out: PathBuf,
    /// Node to take from the log, such as `hidraw4`.
    #[arg(long)]
    node: String,
    #[arg(long, value_enum)]
    protocol: Protocol,
    /// Serial number to mask. Repeat it for every device on the log.
    #[arg(long, required = true)]
    serial: Vec<String>,
    /// First line of the recording: program, version, device and firmware.
    #[arg(long)]
    title: String,
    /// How many operations of one kind to keep.
    #[arg(long, default_value_t = 2)]
    keep: usize,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let text = fs::read_to_string(&args.log)
        .with_context(|| format!("cannot read {}", args.log.display()))?;
    let mut steps = convert::parse(&text, &args.node)?;
    if !steps
        .iter()
        .any(|s| matches!(s, convert::Step::Transfer(..)))
    {
        bail!("no traffic of {} in the log", args.node);
    }
    convert::mask(&mut steps, &args.serial);
    let classify = match args.protocol {
        Protocol::CorsairHub => corsair::hub,
        Protocol::CorsairLcd => corsair::lcd,
    };
    let operations = convert::cut(steps, classify)?;
    let recording = convert::select(operations, args.keep);
    fs::write(&args.out, format!("# {}\n{recording}", args.title))
        .with_context(|| format!("cannot write {}", args.out.display()))?;
    println!("{} operations", recording.operations.len());
    Ok(())
}
