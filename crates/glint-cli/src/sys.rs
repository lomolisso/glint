//! What differs between Linux and Windows in the command line.

#[cfg(unix)]
pub use unix::*;
#[cfg(windows)]
pub use windows::*;

#[cfg(unix)]
mod unix {
    use std::fs;
    use std::io::{self, Write};
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::path::Path;

    /// How to start the daemon.
    pub const START: &str = "`sudo systemctl enable --now glintd`";
    pub const RESTART: &str = "`sudo systemctl restart glintd`";
    /// Who may write the configuration.
    pub const ADMIN: &str = "root";

    /// Fails if the file exists, also if it appeared a moment ago.
    pub fn create(path: &Path, text: &str) -> io::Result<()> {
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
}

#[cfg(windows)]
mod windows {
    use std::fs;
    use std::io::{self, Write};
    use std::path::Path;

    /// How to start the daemon.
    pub const START: &str = "`sc.exe start glintd` as administrator";
    pub const RESTART: &str = "`sc.exe stop glintd` and `sc.exe start glintd` as administrator";
    /// Who may write the configuration.
    pub const ADMIN: &str = "an administrator";

    /// Fails if the file exists, also if it appeared a moment ago. The file gets the rights of
    /// `C:\ProgramData\glint`, which only administrators may change.
    pub fn create(path: &Path, text: &str) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut file = fs::File::options()
            .write(true)
            .create_new(true)
            .open(path)?;
        file.write_all(text.as_bytes())
    }
}
