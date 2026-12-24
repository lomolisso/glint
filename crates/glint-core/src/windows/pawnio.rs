//! The memory bus and processor temperatures through PawnIO, a signed driver that runs small
//! verified modules (<https://pawnio.eu>). Windows gives programs no SMBus and no MSRs of its own.
//!
//! - `SmbusI801.bin`: SMBus transfers on Intel chipsets, as `ioctl_smbus_xfer` in its source
//!   `SmbusI801.p`. Every transfer holds the mutex `Global\Access_SMBUS.HTP.Method`, which other
//!   programs for the bus take too, so no two of them talk at once.
//! - `IntelMSR.bin`: reads the temperature registers of Intel processors.
//!
//! The modules lie in `pawnio\` next to the programs, where the installer puts them. PawnIO itself
//! is installed on its own (`winget install namazso.PawnIO`).

use std::ffi::{CStr, c_void};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use windows_sys::Win32::Foundation::{ERROR_NOT_SUPPORTED, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

use super::{Library, last_transport_error, wide};
use crate::error::TransportError;
use crate::transport::{I2cAddress, I2cBus, I2cIo};

/// The node of the memory bus.
pub const SMBUS_NODE: &str = "pawnio/smbus";
const SMBUS_MUTEX: &str = r"Global\Access_SMBUS.HTP.Method";
/// Longer than any transfer, short enough that a stuck program does not hang a device thread.
const MUTEX_TIME: Duration = Duration::from_secs(1);

const READ: u64 = 1;
const WRITE: u64 = 0;
const BYTE_DATA: u64 = 2;
const BLOCK_DATA: u64 = 5;
const MAX_BLOCK: usize = 32;

const MSR_TEMPERATURE_TARGET: u64 = 0x1a2;
const MSR_PACKAGE_THERM_STATUS: u64 = 0x1b1;

type Handle = *mut c_void;
type Open = unsafe extern "system" fn(*mut Handle) -> i32;
type Load = unsafe extern "system" fn(Handle, *const u8, usize) -> i32;
type Execute = unsafe extern "system" fn(
    Handle,
    *const u8,
    *const u64,
    usize,
    *mut u64,
    usize,
    *mut usize,
) -> i32;
type Close = unsafe extern "system" fn(Handle) -> i32;

struct Api {
    _library: Library,
    open: Open,
    load: Load,
    execute: Execute,
    close: Close,
}

// SAFETY: function pointers into a library that stays loaded.
unsafe impl Send for Api {}
// SAFETY: as above.
unsafe impl Sync for Api {}

/// Where PawnIO installs its library.
fn library_path() -> PathBuf {
    let programs =
        std::env::var_os("ProgramFiles").map_or_else(|| r"C:\Program Files".into(), PathBuf::from);
    programs.join(r"PawnIO\PawnIOLib.dll")
}

fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    let api = API.get_or_init(|| {
        let library = Library::at(&library_path())?;
        let get = |name: &CStr| library.symbol(name);
        // SAFETY (each transmute): PawnIOLib.h declares these functions with these signatures.
        Some(Api {
            open: unsafe { std::mem::transmute::<*const c_void, Open>(get(c"pawnio_open")?) },
            load: unsafe { std::mem::transmute::<*const c_void, Load>(get(c"pawnio_load")?) },
            execute: unsafe {
                std::mem::transmute::<*const c_void, Execute>(get(c"pawnio_execute")?)
            },
            close: unsafe { std::mem::transmute::<*const c_void, Close>(get(c"pawnio_close")?) },
            _library: library,
        })
    });
    api.as_ref()
        .ok_or_else(|| "PawnIO is not installed: winget install namazso.PawnIO".into())
}

/// Where the installer puts the modules: `pawnio\` next to the program.
fn module_path(name: &str) -> Result<PathBuf, String> {
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = program.parent().ok_or("no program folder")?;
    Ok(dir.join("pawnio").join(name))
}

/// A loaded module. Closed when dropped.
struct Module {
    api: &'static Api,
    handle: Handle,
}

// SAFETY: PawnIO handles may be used from any thread; each module is used under a mutex here.
unsafe impl Send for Module {}
// SAFETY: as above.
unsafe impl Sync for Module {}

impl Module {
    fn load(name: &str) -> Result<Self, String> {
        let api = api()?;
        let path = module_path(name)?;
        let blob = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut handle = std::ptr::null_mut();
        // SAFETY: `handle` receives the new handle.
        let status = unsafe { (api.open)(&mut handle) };
        if status != 0 {
            return Err(format!(
                "PawnIO cannot be opened ({status:#x}); glintd needs to run as a service"
            ));
        }
        let module = Self { api, handle };
        // SAFETY: the blob outlives the call, which copies it.
        let status = unsafe { (api.load)(handle, blob.as_ptr(), blob.len()) };
        if status != 0 {
            let reason = if status == hresult(ERROR_NOT_SUPPORTED) {
                "not for this computer".to_string()
            } else {
                format!("error {status:#x}")
            };
            return Err(format!("PawnIO module {name}: {reason}"));
        }
        Ok(module)
    }

    /// Runs one function of the module. The name must end with 0.
    fn execute(&self, name: &CStr, input: &[u64], output: &mut [u64]) -> Result<usize, i32> {
        let mut returned = 0;
        // SAFETY: both buffers outlive the call and their lengths are given in cells.
        let status = unsafe {
            (self.api.execute)(
                self.handle,
                name.as_ptr().cast(),
                input.as_ptr(),
                input.len(),
                output.as_mut_ptr(),
                output.len(),
                &mut returned,
            )
        };
        if status == 0 {
            Ok(returned)
        } else {
            Err(status)
        }
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: the handle came from pawnio_open and is closed once.
        unsafe { (self.api.close)(self.handle) };
    }
}

/// HRESULT_FROM_WIN32.
fn hresult(code: u32) -> i32 {
    (code & 0xffff | 0x8007_0000) as i32
}

// --- SMBus -----------------------------------------------------------------------------------

/// The SMBus module, shared by all memory modules on the bus.
fn smbus() -> Result<Arc<Module>, String> {
    static SMBUS: Mutex<Option<Arc<Module>>> = Mutex::new(None);
    let mut shared = SMBUS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(module) = &*shared {
        return Ok(module.clone());
    }
    let module = Arc::new(Module::load("SmbusI801.bin")?);
    *shared = Some(module.clone());
    Ok(module)
}

/// Whether the memory bus can be reached, for discovery. Loads nothing.
pub fn smbus_installed() -> bool {
    library_path().exists() && module_path("SmbusI801.bin").is_ok_and(|p| p.exists())
}

/// Opens one address on the memory bus.
pub fn open_smbus(node: &Path, address: I2cAddress) -> Result<Box<dyn I2cIo>, TransportError> {
    if address.bus() != I2cBus::Smbus || node != Path::new(SMBUS_NODE) {
        return Err(TransportError::Denied);
    }
    let module = smbus().map_err(|e| {
        tracing::warn!("memory bus: {e}");
        TransportError::Gone
    })?;
    let name = wide(SMBUS_MUTEX);
    // SAFETY: the name ends with 0. Opens the mutex, or creates it if no program has.
    let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if mutex.is_null() {
        return Err(last_transport_error());
    }
    // SAFETY: a new handle that nothing else owns.
    let mutex = unsafe { OwnedHandle::from_raw_handle(mutex) };
    Ok(Box::new(Smbus {
        module,
        mutex,
        address: address.get().into(),
    }))
}

struct Smbus {
    module: Arc<Module>,
    mutex: OwnedHandle,
    address: u64,
}

impl Smbus {
    /// One transfer while holding the bus.
    fn transfer(&mut self, input: &[u64], output: &mut [u64]) -> Result<(), TransportError> {
        let millis = MUTEX_TIME.as_millis() as u32;
        // SAFETY: the mutex is open.
        let wait = unsafe { WaitForSingleObject(self.mutex.as_raw_handle(), millis) };
        // An abandoned mutex is ours now; the program that held it is gone.
        if wait != WAIT_OBJECT_0 && wait != WAIT_ABANDONED {
            return Err(TransportError::Busy);
        }
        let result = self.module.execute(c"ioctl_smbus_xfer", input, output);
        // SAFETY: this thread holds the mutex.
        unsafe { ReleaseMutex(self.mutex.as_raw_handle()) };
        result.map(drop).map_err(TransportError::Io)
    }
}

/// Bytes into cells of 8 bytes, lowest first, as `unpack_bytes_le` reads them.
fn pack(bytes: &[u8]) -> [u64; 5] {
    let mut cells = [0; 5];
    for (i, byte) in bytes.iter().take(40).enumerate() {
        if let Some(cell) = cells.get_mut(i / 8) {
            *cell |= u64::from(*byte) << (8 * (i % 8));
        }
    }
    cells
}

impl I2cIo for Smbus {
    fn read_byte(&mut self, register: u8) -> Result<u8, TransportError> {
        let mut out = [0];
        self.transfer(&[self.address, READ, register.into(), BYTE_DATA], &mut out)?;
        Ok(out[0] as u8)
    }

    fn write_byte(&mut self, register: u8, value: u8) -> Result<(), TransportError> {
        let input = [
            self.address,
            WRITE,
            register.into(),
            BYTE_DATA,
            value.into(),
        ];
        self.transfer(&input, &mut [])
    }

    fn write_block(&mut self, register: u8, data: &[u8]) -> Result<(), TransportError> {
        if data.is_empty() || data.len() > MAX_BLOCK {
            return Err(TransportError::Io(hresult(ERROR_NOT_SUPPORTED)));
        }
        let mut block = vec![data.len() as u8];
        block.extend_from_slice(data);
        let mut input = vec![self.address, WRITE, register.into(), BLOCK_DATA];
        input.extend(pack(&block));
        self.transfer(&input, &mut [])
    }

    /// The SMBus controller has no plain I2C messages.
    fn write(&mut self, _: &[u8]) -> Result<(), TransportError> {
        Err(TransportError::Io(hresult(ERROR_NOT_SUPPORTED)))
    }

    fn read(&mut self, _: &mut [u8]) -> Result<(), TransportError> {
        Err(TransportError::Io(hresult(ERROR_NOT_SUPPORTED)))
    }
}

// --- Processor temperature -------------------------------------------------------------------

/// The package temperature of an Intel processor, what `coretemp` calls `Package id 0`, in °C.
pub fn package_temperature() -> Result<f64, String> {
    static MSR: Mutex<Option<Module>> = Mutex::new(None);
    let mut module = MSR.lock().unwrap_or_else(|e| e.into_inner());
    if module.is_none() {
        *module = Some(Module::load("IntelMSR.bin")?);
    }
    let Some(msr) = &*module else {
        return Err("no module".into());
    };
    let read = |register: u64| {
        let mut out = [0];
        msr.execute(c"ioctl_read_msr", &[register], &mut out)
            .map(|_| out[0])
    };
    let values =
        read(MSR_TEMPERATURE_TARGET).and_then(|t| Ok((t, read(MSR_PACKAGE_THERM_STATUS)?)));
    match values {
        Ok((target, status)) => temperature(target, status),
        Err(status) => {
            // Load it again next time.
            *module = None;
            Err(format!("reading the processor failed ({status:#x})"))
        }
    }
}

/// Temperatures count down from the highest one the processor allows (TjMax). Unlike the register
/// of each core, the package register has no "reading valid" bit, and Linux's `coretemp` reads it
/// without one. A reading of 0 below TjMax counts as TjMax, which only means more cooling.
fn temperature(target: u64, status: u64) -> Result<f64, String> {
    let tj_max = (target >> 16) & 0xff;
    let below = (status >> 16) & 0x7f;
    if tj_max == 0 {
        return Err("the processor reports no TjMax".into());
    }
    Ok(tj_max.saturating_sub(below) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_are_packed_lowest_byte_first() {
        let cells = pack(&[3, 0xaa, 0xbb, 0xcc]);
        assert_eq!(cells[0], 0xccbb_aa03);
        let long: Vec<u8> = (1..=33).collect();
        let cells = pack(&long);
        assert_eq!(cells[0] & 0xff, 1);
        assert_eq!(cells[4] & 0xff, 33, "the 33rd byte starts the fifth cell");
    }

    #[test]
    fn the_package_temperature_counts_down_from_tj_max() {
        // TjMax 100, 42 below it. Bit 31 is reserved and ignored, as are the status bits below 16.
        let target = 100 << 16;
        assert_eq!(temperature(target, 42 << 16), Ok(58.0));
        assert_eq!(temperature(target, 1 << 31 | 42 << 16 | 0x3), Ok(58.0));
        assert_eq!(temperature(target, 0), Ok(100.0), "unknown is hot");
        assert!(temperature(0, 42 << 16).is_err());
    }

    #[test]
    fn only_the_memory_bus_opens() {
        let gpu = I2cAddress::new(I2cBus::Gpu, 0x71).unwrap();
        let memory = I2cAddress::new(I2cBus::Smbus, 0x18).unwrap();
        let open = |node: &str, address| open_smbus(Path::new(node), address).err();
        assert_eq!(open(SMBUS_NODE, gpu), Some(TransportError::Denied));
        assert_eq!(
            open("nvapi/0000:01:00.0/1", memory),
            Some(TransportError::Denied)
        );
    }

    #[test]
    fn hresults_are_made_like_windows() {
        assert_eq!(hresult(ERROR_NOT_SUPPORTED) as u32, 0x8007_0032);
    }
}
