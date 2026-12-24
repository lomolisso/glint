mod look;
mod scan;
mod settings;
mod setup;
mod status;
mod store;
mod sys;
mod table;

use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand};
use glint_client::Client;
use glint_core::data::Catalog;
use glint_core::discovery::{UDEV, discover};
use glint_daemon::sys::paths;
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(
    name = "glint",
    version,
    about = "Controls lights, fans, pumps and screens"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List devices and whether glint supports them. Sends them nothing
    Scan {
        /// Show graphics card and display adapters without a data file too
        #[arg(long)]
        all: bool,
        #[command(flatten)]
        system: System,
    },
    /// Show devices, speeds, temperatures and alarms
    Status {
        /// Repeat once per second
        #[arg(long)]
        watch: bool,
        /// Print JSON, with --watch one line per second
        #[arg(long)]
        json: bool,
    },
    /// Show or set what lights and screens do
    Look {
        #[command(subcommand)]
        command: LookCommand,
    },
    /// Show one color on every LED
    Color {
        /// Such as 8c1625. With a leading `#` it needs quotes
        #[arg(value_name = "RRGGBB", value_parser = look::color)]
        color: String,
    },
    /// Write a picture into the memory of a panel, which wears out. For root
    Store {
        /// Name of the panel, as in `glint status`
        device: String,
        /// PNG, JPEG or GIF
        file: PathBuf,
        /// Do not ask
        #[arg(long)]
        yes: bool,
    },
    /// Show or change what else a device can do, such as buttons and resolution
    Settings {
        /// Name of the device, as in `glint status`
        device: String,
        /// A name alone shows what the setting accepts. Values that the device keeps need root
        #[arg(value_name = "NAME[=VALUE]")]
        settings: Vec<String>,
        /// Change what differs from this file. It looks like the output without arguments
        #[arg(long)]
        file: Option<PathBuf>,
        /// Do not ask before the device stores something
        #[arg(long)]
        yes: bool,
    },
    /// Ask which devices to use and write a first configuration
    Setup {
        /// The file to write. An existing one is never changed
        #[arg(long, value_name = "FILE", default_value_os_t = paths().config)]
        config: PathBuf,
        #[command(flatten)]
        system: System,
    },
    /// Check a device data file
    Check { file: PathBuf },
    /// Give all devices back to their own control, until `resume`. For root
    Suspend,
    /// Take control again. For root
    Resume,
    /// Make the daemon read its configuration again. For root
    Reload,
    /// Return devices to their own control after a crash
    Release,
}

#[derive(Subcommand)]
enum LookCommand {
    /// Print the current look, as a look file
    Show,
    /// Set the look from a file
    Apply { file: PathBuf },
}

#[derive(Args)]
struct System {
    /// A copy of sysfs, for tests
    #[arg(long, hide = true, default_value = "/sys")]
    sysfs: PathBuf,
}

fn main() -> Result<()> {
    let command = Cli::parse().command;
    // The crash release logs like the daemon.
    if !matches!(command, Command::Release) {
        let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(io::stderr)
            .without_time()
            .init();
    }
    match run(command) {
        // The reader has seen enough, as in `glint scan | head`.
        Err(e) if is_broken_pipe(&e) => Ok(()),
        result => result,
    }
}

fn is_broken_pipe(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<io::Error>()
        .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
}

fn run(command: Command) -> Result<()> {
    match command {
        Command::Scan { all, system } => {
            let catalog = catalog()?;
            let devices = catalog.detect(discover(&system.sysfs, UDEV.as_ref())?);
            print(&scan::text(&devices, all))
        }
        Command::Status { watch, json } => show_status(watch, json),
        Command::Look { command } => match command {
            LookCommand::Show => print(&toml::to_string(&Client::connect()?.look()?)?),
            LookCommand::Apply { file } => {
                let look = look::read(&file)?;
                Ok(Client::connect()?.set_look(&look)?)
            }
        },
        Command::Color { color } => {
            let mut client = Client::connect()?;
            let look = look::one_color(client.look()?, &client.devices()?, color)?;
            Ok(client.set_look(&look)?)
        }
        Command::Store { device, file, yes } => {
            if !yes && !store::confirm(&device, &mut io::stdin().lock(), &mut io::stderr())? {
                return print("Nothing was written.\n");
            }
            store::run(&mut Client::connect()?, &device, &file)
        }
        Command::Settings {
            device,
            settings,
            file,
            yes,
        } => {
            let client = &mut Client::connect()?;
            let text = settings::run(client, &device, &settings, file.as_deref(), yes)?;
            print(&text)
        }
        Command::Setup { config, system } => {
            let catalog = catalog()?;
            let devices = catalog.detect(discover(&system.sysfs, UDEV.as_ref())?);
            run_setup(&config, &setup::Machine::new(&devices, &system.sysfs))
        }
        Command::Check { file } => check(&file),
        Command::Suspend => {
            Client::connect()?.release()?;
            print(&format!(
                "glint controls no device now. Devices that cannot be released keep their last lights.\n\
                 {} takes control again.\n",
                glint_client::as_admin("glint resume")
            ))
        }
        Command::Resume => {
            Client::connect()?.resume()?;
            print("glint controls the devices again. `glint status` shows them.\n")
        }
        Command::Reload => {
            Client::connect()?.reload()?;
            print("The configuration is in use. `glint status` shows the result.\n")
        }
        Command::Release => glint_daemon::release(),
    }
}

/// Shipped and local data files, the same as in the daemon.
fn catalog() -> Result<Catalog> {
    let (catalog, skipped) = glint_daemon::shared::catalog()?;
    let folder = paths().devices;
    for error in skipped {
        eprintln!("Ignored {}", folder.join(error.to_string()).display());
    }
    Ok(catalog)
}

fn show_status(watch: bool, json: bool) -> Result<()> {
    let mut client = Client::connect()?;
    if !watch {
        let devices = client.devices()?;
        return if json {
            print(&(serde_json::to_string_pretty(&devices)? + "\n"))
        } else {
            print(&status::text(&devices))
        };
    }
    let clear = !json && io::stdout().is_terminal();
    for devices in client.watch()? {
        let devices = devices?;
        if clear {
            io::stdout().write_all(b"\x1b[H\x1b[2J")?;
        }
        if json {
            print(&(serde_json::to_string(&devices)? + "\n"))?;
        } else {
            print(&status::text(&devices))?;
        }
    }
    Ok(())
}

fn run_setup(config: &Path, machine: &setup::Machine) -> Result<()> {
    ensure!(
        !machine.is_empty(),
        "no device here has a data file. `glint scan` lists them all."
    );
    if config.exists() {
        eprintln!(
            "{} exists and will not be changed. The new one is printed at the end.",
            config.display()
        );
    }
    // Questions go to stderr, so that the result can be redirected.
    let text = setup::ask(machine, &mut io::stdin().lock(), &mut io::stderr())?;
    match sys::create(config, &text) {
        Ok(()) => eprintln!(
            "\nWrote {}.\nStart glint with {}, or run {} if it runs already.",
            config.display(),
            sys::START,
            glint_client::as_admin("glint reload")
        ),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            eprintln!();
            print(&text)?;
            eprintln!(
                "\nCopy what you need to {}, then run {}.",
                config.display(),
                glint_client::as_admin("glint reload")
            );
        }
        Err(e) => {
            eprintln!();
            print(&text)?;
            bail!(
                "cannot write {}: {e}\nSave the text above there as {}, or run {}.",
                config.display(),
                sys::ADMIN,
                glint_client::as_admin("glint setup")
            );
        }
    }
    Ok(())
}

/// Names come from devices, so nothing in them may control the terminal.
fn print(text: &str) -> Result<()> {
    let safe = text.replace(|c: char| c.is_control() && c != '\n', "?");
    let mut out = io::stdout().lock();
    out.write_all(safe.as_bytes())?;
    Ok(out.flush()?)
}

fn check(file: &Path) -> Result<()> {
    let text =
        fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?;
    match glint_core::data::lint(&text, glint_drivers::DRIVERS) {
        Ok((info, _)) => print(&format!(
            "{}: good, describes {}\n",
            file.display(),
            info.name
        )),
        Err(message) => bail!("{}: {message}", file.display()),
    }
}
