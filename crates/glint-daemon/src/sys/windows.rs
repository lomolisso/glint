//! What the daemon does differently on Windows: it runs as a service, logs to a file, listens on
//! an AF_UNIX socket that file permissions do not guard, and reads pictures as the client.
#![allow(unsafe_code)]

use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::os::windows::io::AsRawSocket;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};
use glint_core::bus::Found;
pub use glint_core::windows::system::cpu_times;
use glint_core::windows::{nvapi, program_data, security, system};
use tracing_subscriber::EnvFilter;
pub use uds_windows::{UnixListener, UnixStream};
use windows_service::service::{
    PowerEventParam, ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState,
    ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{
    self, ServiceControlHandlerResult, ServiceStatusHandle,
};
use windows_service::{define_windows_service, service_dispatcher};
use windows_sys::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, SetConsoleCtrlHandler,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

use super::Paths;
use crate::daemon::Daemon;
use crate::mailbox::Mode;
use crate::shared::{Event, Shared, System};

/// The name of the service, as the installer registers it.
const SERVICE: &str = "glintd";
/// A log larger than this is moved aside when the daemon starts.
const MAX_LOG: u64 = 4 << 20;
/// Windows started the program, but not as a service.
const NOT_A_SERVICE: i32 = 1063;

/// `C:\ProgramData\glint`.
fn base() -> PathBuf {
    program_data().join("glint")
}

/// Everything is in one folder. Windows has no sysfs and no procfs.
pub fn paths() -> Paths {
    let base = base();
    Paths {
        config: base.join("config.toml"),
        devices: base.join("devices"),
        state: base.join("state"),
        run: base.join("run"),
        sys: PathBuf::new(),
        proc: PathBuf::new(),
    }
}

/// Programs that drive the same devices, by the name of their file, in lower case.
const OTHER_TOOLS: [&str; 5] = [
    "icue.exe",
    "openrgb.exe",
    "signalrgb.exe",
    "fancontrol.exe",
    "openlinkhub.exe",
];

/// The name of another running tool for the same devices.
pub fn other_tool(_: &Path) -> Option<String> {
    let processes = system::processes();
    processes
        .into_iter()
        .find(|name| OTHER_TOOLS.contains(&name.to_lowercase().as_str()))
}

/// The PCI address of the graphics card behind an NVAPI node, which names it.
pub fn card(_: &Path, found: &Found) -> Option<String> {
    nvapi::parse_node(found.node()).map(|(card, _)| card)
}

/// Creates a folder. The installer gives `C:\ProgramData\glint` to SYSTEM and administrators only.
pub fn private_folder(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)
}

/// The user behind a connection. Pictures are read with their rights.
#[derive(Debug, Clone, Copy)]
pub struct User(pub security::Peer);

impl User {
    #[cfg(test)]
    pub fn me() -> Self {
        Self(
            security::Peer::of_process(std::process::id()).unwrap_or(security::Peer {
                pid: std::process::id(),
                user: 1,
                owner: true,
                allowed: true,
            }),
        )
    }

    /// An administrator, SYSTEM, a member of the group `glint`, or who runs the daemon.
    pub fn allowed(self) -> bool {
        self.0.allowed
    }

    /// Reads a picture with the rights of the user, not with those of the daemon.
    pub fn read_picture(self, path: &Path) -> Result<Vec<u8>, String> {
        let path = path.to_path_buf();
        self.0.run_as(move || read_picture(&path))?
    }
}

/// Only plain files on a drive: no device paths such as `\\.\PhysicalDrive0`, and no shares,
/// which would send the user's credentials elsewhere.
fn read_picture(path: &Path) -> Result<Vec<u8>, String> {
    let on_drive = matches!(
        path.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_))
    );
    if !path.is_absolute() || !on_drive {
        return Err("the path must be absolute and on a drive, such as C:\\".into());
    }
    let file = File::open(path).map_err(|e| e.to_string())?;
    let info = file.metadata().map_err(|e| e.to_string())?;
    if !info.is_file() {
        return Err("not a regular file".into());
    }
    super::read_all(file)
}

/// Creates the socket. Anyone may connect: the daemon itself turns away who is not allowed, with
/// an answer that says why.
pub fn listen(path: &Path) -> io::Result<UnixListener> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(path)?;
    security::open_socket(path)?;
    Ok(listener)
}

/// Who is on the other end. Owners get the user number 0, as root on Linux, so that the limits
/// for clients leave them out.
pub fn identify(stream: &UnixStream) -> io::Result<(u32, User)> {
    let pid = security::peer_pid(stream.as_raw_socket())?;
    let peer = security::Peer::of_process(pid)?;
    let number = if peer.owner { 0 } else { peer.user.max(1) };
    Ok((number, User(peer)))
}

/// Not bound by the limits, see [`identify`].
pub fn is_owner(user: u32) -> bool {
    user == 0
}

/// Logs to `glintd.log`, or to stderr in a console, filtered by `GLINT_LOG`.
fn start_log(console: bool) {
    let filter = EnvFilter::try_from_env("GLINT_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    let log = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false);
    if console {
        let _ = log.with_writer(io::stderr).without_time().try_init();
        return;
    }
    let path = base().join("glintd.log");
    if fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG) {
        let _ = fs::rename(&path, path.with_extension("log.old"));
    }
    match File::options().create(true).append(true).open(&path) {
        Ok(file) => {
            let _ = log
                .with_writer(Mutex::new(file))
                .with_ansi(false)
                .try_init();
        }
        Err(_) => {
            let _ = log.with_writer(io::stderr).try_init();
        }
    }
}

/// Runs as the service `glintd`, or in a console until Ctrl+C.
pub fn run() -> Result<()> {
    match service_dispatcher::start(SERVICE, ffi_service_main) {
        Ok(()) => Ok(()),
        Err(windows_service::Error::Winapi(e)) if e.raw_os_error() == Some(NOT_A_SERVICE) => {
            start_log(true);
            console()
        }
        Err(e) => Err(e).context("service"),
    }
}

/// Releases devices that a crashed daemon left behind, from their markers.
pub fn release() -> Result<()> {
    start_log(true);
    crate::release::release(&System::real()?)
}

/// Where Ctrl+C goes, once the daemon runs.
static CONSOLE: OnceLock<Sender<Event>> = OnceLock::new();
/// Someone asked for the end, with Ctrl+C or through the service manager.
static ASKED: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn on_console(event: u32) -> i32 {
    if matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT) {
        ASKED.store(true, Ordering::SeqCst);
        if let Some(events) = CONSOLE.get() {
            let _ = events.send(Event::Stop);
        }
        if event == CTRL_CLOSE_EVENT {
            // Windows ends the process when this returns, and after five seconds anyway.
            thread::sleep(Duration::from_secs(10));
        }
        // Handled: the process waits for the release.
        return 1;
    }
    0
}

fn console() -> Result<()> {
    // Before any device is touched, so that nothing ends the process without a release.
    // SAFETY: a function that lives as long as the process.
    if unsafe { SetConsoleCtrlHandler(Some(on_console), 1) } == 0 {
        tracing::warn!(
            "Ctrl+C does not release the devices: {}",
            io::Error::last_os_error()
        );
    }
    let daemon = start()?;
    let events = CONSOLE.get_or_init(|| daemon.events());
    if ASKED.load(Ordering::SeqCst) {
        let _ = events.send(Event::Stop);
    }
    tracing::info!("running, Ctrl+C releases all devices and ends");
    daemon.supervise(|| {})
}

/// Releases what a crashed daemon left behind, because Windows runs nothing after a service ends,
/// then starts.
fn start() -> Result<Daemon> {
    if let Err(error) = crate::release::release(&System::real()?) {
        tracing::warn!("{error:#}");
    }
    Daemon::start(System::real()?)
}

define_windows_service!(ffi_service_main, service_main);

fn service_main(_: Vec<OsString>) {
    start_log(false);
    if let Err(error) = service() {
        tracing::error!("service: {error}");
    }
}

/// Does what systemd does with `WatchdogSec`: calls `end` if nobody called the result for
/// `periods`. They are counted, because a clock also goes on while the computer sleeps.
fn watchdog(period: Duration, periods: u32, end: impl FnOnce() + Send + 'static) -> impl Fn() {
    let missed = Arc::new(AtomicU32::new(0));
    let count = missed.clone();
    thread::spawn(move || {
        while count.fetch_add(1, Ordering::SeqCst) < periods {
            thread::sleep(period);
        }
        end();
    });
    move || missed.store(0, Ordering::SeqCst)
}

/// The service manager starts the service again, which releases the devices first.
fn hangs() {
    tracing::error!("a thread hangs, ending the daemon");
    // At once. `abort` waits for the error report of Windows, which can take half a minute.
    // SAFETY: only ends this process.
    unsafe { TerminateProcess(GetCurrentProcess(), 1) };
}

/// Changes hands like `glint suspend` and `glint resume` do before and after a sleep on Linux.
fn power(shared: &Shared, event: PowerEventParam) {
    let mode = match event {
        PowerEventParam::Suspend => Mode::Released,
        PowerEventParam::ResumeAutomatic | PowerEventParam::ResumeSuspend => Mode::Run,
        _ => return,
    };
    if let Err(error) = shared.change_mode(mode) {
        tracing::warn!("{error}");
    }
}

fn status(state: ServiceState, code: u32) -> ServiceStatus {
    let controls = match state {
        ServiceState::Running => {
            ServiceControlAccept::STOP
                | ServiceControlAccept::SHUTDOWN
                | ServiceControlAccept::POWER_EVENT
        }
        _ => ServiceControlAccept::empty(),
    };
    ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: controls,
        exit_code: ServiceExitCode::Win32(code),
        checkpoint: 0,
        wait_hint: Duration::from_secs(20),
        process_id: None,
    }
}

fn service() -> windows_service::Result<()> {
    let events: Arc<Mutex<Option<Sender<Event>>>> = Arc::default();
    let shared: Arc<OnceLock<Arc<Shared>>> = Arc::default();
    let reports: Arc<OnceLock<ServiceStatusHandle>> = Arc::default();
    let (to_stop, to_change, to_report) = (events.clone(), shared.clone(), reports.clone());
    let handler = move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            ASKED.store(true, Ordering::SeqCst);
            // The release can take seconds.
            if let Some(handle) = to_report.get() {
                let _ = handle.set_service_status(status(ServiceState::StopPending, 0));
            }
            if let Some(events) = &*crate::lock(&to_stop) {
                let _ = events.send(Event::Stop);
            }
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::PowerEvent(event) => {
            if let Some(shared) = to_change.get() {
                power(shared, event);
            }
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    let handle = service_control_handler::register(SERVICE, handler)?;
    let _ = reports.set(handle);
    let _ = handle.set_service_status(status(ServiceState::StartPending, 0));
    let result = start().and_then(|daemon| {
        *crate::lock(&events) = Some(daemon.events());
        let _ = shared.set(daemon.shared.clone());
        let _ = handle.set_service_status(status(ServiceState::Running, 0));
        tracing::info!("running");
        daemon.supervise(watchdog(Duration::from_secs(1), 15, hangs))
    });
    // Before the report, because the process can end right after it.
    if let Err(error) = &result {
        tracing::error!("{error:#}");
    }
    // After a failure the service manager restarts the service, but not one that was stopped.
    let code = u32::from(result.is_err() && !ASKED.load(Ordering::SeqCst));
    handle.set_service_status(status(ServiceState::Stopped, code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_watchdog_ends_only_a_silent_daemon() {
        let (ended, end) = std::sync::mpsc::channel();
        let alive = watchdog(Duration::from_millis(100), 5, move || {
            let _ = ended.send(());
        });
        for _ in 0..20 {
            alive();
            assert!(end.recv_timeout(Duration::from_millis(50)).is_err());
        }
        assert!(end.recv_timeout(Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn pictures_come_from_drives_only() {
        for path in [
            r"\\.\PhysicalDrive0",
            r"\\server\share\a.png",
            r"relative\a.png",
            r"\\?\C:\a.png",
        ] {
            assert!(read_picture(Path::new(path)).is_err(), "{path}");
        }
        let dir = tempfile::tempdir().unwrap();
        let picture = dir.path().join("a.png");
        fs::write(&picture, b"png").unwrap();
        assert_eq!(read_picture(&picture).unwrap(), b"png");
        assert!(read_picture(dir.path()).is_err(), "a folder");
    }

    #[test]
    fn pictures_are_read_as_the_client() {
        let dir = tempfile::tempdir().unwrap();
        let picture = dir.path().join("a.png");
        fs::write(&picture, b"png").unwrap();
        assert_eq!(User::me().read_picture(&picture).unwrap(), b"png");
    }

    #[test]
    fn a_client_is_known_by_its_process() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("glint.sock");
        let listener = listen(&path).unwrap();
        let _client = UnixStream::connect(&path).unwrap();
        let (stream, _) = listener.accept().unwrap();
        let (_, user) = identify(&stream).unwrap();
        assert_eq!(user.0.pid, std::process::id());
        assert!(user.allowed(), "who runs the daemon may use it");
    }
}
