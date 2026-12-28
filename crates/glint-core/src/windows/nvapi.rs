//! I2C on NVIDIA graphics cards through NVAPI, the interface of the NVIDIA driver.
//!
//! The documented `NvAPI_I2CRead` and `NvAPI_I2CWrite` reach monitors only. The lighting chips sit
//! on the card's own ports, which the `Ex` variants reach. Their IDs and the structure come from
//! NVIDIA's `nvapi.h` and `nvapi_interface.h`, and from OpenRGB's `i2c_smbus_nvapi.cpp`, which uses
//! them on many cards.
//!
//! A node is `nvapi/<PCI address>/<port>`, such as `nvapi/0000:01:00.0/1`. Port N is what the
//! Linux driver calls `NVIDIA i2c adapter N`, so data files are the same on both systems.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::Library;
use crate::bus::{DISPLAY_CLASS, Found, PciId};
use crate::error::TransportError;
use crate::transport::{I2cAddress, I2cBus, I2cIo};

type Result<T> = std::result::Result<T, TransportError>;

/// Ports that are listed for each card. Linux lists six adapters for an RTX 4090.
const PORTS: std::ops::RangeInclusive<u8> = 1..=6;
/// NVAPI_MAX_SIZEOF_I2C_DATA_BUFFER.
const MAX_MESSAGE: usize = 4096;
/// SMBus block.
const MAX_BLOCK: usize = 32;
const MAX_GPUS: usize = 64;

mod id {
    pub const INITIALIZE: u32 = 0x0150_e828;
    pub const ENUM_PHYSICAL_GPUS: u32 = 0xe5ac_921f;
    pub const GET_PCI_IDENTIFIERS: u32 = 0x2ddf_b66e;
    pub const GET_BUS_ID: u32 = 0x1be0_b8e5;
    pub const GET_BUS_SLOT_ID: u32 = 0x2a0a_350f;
    pub const I2C_WRITE_EX: u32 = 0x283a_c65a;
    pub const I2C_READ_EX: u32 = 0x4d7b_0709;
}

/// NV_I2C_INFO_V3 of nvapi.h.
#[repr(C)]
struct I2cInfo {
    version: u32,
    display_mask: u32,
    is_ddc_port: u8,
    /// Shifted left by one.
    device_address: u8,
    register: *mut u8,
    register_size: u32,
    data: *mut u8,
    size: u32,
    /// NVAPI_I2C_SPEED_DEPRECATED.
    speed: u32,
    /// NVAPI_I2C_SPEED_DEFAULT.
    speed_khz: u32,
    port: u8,
    is_port_set: u32,
}

/// MAKE_NVAPI_VERSION(NV_I2C_INFO_V3, 3).
const I2C_INFO_VERSION: u32 = size_of::<I2cInfo>() as u32 | 3 << 16;

type Handle = *mut c_void;
type QueryInterface = unsafe extern "C" fn(u32) -> *const c_void;
type Initialize = unsafe extern "C" fn() -> i32;
type EnumPhysicalGpus = unsafe extern "C" fn(*mut Handle, *mut u32) -> i32;
type GetPciIdentifiers =
    unsafe extern "C" fn(Handle, *mut u32, *mut u32, *mut u32, *mut u32) -> i32;
type GetU32 = unsafe extern "C" fn(Handle, *mut u32) -> i32;
type I2cEx = unsafe extern "C" fn(Handle, *mut I2cInfo, *mut u32) -> i32;

struct Api {
    _library: Library,
    enum_gpus: EnumPhysicalGpus,
    pci_ids: GetPciIdentifiers,
    bus_id: GetU32,
    slot_id: GetU32,
    write: I2cEx,
    read: I2cEx,
}

// SAFETY: plain function pointers into a library that stays loaded.
unsafe impl Send for Api {}
// SAFETY: as above. NVAPI may be called from several threads.
unsafe impl Sync for Api {}

/// NVAPI, loaded and initialized once. `None` without an NVIDIA driver, which can come later.
fn api() -> Option<&'static Api> {
    static API: OnceLock<Api> = OnceLock::new();
    let load = || {
        let library = Library::system("nvapi64.dll")?;
        let query = library.symbol(c"nvapi_QueryInterface")?;
        // SAFETY: the exported query function has this signature.
        let query: QueryInterface = unsafe { std::mem::transmute(query) };
        let get = |id: u32| {
            // SAFETY: asks for a function by ID. A null pointer means it does not exist.
            let f = unsafe { query(id) };
            (!f.is_null()).then_some(f)
        };
        // SAFETY (each transmute): the ID names a function with exactly this signature.
        let initialize: Initialize = unsafe { std::mem::transmute(get(id::INITIALIZE)?) };
        // SAFETY: takes no arguments.
        if unsafe { initialize() } != 0 {
            tracing::debug!("NVAPI did not start");
            return None;
        }
        Some(Api {
            enum_gpus: unsafe {
                std::mem::transmute::<*const c_void, EnumPhysicalGpus>(get(id::ENUM_PHYSICAL_GPUS)?)
            },
            pci_ids: unsafe {
                std::mem::transmute::<*const c_void, GetPciIdentifiers>(get(
                    id::GET_PCI_IDENTIFIERS,
                )?)
            },
            bus_id: unsafe { std::mem::transmute::<*const c_void, GetU32>(get(id::GET_BUS_ID)?) },
            slot_id: unsafe {
                std::mem::transmute::<*const c_void, GetU32>(get(id::GET_BUS_SLOT_ID)?)
            },
            write: unsafe { std::mem::transmute::<*const c_void, I2cEx>(get(id::I2C_WRITE_EX)?) },
            read: unsafe { std::mem::transmute::<*const c_void, I2cEx>(get(id::I2C_READ_EX)?) },
            _library: library,
        })
    };
    match API.get() {
        Some(api) => Some(api),
        None => load().map(|api| API.get_or_init(|| api)),
    }
}

/// A card as NVAPI knows it.
struct Gpu {
    handle: Handle,
    pci: PciId,
    /// Such as `0000:01:00.0`.
    address: String,
}

fn gpus(api: &Api) -> Vec<Gpu> {
    let mut handles = [std::ptr::null_mut(); MAX_GPUS];
    let mut count = 0;
    // SAFETY: the array has room for the most cards NVAPI reports.
    if unsafe { (api.enum_gpus)(handles.as_mut_ptr(), &mut count) } != 0 {
        return Vec::new();
    }
    let count = (count as usize).min(MAX_GPUS);
    let mut gpus = Vec::new();
    for &handle in handles.get(..count).unwrap_or_default() {
        let (mut device, mut subsystem, mut revision, mut extended) = (0, 0, 0, 0);
        let (mut bus, mut slot) = (0, 0);
        // SAFETY: a handle from the enumeration, and pointers to local values.
        let ok = unsafe {
            (api.pci_ids)(
                handle,
                &mut device,
                &mut subsystem,
                &mut revision,
                &mut extended,
            ) == 0
                && (api.bus_id)(handle, &mut bus) == 0
                && (api.slot_id)(handle, &mut slot) == 0
        };
        if !ok {
            continue;
        }
        gpus.push(Gpu {
            handle,
            pci: PciId {
                vendor: device as u16,
                device: (device >> 16) as u16,
                subvendor: subsystem as u16,
                subdevice: (subsystem >> 16) as u16,
            },
            address: format!("0000:{bus:02x}:{slot:02x}.0"),
        });
    }
    gpus
}

pub(crate) fn node(address: &str, port: u8) -> PathBuf {
    PathBuf::from(format!("nvapi/{address}/{port}"))
}

/// PCI address and port of a node.
pub fn parse_node(node: &Path) -> Option<(String, u8)> {
    let text = node.to_str()?.strip_prefix("nvapi/")?;
    let (address, port) = text.rsplit_once('/')?;
    Some((address.to_owned(), port.parse().ok()?))
}

/// The ports of every NVIDIA card, named like the adapters on Linux. Sends nothing.
pub(crate) fn adapters() -> Vec<Found> {
    let Some(api) = api() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for gpu in gpus(api) {
        let location = gpu.address.trim_start_matches("0000:");
        let location = location.trim_start_matches('0');
        for port in PORTS {
            found.push(Found::GpuI2c {
                node: node(&gpu.address, port),
                adapter: format!("NVIDIA i2c adapter {port} at {location}"),
                pci: gpu.pci,
                class: DISPLAY_CLASS,
            });
        }
    }
    found
}

/// Opens one address on one port of a card.
pub fn open(node: &Path, address: I2cAddress) -> Result<Box<dyn I2cIo>> {
    if address.bus() != I2cBus::Gpu {
        return Err(TransportError::Denied);
    }
    let (pci, port) = parse_node(node).ok_or(TransportError::Gone)?;
    let api = api().ok_or(TransportError::Gone)?;
    let gpu = gpus(api).into_iter().find(|g| g.address == pci);
    let gpu = gpu.ok_or(TransportError::Gone)?;
    Ok(Box::new(Chip {
        api,
        gpu: gpu.handle,
        port,
        address: address.get(),
    }))
}

struct Chip {
    api: &'static Api,
    gpu: Handle,
    port: u8,
    address: u8,
}

// SAFETY: the handle is a value that NVAPI accepts from any thread.
unsafe impl Send for Chip {}

impl Chip {
    /// One transfer. `register` is sent first if given; `data` is written, or filled by a read.
    fn transfer(&mut self, read: bool, register: Option<u8>, data: &mut [u8]) -> Result<()> {
        if data.len() > MAX_MESSAGE {
            return Err(TransportError::Io(
                windows_sys::Win32::Foundation::ERROR_INVALID_PARAMETER as i32,
            ));
        }
        let mut register = register;
        let mut info = I2cInfo {
            version: I2C_INFO_VERSION,
            display_mask: 0,
            is_ddc_port: 0,
            device_address: self.address << 1,
            register: register
                .as_mut()
                .map_or(std::ptr::null_mut(), std::ptr::from_mut),
            register_size: u32::from(register.is_some()),
            data: data.as_mut_ptr(),
            size: data.len() as u32,
            speed: 0xffff,
            speed_khz: 0,
            port: self.port,
            is_port_set: 1,
        };
        let mut unknown = 0;
        let function = if read { self.api.read } else { self.api.write };
        // SAFETY: the structure points to `register` and `data`, which outlive the call, and says
        // how long they are.
        let status = unsafe { function(self.gpu, &mut info, &mut unknown) };
        match status {
            0 => Ok(()),
            // NVAPI_NVIDIA_DEVICE_NOT_FOUND, NVAPI_EXPECTED_PHYSICAL_GPU_HANDLE: the card went away.
            -6 | -101 => Err(TransportError::Gone),
            other => Err(TransportError::Io(other)),
        }
    }
}

impl I2cIo for Chip {
    fn read_byte(&mut self, register: u8) -> Result<u8> {
        let mut value = [0];
        self.transfer(true, Some(register), &mut value)?;
        Ok(value[0])
    }

    fn write_byte(&mut self, register: u8, value: u8) -> Result<()> {
        self.transfer(false, Some(register), &mut [value])
    }

    fn write_block(&mut self, register: u8, data: &[u8]) -> Result<()> {
        if data.len() > MAX_BLOCK {
            return Err(TransportError::Io(
                windows_sys::Win32::Foundation::ERROR_INVALID_PARAMETER as i32,
            ));
        }
        // The length goes over the wire too, as in an SMBus block write.
        let mut block = Vec::with_capacity(data.len() + 1);
        block.push(data.len() as u8);
        block.extend_from_slice(data);
        self.transfer(false, Some(register), &mut block)
    }

    fn write(&mut self, data: &[u8]) -> Result<()> {
        self.transfer(false, None, &mut data.to_vec())
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<()> {
        self.transfer(true, None, buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_structure_has_the_size_of_nvapi_h() {
        assert_eq!(size_of::<I2cInfo>(), 64);
        assert_eq!(I2C_INFO_VERSION, 0x0003_0040);
    }

    #[test]
    fn nodes_name_card_and_port() {
        let node = node("0000:01:00.0", 1);
        assert_eq!(node, Path::new("nvapi/0000:01:00.0/1"));
        assert_eq!(parse_node(&node), Some(("0000:01:00.0".into(), 1)));
        assert_eq!(parse_node(Path::new("pawnio/smbus")), None);
    }

    #[test]
    fn only_graphics_card_addresses_open() {
        let memory = I2cAddress::new(I2cBus::Smbus, 0x18).unwrap();
        let node = node("0000:01:00.0", 1);
        assert_eq!(open(&node, memory).err(), Some(TransportError::Denied));
    }
}
