//! What the daemon does on Linux: it runs below systemd, listens on a socket that belongs to the
//! group `glint`, and reads pictures with the rights of the client.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, IsTerminal};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
pub use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use glint_core::bus::Found;
use nix::fcntl::OFlag;
use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
use nix::sys::statfs::{self, fstatfs};
#[cfg(test)]
use nix::unistd::getegid;
use nix::unistd::{Gid, Group, Uid, chown, geteuid, setfsgid, setfsuid, setgroups};
use sd_notify::NotifyState;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;
use tracing_subscriber::EnvFilter;

use super::Paths;
use crate::daemon::Daemon;
use crate::shared::{Event, System};
use crate::threads;

/// Members of this group may use the API.
const GROUP: &str = "glint";

/// Programs that drive the same devices, as the kernel names their processes, in lower case.
const OTHER_TOOLS: [&str; 4] = ["openlinkhub", "openrgb", "coolercontrold", "liquidctl"];

pub fn paths() -> Paths {
    Paths {
        config: "/etc/glint/config.toml".into(),
        devices: "/etc/glint/devices".into(),
        state: "/var/lib/glint".into(),
        run: "/run/glint".into(),
        sys: "/sys".into(),
        proc: "/proc".into(),
    }
}

/// The name of another running tool for the same devices. `proc` is `/proc` outside of tests.
pub fn other_tool(proc: &Path) -> Option<String> {
    let processes = fs::read_dir(proc).ok()?.flatten();
    processes
        .filter_map(|process| fs::read_to_string(process.path().join("comm")).ok())
        .map(|name| name.trim().to_string())
        .find(|name| OTHER_TOOLS.contains(&name.to_lowercase().as_str()))
}

/// Busy and whole processor time since the start of the computer.
pub fn cpu_times() -> Option<(u64, u64)> {
    parse_stat(&fs::read_to_string("/proc/stat").ok()?)
}

fn parse_stat(stat: &str) -> Option<(u64, u64)> {
    let times = stat.lines().next()?.strip_prefix("cpu ")?;
    let times = times.split_whitespace().map(str::parse);
    // The fields after these are part of the first two.
    let times: Vec<u64> = times.take(8).collect::<Result<_, _>>().ok()?;
    let all: u64 = times.iter().sum();
    // Idle, and waiting for a disk.
    let busy = all - times.get(3)? - times.get(4)?;
    Some((busy, all))
}

/// The PCI address of the graphics card behind an I2C node, such as `0000:01:00.0`.
pub fn card(sys: &Path, found: &Found) -> Option<String> {
    let bus = found.node().file_name()?;
    let adapter = sys.join("class/i2c-dev").join(bus).join("device");
    let adapter = adapter.canonicalize().ok()?;
    Some(adapter.parent()?.file_name()?.to_str()?.into())
}

/// Creates a folder that only the daemon may open.
pub fn private_folder(path: &Path) -> io::Result<()> {
    let mut folder = DirBuilder::new();
    folder.recursive(true).mode(0o700).create(path)
}

/// Creates the socket, for root and the group. The caller holds the lock, so an existing socket
/// is a leftover.
pub fn listen(path: &Path) -> io::Result<UnixListener> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(path)?;
    match Group::from_name(GROUP) {
        Ok(Some(group)) if geteuid().is_root() => {
            chown(path, None, Some(group.gid))?;
        }
        _ => tracing::warn!("no group `{GROUP}`, only root can use the API"),
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
    Ok(listener)
}

/// Root, or who runs the daemon. Not bound by the limits, so that the release before a sleep always
/// gets through.
pub fn is_owner(user: u32) -> bool {
    user == 0 || user == geteuid().as_raw()
}

/// The user number and who it is.
pub fn identify(stream: &UnixStream) -> io::Result<(u32, User)> {
    let peer = getsockopt(stream, PeerCredentials)?;
    let (uid, gid) = (peer.uid(), peer.gid());
    Ok((uid, User { uid, gid }))
}

/// The user behind a connection. Pictures are read with their rights.
#[derive(Debug, Clone, Copy)]
pub struct User {
    pub uid: u32,
    pub gid: u32,
}

impl User {
    #[cfg(test)]
    pub fn me() -> Self {
        let (uid, gid) = (geteuid().as_raw(), getegid().as_raw());
        Self { uid, gid }
    }

    /// Whoever could connect: the rights of the socket turn the others away.
    pub fn allowed(self) -> bool {
        true
    }

    /// Reads a picture with the rights of the user, not with those of the daemon. Additional groups
    /// of the user do not count.
    pub fn read_picture(self, path: &Path) -> Result<Vec<u8>, String> {
        if !geteuid().is_root() || self.uid == 0 {
            return read_picture(path);
        }
        // Both calls change only the thread that makes them, so it ends right after.
        let read = || {
            setfsgid(Gid::from_raw(self.gid));
            setfsuid(Uid::from_raw(self.uid));
            // They report no failure, but return what was set before. This value is never valid.
            if setfsuid(Uid::from_raw(u32::MAX)).as_raw() != self.uid {
                return Err("the rights of the user cannot be taken".into());
            }
            read_picture(path)
        };
        std::thread::scope(|s| s.spawn(read).join())
            .unwrap_or_else(|_| Err("the picture cannot be read".into()))
    }
}

/// Opening some special files has effects, `/dev/watchdog` for example restarts the computer. So the
/// path is looked up without opening it first.
fn read_picture(path: &Path) -> Result<Vec<u8>, String> {
    if !path.is_absolute() {
        return Err("the path must be absolute".into());
    }
    let open = |path: &Path, flags: OFlag| {
        let mut options = OpenOptions::new();
        let options = options.read(true).custom_flags(flags.bits());
        options.open(path).map_err(|e| e.to_string())
    };
    let place = open(path, OFlag::O_PATH)?;
    let info = place.metadata().map_err(|e| e.to_string())?;
    let same = PathBuf::from(format!("/proc/self/fd/{}", place.as_raw_fd()));
    let system = fstatfs(&place).map_err(|e| e.to_string())?;
    let special = [
        statfs::PROC_SUPER_MAGIC,
        statfs::SYSFS_MAGIC,
        statfs::DEBUGFS_MAGIC,
        statfs::TRACEFS_MAGIC,
    ];
    if !info.is_file() || special.contains(&system.filesystem_type()) {
        return Err("not a regular file".into());
    }
    let file = open(&same, OFlag::O_NONBLOCK | OFlag::O_NOCTTY)?;
    super::read_all(file)
}

/// Logs to stderr, filtered by `GLINT_LOG`.
fn start_log() {
    let filter = EnvFilter::try_from_env("GLINT_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    let log = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .with_target(false)
        .without_time();
    // Fails only if a log exists already.
    let _ = log.try_init();
}

fn notify(state: NotifyState<'_>) {
    if let Err(error) = sd_notify::notify(&[state]) {
        tracing::warn!("service manager: {error}");
    }
}

/// Runs until a signal arrives, then releases every device.
pub fn run() -> Result<()> {
    start_log();
    if geteuid().is_root() {
        // Or pictures would be read with the groups of root, see `look::User`.
        setgroups(&[]).context("groups")?;
    }
    // Before any device is touched, so that no signal ends the process without a release.
    let mut signals = Signals::new([SIGTERM, SIGINT, SIGHUP]).context("signals")?;
    let daemon = Daemon::start(System::real()?)?;
    let events = daemon.events();
    threads::spawn("signals", daemon.events(), move || {
        for _ in signals.forever() {
            notify(NotifyState::Stopping);
            let _ = events.send(Event::Stop);
        }
    })?;
    notify(NotifyState::Ready);
    daemon.supervise(|| notify(NotifyState::Watchdog))
}

/// Releases devices that a crashed daemon left behind, from their markers.
pub fn release() -> Result<()> {
    start_log();
    crate::release::release(&System::real()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_tools_are_found() {
        let proc = tempfile::tempdir().unwrap();
        let run = |pid: &str, name: &str| {
            fs::create_dir(proc.path().join(pid)).unwrap();
            fs::write(proc.path().join(pid).join("comm"), format!("{name}\n")).unwrap();
        };
        run("1", "systemd");
        run("20", "openrgb-helper");
        assert_eq!(other_tool(proc.path()), None);
        run("300", "OpenLinkHub");
        assert_eq!(other_tool(proc.path()).as_deref(), Some("OpenLinkHub"));
    }
    #[test]
    fn processor_times_come_from_the_first_line() {
        let stat = "cpu  30 0 15 130 20 0 5 0 25 0\ncpu0 1";
        assert_eq!(parse_stat(stat), Some((50, 200)));
        assert_eq!(parse_stat("intr 1 2 3"), None);
        assert_eq!(parse_stat("cpu  1 2"), None);
    }
}
