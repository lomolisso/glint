//! What glint needs from Windows, in place of sysfs, hidraw and i2c-dev.
//!
//! - [`hid`]: HID devices through the HID class driver.
//! - [`nvapi`]: I2C on NVIDIA graphics cards, through the driver's NVAPI.
//! - [`pawnio`]: the memory bus (SMBus) and processor temperatures, through the PawnIO driver.
//! - [`smbios`]: memory part numbers from the firmware tables, so no SPD is ever read.
//! - [`security`]: who may change the configuration, and who a client is.
//! - [`system`]: processes and processor times.
//!
//! These are the only files of glint, besides the hidraw transport, where `unsafe` is allowed: each
//! one wraps a C interface and keeps its pointers inside.
#![allow(unsafe_code)]

pub mod hid;
pub mod nvapi;
pub mod pawnio;
pub mod security;
pub mod smbios;
pub mod system;

use std::ffi::{OsStr, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_BAD_COMMAND, ERROR_BUSY, ERROR_DEVICE_NOT_CONNECTED,
    ERROR_FILE_NOT_FOUND, ERROR_GEN_FAILURE, ERROR_INVALID_HANDLE, ERROR_NO_SUCH_DEVICE,
    ERROR_OPERATION_ABORTED, ERROR_PATH_NOT_FOUND, ERROR_SEM_TIMEOUT, ERROR_SHARING_VIOLATION,
    FreeLibrary, GetLastError, HMODULE, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};

use crate::error::TransportError;

/// A path or name as Windows wants it: UTF-16 with a final 0.
pub(crate) fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

/// UTF-16 up to the first 0.
pub(crate) fn from_wide(text: &[u16]) -> String {
    let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
    String::from_utf16_lossy(text.get(..end).unwrap_or_default())
}

/// The error of the last call of this thread.
pub(crate) fn last_error() -> u32 {
    // SAFETY: reads a value of the thread.
    unsafe { GetLastError() }
}

/// Sorts Windows errors by what the caller can do about them, like the errnos on Linux.
pub(crate) fn error(code: u32) -> TransportError {
    match code {
        ERROR_DEVICE_NOT_CONNECTED
        | ERROR_FILE_NOT_FOUND
        | ERROR_PATH_NOT_FOUND
        | ERROR_NO_SUCH_DEVICE
        | ERROR_INVALID_HANDLE => TransportError::Gone,
        ERROR_SEM_TIMEOUT | WAIT_TIMEOUT | ERROR_OPERATION_ABORTED => TransportError::Timeout,
        ERROR_SHARING_VIOLATION | ERROR_BUSY => TransportError::Busy,
        ERROR_ACCESS_DENIED => TransportError::Denied,
        // A device that stalls a transfer, as `EPIPE` or `EIO` on Linux.
        ERROR_GEN_FAILURE | ERROR_BAD_COMMAND => TransportError::Io(code as i32),
        other => TransportError::Io(other as i32),
    }
}

pub(crate) fn last_transport_error() -> TransportError {
    error(last_error())
}

/// A DLL, loaded only from a full path or from System32, never from the current or the program's
/// folder.
pub(crate) struct Library(HMODULE);

// SAFETY: a module handle may be used from any thread.
unsafe impl Send for Library {}
// SAFETY: as above, GetProcAddress is thread safe.
unsafe impl Sync for Library {}

impl Library {
    /// A DLL of System32, such as `nvapi64.dll`.
    pub(crate) fn system(name: &str) -> Option<Self> {
        let name = wide(name);
        // SAFETY: the name is a valid string with a final 0.
        let module = unsafe {
            LoadLibraryExW(
                name.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        (!module.is_null()).then_some(Self(module))
    }

    /// A DLL at an absolute path. Its own dependencies come from System32 and its folder.
    pub(crate) fn at(path: &Path) -> Option<Self> {
        if !path.is_absolute() {
            return None;
        }
        let name = wide(path);
        // LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32
        const FLAGS: u32 = 0x0000_0100 | LOAD_LIBRARY_SEARCH_SYSTEM32;
        // SAFETY: as above.
        let module = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), FLAGS) };
        (!module.is_null()).then_some(Self(module))
    }

    /// The address of an exported function, or `None`.
    pub(crate) fn symbol(&self, name: &std::ffi::CStr) -> Option<*const c_void> {
        // SAFETY: the module is loaded and the name ends with 0.
        let address = unsafe { GetProcAddress(self.0, name.as_ptr().cast()) };
        address.map(|f| f as *const c_void)
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: the handle came from LoadLibraryExW and is freed once.
        unsafe { FreeLibrary(self.0) };
    }
}

/// `%ProgramData%`, normally `C:\ProgramData`.
pub fn program_data() -> std::path::PathBuf {
    std::env::var_os("ProgramData").map_or_else(|| r"C:\ProgramData".into(), Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_become_what_the_caller_can_act_on() {
        use TransportError::*;
        assert_eq!(error(ERROR_DEVICE_NOT_CONNECTED), Gone);
        assert_eq!(error(ERROR_FILE_NOT_FOUND), Gone);
        assert_eq!(error(ERROR_SEM_TIMEOUT), Timeout);
        assert_eq!(error(ERROR_SHARING_VIOLATION), Busy);
        assert_eq!(error(ERROR_ACCESS_DENIED), Denied);
        assert_eq!(error(ERROR_GEN_FAILURE), Io(31));
    }

    #[test]
    fn strings_go_both_ways() {
        let text = wide("hid#vid_1b1c");
        assert_eq!(text.last(), Some(&0));
        assert_eq!(from_wide(&text), "hid#vid_1b1c");
        assert_eq!(from_wide(&[0x41, 0, 0x42]), "A");
    }

    #[test]
    fn libraries_come_only_from_full_paths() {
        assert!(Library::at(Path::new("kernel32.dll")).is_none());
        let kernel = Library::system("kernel32.dll").unwrap();
        assert!(kernel.symbol(c"GetTickCount64").is_some());
        assert!(kernel.symbol(c"NoSuchFunction").is_none());
    }
}
