//! Processes and processor times, in place of `/proc`.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use windows_sys::Win32::Foundation::{FILETIME, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::GetSystemTimes;

use super::from_wide;

/// The file names of all running programs, such as `OpenRGB.exe`.
pub fn processes() -> Vec<String> {
    // SAFETY: plain values; the handle is owned below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    // SAFETY: a new handle that nothing else owns.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    // SAFETY: all zeros is a valid PROCESSENTRY32W; its size is set before use.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut names = Vec::new();
    // SAFETY: the snapshot is open and the entry has its size.
    let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } != 0;
    while more {
        names.push(from_wide(&entry.szExeFile));
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } != 0;
    }
    names
}

fn ticks(time: FILETIME) -> u64 {
    u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)
}

/// Busy and whole processor time since the start of the computer, in units of 100 ns.
pub fn cpu_times() -> Option<(u64, u64)> {
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut idle, mut kernel, mut user) = (zero, zero, zero);
    // SAFETY: three local structures to fill.
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return None;
    }
    // Kernel time includes the idle time.
    let all = ticks(kernel) + ticks(user);
    Some((all.saturating_sub(ticks(idle)), all))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_program_is_running() {
        let me = std::env::current_exe().unwrap();
        let name = me.file_name().unwrap().to_str().unwrap();
        assert!(processes().iter().any(|p| p.eq_ignore_ascii_case(name)));
    }

    #[test]
    fn the_processor_has_been_busy_part_of_the_time() {
        let (busy, all) = cpu_times().unwrap();
        assert!(busy <= all && all > 0);
    }
}
