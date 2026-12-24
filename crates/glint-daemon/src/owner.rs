//! One daemon at a time.

use std::fs::{self, File, TryLockError};
use std::io;
use std::path::Path;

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
}
