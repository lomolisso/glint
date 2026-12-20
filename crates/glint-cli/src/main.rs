mod look;
mod scan;
mod setup;
mod status;
mod store;
mod table;

use std::fs;
use std::io::{self, IsTerminal, Write};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail, ensure};
use clap::{Args, Parser, Subcommand};
use glint_client::Client;
use glint_core::data::Catalog;
use glint_core::discovery::{UDEV, discover};
use tracing_subscriber::EnvFilter;

#[cfg(unix)]
const CONFIG: &str = "/etc/glint/config.toml";
#[cfg(unix)]
const LOCAL_DEVICES: &str = "/etc/glint/devices";
#[cfg(windows)]
const CONFIG: &str = r"C:\ProgramData\glint\config.toml";
#[cfg(windows)]
const LOCAL_DEVICES: &str = r"C:\ProgramData\glint\devices";

/// How to start the daemon.
#[cfg(unix)]
const START: &str = "`sudo systemctl enable --now glintd`";
#[cfg(windows)]
const START: &str = "`sc.exe start glintd` as administrator";

/// Who may write the configuration.
#[cfg(unix)]
const ROOT: &str = "root";
#[cfg(windows)]
const ROOT: &str = "an administrator";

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
    /// Ask which devices to use and write a first configuration
    Setup {
        /// The file to write. An existing one is never changed
        #[arg(long, value_name = "FILE", default_value = CONFIG)]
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
    let mut catalog = glint_drivers::catalog().map_err(|errors| {
        let lines: Vec<_> = errors.iter().map(ToString::to_string).collect();
        anyhow!("broken data files in this build:\n{}", lines.join("\n"))
    })?;
    for error in catalog.add_local(Path::new(LOCAL_DEVICES), 0) {
        eprintln!("Ignored {LOCAL_DEVICES}/{error}");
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
    match create(config, &text) {
        Ok(()) => eprintln!(
            "\nWrote {}.\nStart glint with {START}, or run {} if it runs already.",
            config.display(),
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
                ROOT,
                glint_client::as_admin("glint setup")
            );
        }
    }
    Ok(())
}

/// Fails if the file exists, also if it appeared a moment ago.
#[cfg(unix)]
fn create(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // The daemon refuses a file that others can write, whatever the umask allows.
    let mut options = fs::File::options();
    let mut file = options
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(path)?;
    file.set_permissions(fs::Permissions::from_mode(0o644))?;
    file.write_all(text.as_bytes())
}

/// Fails if the file exists, also if it appeared a moment ago. The file gets the rights of
/// `C:\ProgramData\glint`, which only administrators may change.
#[cfg(windows)]
fn create(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut file = fs::File::options()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(text.as_bytes())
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
