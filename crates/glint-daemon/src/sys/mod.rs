//! What differs between Linux and Windows. Each system has a file with the same functions, so the
//! rest of the daemon does not ask which one it runs on.

use std::fs::File;
use std::io::Read;
use std::path::PathBuf;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub use unix::*;
#[cfg(windows)]
pub use windows::*;

use crate::look::MAX_PICTURE;

/// Where glint keeps its files, and where the kernel shows its own.
pub struct Paths {
    pub config: PathBuf,
    /// Local data files.
    pub devices: PathBuf,
    /// Survives a restart of the computer.
    pub state: PathBuf,
    pub run: PathBuf,
    /// Empty on Windows, as is `proc`.
    pub sys: PathBuf,
    pub proc: PathBuf,
}

/// Reads an open picture, up to the limit.
fn read_all(file: File) -> Result<Vec<u8>, String> {
    let mut picture = Vec::new();
    file.take(MAX_PICTURE + 1)
        .read_to_end(&mut picture)
        .map_err(|e| e.to_string())?;
    if picture.len() as u64 > MAX_PICTURE {
        return Err(format!("larger than {} MiB", MAX_PICTURE >> 20));
    }
    Ok(picture)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clients_look_where_the_daemon_listens() {
        let socket = paths().run.join("glint.sock");
        assert_eq!(socket, PathBuf::from(glint_client::SOCKET));
    }
}
