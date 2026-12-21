//! One owner per device: one daemon at a time, and no other tool beside it.

use std::fs::{self, File, TryLockError};
use std::io;
use std::path::Path;

/// Programs that drive the same devices, as the kernel names their processes, in lower case.
#[cfg(unix)]
const OTHER_TOOLS: [&str; 4] = ["openlinkhub", "openrgb", "coolercontrold", "liquidctl"];

/// A kernel lock (`flock`). It ends with the process, however that ends, so a file that is left
/// behind blocks nothing.
#[derive(Debug)]
pub struct Lock(#[expect(dead_code, reason = "dropping the file ends the lock")] File);

impl Lock {
    pub fn take(run: &Path) -> io::Result<Self> {
        fs::create_dir_all(run)?;
        let path = run.join("lock");
        let file = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(Self(file)),
            Err(TryLockError::WouldBlock) => Err(io::Error::new(
                io::ErrorKind::ResourceBusy,
                "the glint daemon is running",
            )),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }
}

/// The name of another running tool for the same devices. `proc` is `/proc` outside of tests.
#[cfg(unix)]
pub fn other_tool(proc: &Path) -> Option<String> {
    let processes = fs::read_dir(proc).ok()?.flatten();
    processes
        .filter_map(|process| fs::read_to_string(process.path().join("comm")).ok())
        .map(|name| name.trim().to_string())
        .find(|name| OTHER_TOOLS.contains(&name.to_lowercase().as_str()))
}

/// The name of another running tool for the same devices. Windows has no `/proc`.
#[cfg(windows)]
pub fn other_tool(_: &Path) -> Option<String> {
    crate::windows::other_tool()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_can_hold_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("glint");
        let first = Lock::take(&run).unwrap();
        let error = Lock::take(&run).unwrap_err();
        assert!(error.to_string().contains("is running"));
        drop(first);
        assert!(run.join("lock").exists(), "the file alone blocks nothing");
        Lock::take(&run).unwrap();
    }

    #[cfg(unix)]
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
}
