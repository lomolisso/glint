//! Who may do what, the Windows way.
//!
//! - [`protected`]: a file that only administrators can change, in place of "owned by root and
//!   writable by nobody else".
//! - [`Peer`]: the user behind a connection, in place of `SO_PEERCRED`. Its token says whether the
//!   user is an elevated administrator (like root) or in the group `glint`.
//! - [`Peer::run_as`]: runs a function with the rights of that user, in place of `setfsuid`.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawSocket};
use std::path::Path;

use windows_sys::Win32::Foundation::{HANDLE, LocalFree};
use windows_sys::Win32::Networking::WinSock::{SOCKET, WSAIoctl};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, DuplicateTokenEx, GetAce,
    GetTokenInformation, IsWellKnownSid, LookupAccountNameW, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
    SID_NAME_USE, SecurityImpersonation, SetFileSecurityW, TOKEN_DUPLICATE, TOKEN_GROUPS,
    TOKEN_IMPERSONATE, TOKEN_QUERY, TOKEN_USER, TokenGroups, TokenImpersonation, TokenUser,
    WinBuiltinAdministratorsSid, WinLocalSystemSid,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION, SetThreadToken,
};

use super::{from_wide, last_error, last_transport_error, wide};
use crate::error::TransportError;

/// SE_GROUP_ENABLED.
const SE_GROUP_ENABLED: u32 = 4;

/// SIO_AF_UNIX_GETPEERPID of afunix.h: _WSAIOR(IOC_VENDOR, 256).
const GET_PEER_PID: u32 = 0x5800_0100;
/// Rights that change a file or who may change it.
const WRITE_RIGHTS: u32 = 0x0002 // FILE_WRITE_DATA
    | 0x0004 // FILE_APPEND_DATA
    | 0x0010 // FILE_WRITE_EA
    | 0x0100 // FILE_WRITE_ATTRIBUTES
    | 0x0001_0000 // DELETE
    | 0x0004_0000 // WRITE_DAC
    | 0x0008_0000 // WRITE_OWNER
    | 0x1000_0000 // GENERIC_ALL
    | 0x4000_0000; // GENERIC_WRITE
const ACCESS_ALLOWED: u8 = 0;
const INHERIT_ONLY: u8 = 0x08;
const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
/// For the socket: SYSTEM and administrators may do anything, signed-in users may read and write,
/// which AF_UNIX needs for a connection. Nobody else may delete it or change its rights.
const SOCKET_RIGHTS: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FRFW;;;AU)";
/// For a mutex that hardware tools share: they all run as SYSTEM or as an administrator.
const MUTEX_RIGHTS: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)";

/// Members of this local group may use the API, as the group `glint` on Linux.
pub const GROUP: &str = "glint";

/// The text form of a SID, such as `S-1-5-18`.
fn sid_text(sid: PSID) -> Option<String> {
    let mut text = std::ptr::null_mut();
    // SAFETY: `sid` is valid, `text` receives a string that is freed below.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return None;
    }
    // SAFETY: a string with a final 0, written by Windows.
    let length = (0..).take_while(|&i| unsafe { *text.add(i) } != 0).count();
    // SAFETY: as above, `length` characters.
    let result = from_wide(unsafe { std::slice::from_raw_parts(text, length) });
    // SAFETY: allocated by ConvertSidToStringSidW.
    unsafe { LocalFree(text.cast()) };
    Some(result)
}

/// SYSTEM, the administrators and TrustedInstaller: who may change the system.
fn is_trusted(sid: PSID) -> bool {
    // SAFETY: `sid` is valid.
    let known = |kind| unsafe { IsWellKnownSid(sid, kind) } != 0;
    known(WinLocalSystemSid)
        || known(WinBuiltinAdministratorsSid)
        || sid_text(sid).as_deref() == Some(TRUSTED_INSTALLER)
}

/// Whether only SYSTEM, administrators and TrustedInstaller own and may change a file.
pub fn protected(path: &Path) -> Result<bool, String> {
    let name = wide(path);
    let (mut owner, mut dacl, mut descriptor): (PSID, *mut ACL, PSECURITY_DESCRIPTOR) = (
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
    );
    // SAFETY: the name ends with 0; the pointers receive parts of `descriptor`, freed below.
    let status = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(std::io::Error::from_raw_os_error(status as i32).to_string());
    }
    // A missing DACL lets everybody do everything.
    let mut safe = !owner.is_null() && is_trusted(owner) && !dacl.is_null();
    if safe {
        // SAFETY: a valid ACL from the descriptor.
        let count = unsafe { (*dacl).AceCount };
        for index in 0..u32::from(count) {
            let mut ace = std::ptr::null_mut();
            // SAFETY: the index is below the count; `ace` points into the ACL.
            if unsafe { GetAce(dacl, index, &mut ace) } == 0 {
                safe = false;
                break;
            }
            // SAFETY: every ACE starts with its header.
            let header = unsafe { &*ace.cast::<ACE_HEADER>() };
            if header.AceType != ACCESS_ALLOWED || header.AceFlags & INHERIT_ONLY != 0 {
                continue;
            }
            // SAFETY: an ACCESS_ALLOWED ACE, whose SID starts at SidStart.
            let allowed = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
            let sid = std::ptr::from_ref(&allowed.SidStart).cast_mut().cast();
            if allowed.Mask & WRITE_RIGHTS != 0 && !is_trusted(sid) {
                safe = false;
                break;
            }
        }
    }
    // SAFETY: allocated by GetNamedSecurityInfoW.
    unsafe { LocalFree(descriptor.cast()) };
    Ok(safe)
}

/// The process at the other end of an AF_UNIX socket.
pub fn peer_pid(socket: RawSocket) -> std::io::Result<u32> {
    let mut pid = 0u32;
    let mut returned = 0;
    // SAFETY: the socket is open, the output is a u32 and its size is given.
    let status = unsafe {
        WSAIoctl(
            socket as SOCKET,
            GET_PEER_PID,
            std::ptr::null(),
            0,
            std::ptr::from_mut(&mut pid).cast(),
            4,
            &mut returned,
            std::ptr::null_mut(),
            None,
        )
    };
    if status != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(pid)
}

/// Information of a token, in a buffer of the size Windows asks for.
fn token_info(token: HANDLE, class: i32) -> Option<Vec<u64>> {
    let mut size = 0;
    // SAFETY: asks for the size only.
    unsafe { GetTokenInformation(token, class, std::ptr::null_mut(), 0, &mut size) };
    if size == 0 {
        return None;
    }
    // u64, so the structures inside are aligned.
    let mut buf = vec![0u64; (size as usize).div_ceil(8)];
    // SAFETY: the buffer has at least `size` bytes.
    let ok = unsafe { GetTokenInformation(token, class, buf.as_mut_ptr().cast(), size, &mut size) };
    (ok != 0).then_some(buf)
}

fn token_user(token: HANDLE) -> Option<String> {
    let buf = token_info(token, TokenUser)?;
    // SAFETY: GetTokenInformation wrote a TOKEN_USER at the start.
    let user = unsafe { &*buf.as_ptr().cast::<TOKEN_USER>() };
    sid_text(user.User.Sid)
}

/// The enabled groups of a token. A group that UAC filtered out is not enabled.
fn enabled_groups(token: HANDLE) -> Vec<String> {
    let Some(buf) = token_info(token, TokenGroups) else {
        return Vec::new();
    };
    // SAFETY: GetTokenInformation wrote a TOKEN_GROUPS at the start, with GroupCount entries.
    let groups = unsafe { &*buf.as_ptr().cast::<TOKEN_GROUPS>() };
    let entries = groups.Groups.as_ptr();
    (0..groups.GroupCount as usize)
        // SAFETY: the index is below the count.
        .map(|i| unsafe { &*entries.add(i) })
        .filter(|group| group.Attributes & SE_GROUP_ENABLED != 0)
        .filter_map(|group| sid_text(group.Sid))
        .collect()
}

/// The SID of a local group, if it exists.
fn group_sid(name: &str) -> Option<String> {
    let name = wide(name);
    let (mut size, mut domain_size, mut kind): (u32, u32, SID_NAME_USE) = (0, 0, 0);
    // SAFETY: asks for the sizes.
    unsafe {
        LookupAccountNameW(
            std::ptr::null(),
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            &mut domain_size,
            &mut kind,
        )
    };
    if size == 0 {
        return None;
    }
    let mut sid = vec![0u64; (size as usize).div_ceil(8)];
    let mut domain = vec![0u16; domain_size as usize];
    // SAFETY: both buffers have the sizes asked for.
    let ok = unsafe {
        LookupAccountNameW(
            std::ptr::null(),
            name.as_ptr(),
            sid.as_mut_ptr().cast(),
            &mut size,
            domain.as_mut_ptr(),
            &mut domain_size,
            &mut kind,
        )
    };
    (ok != 0)
        .then(|| sid_text(sid.as_mut_ptr().cast()))
        .flatten()
}

fn open_token(pid: u32, access: u32) -> std::io::Result<OwnedHandle> {
    // SAFETY: plain values; the handle is owned below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: a new handle that nothing else owns.
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let mut token = std::ptr::null_mut();
    // SAFETY: the process handle is open.
    if unsafe { OpenProcessToken(process.as_raw_handle(), access, &mut token) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: as above.
    Ok(unsafe { OwnedHandle::from_raw_handle(token) })
}

/// A short, stable number for a user, to count connections by user.
fn user_key(sid: &str) -> u32 {
    let mut hasher = DefaultHasher::new();
    sid.hash(&mut hasher);
    hasher.finish() as u32
}

/// The user of this process.
fn own_user() -> Option<String> {
    let mut token = std::ptr::null_mut();
    // SAFETY: the pseudo handle of this process needs no closing.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    // SAFETY: a new handle that nothing else owns.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    token_user(token.as_raw_handle())
}

/// Whether this process runs as SYSTEM or as an elevated administrator.
pub fn is_admin() -> bool {
    let mut token = std::ptr::null_mut();
    // SAFETY: as in `own_user`.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    // SAFETY: as above.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    admin_token(token.as_raw_handle())
}

fn admin_token(token: HANDLE) -> bool {
    const SYSTEM: &str = "S-1-5-18";
    const ADMINISTRATORS: &str = "S-1-5-32-544";
    token_user(token).as_deref() == Some(SYSTEM)
        || enabled_groups(token).iter().any(|g| g == ADMINISTRATORS)
}

/// Lets every signed-in user connect to a socket, which the daemon then checks itself, as the
/// permissions of the socket do on Linux. Its folder stays closed, so nobody else can put files
/// there.
pub fn open_socket(path: &Path) -> std::io::Result<()> {
    let descriptor = Descriptor::new(SOCKET_RIGHTS)?;
    let path = wide(path);
    let what = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
    // SAFETY: both point to valid data.
    let ok = unsafe { SetFileSecurityW(path.as_ptr(), what, descriptor.0) };
    if ok == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Creates a mutex that every administrator may use too, or opens it if another program was first.
pub fn shared_mutex(name: &str) -> Result<OwnedHandle, TransportError> {
    let descriptor = Descriptor::new(MUTEX_RIGHTS).map_err(|_| last_transport_error())?;
    let rights = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    let name = wide(name);
    // SAFETY: the name ends with 0, and the descriptor lives until the end of the function.
    let mutex = unsafe { CreateMutexW(&rights, 0, name.as_ptr()) };
    if mutex.is_null() {
        return Err(last_transport_error());
    }
    // SAFETY: a new handle that nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(mutex) })
}

/// Rights written as text (SDDL).
struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    fn new(rights: &str) -> std::io::Result<Self> {
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        let rights = wide(rights);
        // SAFETY: a string with a final 0; the descriptor is freed by `drop`.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                rights.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self(descriptor))
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: allocated by the conversion in `new`.
        unsafe { LocalFree(self.0) };
    }
}

/// The user behind a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Peer {
    pub pid: u32,
    /// Stands for the user's SID.
    pub user: u32,
    /// SYSTEM, an elevated administrator, or the user that runs the daemon.
    pub owner: bool,
    /// An owner, or a member of [`GROUP`].
    pub allowed: bool,
}

impl Peer {
    pub fn of_process(pid: u32) -> std::io::Result<Self> {
        let token = open_token(pid, TOKEN_QUERY)?;
        let token = token.as_raw_handle();
        let sid = token_user(token).ok_or_else(std::io::Error::last_os_error)?;
        let owner = admin_token(token) || own_user().as_deref() == Some(&sid);
        let member = group_sid(GROUP).is_some_and(|group| enabled_groups(token).contains(&group));
        Ok(Self {
            pid,
            user: user_key(&sid),
            owner,
            allowed: owner || member,
        })
    }

    /// Runs `work` on a thread of its own with the rights of this user, as `setfsuid` does on
    /// Linux. Fails if the process is gone or now belongs to someone else.
    pub fn run_as<T: Send>(self, work: impl FnOnce() -> T + Send) -> Result<T, String> {
        let token = open_token(self.pid, TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_IMPERSONATE)
            .map_err(|_| "the user's program is gone".to_string())?;
        let sid = token_user(token.as_raw_handle());
        if sid.as_deref().map(user_key) != Some(self.user) {
            return Err("the user's program is gone".into());
        }
        let mut copy = std::ptr::null_mut();
        // SAFETY: the token is open and was opened with TOKEN_DUPLICATE.
        let ok = unsafe {
            DuplicateTokenEx(
                token.as_raw_handle(),
                TOKEN_QUERY | TOKEN_IMPERSONATE,
                std::ptr::null(),
                SecurityImpersonation,
                TokenImpersonation,
                &mut copy,
            )
        };
        if ok == 0 {
            return Err(format!(
                "the rights of the user cannot be taken ({})",
                last_error()
            ));
        }
        // SAFETY: a new handle that nothing else owns.
        let copy = unsafe { OwnedHandle::from_raw_handle(copy) };
        let raw = copy.as_raw_handle() as usize;
        // The thread ends right after, and its impersonation with it.
        std::thread::scope(|s| {
            s.spawn(move || {
                // SAFETY: an impersonation token for this thread only.
                if unsafe { SetThreadToken(std::ptr::null(), raw as HANDLE) } == 0 {
                    return Err("the rights of the user cannot be taken".to_string());
                }
                Ok(work())
            })
            .join()
            .unwrap_or_else(|_| Err("the work failed".into()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_a_peer_of_itself() {
        let peer = Peer::of_process(std::process::id()).unwrap();
        assert!(
            peer.owner,
            "the user that runs the daemon may do everything"
        );
        assert!(peer.allowed);
        assert_eq!(peer.run_as(|| 7), Ok(7));
    }

    #[test]
    fn a_mutex_can_be_shared() {
        shared_mutex(r"Local\glint-test").unwrap();
    }

    #[test]
    fn a_missing_process_is_an_error() {
        assert!(Peer::of_process(u32::MAX - 3).is_err());
    }

    #[test]
    fn a_file_of_a_user_is_not_protected() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, "").unwrap();
        // Created by a normal user, who owns it and may change it.
        if !is_admin() {
            assert_eq!(protected(&file), Ok(false));
        }
        assert!(protected(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn a_socket_is_open_to_users_but_not_theirs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("glint.sock");
        std::fs::write(&path, b"").unwrap();
        open_socket(&path).unwrap();
        assert_eq!(protected(&path), Ok(false), "users may write it");
    }

    #[test]
    fn system_files_are_protected() {
        let windows = std::env::var_os("SystemRoot").unwrap();
        let notepad = Path::new(&windows).join(r"System32\notepad.exe");
        assert_eq!(protected(&notepad), Ok(true));
    }

    #[test]
    fn keys_stand_for_users() {
        assert_eq!(user_key("S-1-5-18"), user_key("S-1-5-18"));
        assert_ne!(user_key("S-1-5-18"), user_key("S-1-5-19"));
    }
}
