//! Lists devices on Windows. Opens no device for reading or writing and sends nothing: everything
//! comes from what Windows learned when the devices came, as on Linux from sysfs.
//!
//! - HID devices from SetupAPI and the HID class driver.
//! - Graphics card adapters from NVAPI, see [`crate::windows::nvapi`].
//! - Memory modules from the firmware's SMBIOS tables, see [`crate::windows::smbios`].
#![allow(unsafe_code)]

use std::io;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_PropertyW, CM_Get_Device_IDW, CM_Get_Parent, CR_SUCCESS, DIGCF_DEVICEINTERFACE,
    DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA,
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInterfaceDetailW,
};
use windows_sys::Win32::Devices::HumanInterfaceDevice::HidD_GetHidGuid;
use windows_sys::Win32::Devices::Properties::{DEVPKEY_Device_BusReportedDeviceDesc, DEVPROPTYPE};
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::core::GUID;

use super::windows::{from_wide, hid, nvapi, pawnio, smbios};
use crate::bus::Found;

/// SPD address of slot 0.
const SPD_BASE: u8 = 0x50;

/// Where udev keeps its device data on Linux. No meaning here, it keeps the signatures the same.
pub const UDEV: &str = "";

/// Lists HID devices, graphics card adapters and memory modules. The arguments are the sysfs root
/// and the udev data on Linux and have no meaning here.
pub fn discover(_: &Path, _: &Path) -> io::Result<Vec<Found>> {
    let mut found = hid_devices()?;
    found.extend(nvapi::adapters());
    found.extend(memory());
    Ok(found)
}

fn memory() -> Vec<Found> {
    let modules = smbios::memory();
    if !modules.is_empty() && !pawnio::smbus_installed() {
        tracing::warn!("memory lights need PawnIO and its modules: run the installer of glint");
    }
    modules
        .into_iter()
        .map(|module| Found::Memory {
            node: pawnio::SMBUS_NODE.into(),
            spd_address: SPD_BASE + module.slot,
            part: module.part,
        })
        .collect()
}

/// The interface number of a USB device path, as in `\\?\hid#vid_1b1c&pid_0c32&mi_00#...`. A USB
/// device with one interface has no `mi_`, and that interface is 0. Other buses have none.
fn interface(path: &str) -> Option<u8> {
    let path = path.to_ascii_lowercase();
    let (id, _) = path.strip_prefix(r"\\?\hid#")?.split_once('#')?;
    if !id.starts_with("vid_") {
        return None;
    }
    match id.split_once("&mi_") {
        Some((_, rest)) => u8::from_str_radix(rest.get(..2)?, 16).ok(),
        None => Some(0),
    }
}

/// Instance ID of a device node, such as `USB\VID_1B1C&PID_0C32\206F37A34242`.
fn instance_id(node: u32) -> Option<String> {
    let mut buf = [0u16; 512];
    // SAFETY: the buffer length is given in characters.
    let status = unsafe { CM_Get_Device_IDW(node, buf.as_mut_ptr(), buf.len() as u32, 0) };
    (status == CR_SUCCESS).then(|| from_wide(&buf))
}

fn parent(node: u32) -> Option<u32> {
    let mut parent = 0;
    // SAFETY: plain values.
    let status = unsafe { CM_Get_Parent(&mut parent, node, 0) };
    (status == CR_SUCCESS).then_some(parent)
}

/// The product string the device reported when it came, kept by Windows.
fn product(node: u32) -> Option<String> {
    let mut buf = [0u16; 256];
    let mut size = (buf.len() * 2) as u32;
    let mut kind: DEVPROPTYPE = 0;
    // SAFETY: the buffer size is given in bytes.
    let status = unsafe {
        CM_Get_DevNode_PropertyW(
            node,
            &DEVPKEY_Device_BusReportedDeviceDesc,
            &mut kind,
            buf.as_mut_ptr().cast(),
            &mut size,
            0,
        )
    };
    (status == CR_SUCCESS)
        .then(|| from_wide(&buf))
        .filter(|s| !s.is_empty())
}

/// Name and unique ID from the device nodes above a HID node: the product string, and the serial
/// number of the USB device, or its instance ID if it has none.
fn identity(node: u32) -> (String, String) {
    let mut name = None;
    let mut unique = None;
    let mut current = Some(node);
    // A few levels: HID, USB interface, USB device.
    for _ in 0..4 {
        let Some(node) = current else { break };
        name = name.or_else(|| product(node));
        if let Some(id) = instance_id(node) {
            let upper = id.to_ascii_uppercase();
            if upper.starts_with(r"USB\VID_") && !upper.contains("&MI_") {
                let serial = id.rsplit('\\').next().unwrap_or_default();
                // Windows makes up an ID with `&` for a device without a serial number.
                unique = Some(if serial.contains('&') {
                    id.clone()
                } else {
                    serial.to_string()
                });
                break;
            }
        }
        current = parent(node);
    }
    (name.unwrap_or_default(), unique.unwrap_or_default())
}

/// All present HID devices, in a stable order.
fn hid_devices() -> io::Result<Vec<Found>> {
    // SAFETY: an all-zero GUID is filled in.
    let mut guid: GUID = unsafe { std::mem::zeroed() };
    // SAFETY: writes the GUID.
    unsafe { HidD_GetHidGuid(&mut guid) };
    // SAFETY: the GUID is valid; the list is destroyed below.
    let set = unsafe {
        SetupDiGetClassDevsW(
            &guid,
            std::ptr::null(),
            std::ptr::null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    };
    if set == INVALID_HANDLE_VALUE as isize {
        return Err(io::Error::last_os_error());
    }
    let mut found = Vec::new();
    for index in 0.. {
        let mut interface_data = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            // SAFETY: plain numbers.
            ..unsafe { std::mem::zeroed() }
        };
        // SAFETY: the list is valid and the structure has its size.
        if unsafe {
            SetupDiEnumDeviceInterfaces(set, std::ptr::null(), &guid, index, &mut interface_data)
        } == 0
        {
            break;
        }
        let Some((path, node)) = detail(set, &interface_data) else {
            continue;
        };
        if let Some(device) = describe(&path, node) {
            found.push(device);
        } else {
            // Also happens when a device is unplugged right now.
            tracing::debug!("skipped {path}: incomplete");
        }
    }
    // SAFETY: destroyed once.
    unsafe { SetupDiDestroyDeviceInfoList(set) };
    found.sort_by_key(sort_key);
    Ok(found)
}

fn sort_key(found: &Found) -> (u16, u16, Option<u8>, String, PathBuf) {
    match found {
        Found::Hid {
            vendor,
            product,
            interface,
            unique,
            node,
            ..
        } => (*vendor, *product, *interface, unique.clone(), node.clone()),
        other => (0, 0, None, String::new(), other.node().into()),
    }
}

/// The device path and node of an interface.
fn detail(
    set: windows_sys::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
    interface_data: &SP_DEVICE_INTERFACE_DATA,
) -> Option<(String, u32)> {
    let mut size = 0;
    // SAFETY: asks for the size only.
    unsafe {
        SetupDiGetDeviceInterfaceDetailW(
            set,
            interface_data,
            std::ptr::null_mut(),
            0,
            &mut size,
            std::ptr::null_mut(),
        )
    };
    if size == 0 {
        return None;
    }
    // u64, so the structure is aligned.
    let mut buf = vec![0u64; (size as usize).div_ceil(8)];
    let detail = buf.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
    // SAFETY: the buffer is large enough; cbSize is the size of the fixed part.
    unsafe { (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32 };
    let mut info = SP_DEVINFO_DATA {
        cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
        // SAFETY: plain numbers.
        ..unsafe { std::mem::zeroed() }
    };
    // SAFETY: the buffer has `size` bytes.
    let ok = unsafe {
        SetupDiGetDeviceInterfaceDetailW(set, interface_data, detail, size, &mut size, &mut info)
    };
    if ok == 0 {
        return None;
    }
    // SAFETY: DevicePath is a string with a final 0 inside the buffer.
    let path = unsafe {
        let start = std::ptr::addr_of!((*detail).DevicePath).cast::<u16>();
        let room = (buf.len() * 8 - 4) / 2;
        from_wide(std::slice::from_raw_parts(start, room))
    };
    Some((path, info.DevInst))
}

fn describe(path: &str, node: u32) -> Option<Found> {
    let handle = hid::query(Path::new(path)).ok()?;
    let (vendor, product) = hid::attributes(&handle)?;
    let caps = hid::caps(&handle)?;
    let (name, unique) = identity(node);
    Some(Found::Hid {
        node: path.into(),
        vendor,
        product,
        interface: interface(path),
        usage_page: caps.usage_page,
        usage: caps.usage,
        name,
        unique,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interfaces_come_from_the_path() {
        let path = |id: &str| {
            format!(r"\\?\hid#{id}#8&37ccb301&0&0000#{{4d1e55b2-f16f-11cf-88cb-001111000030}}")
        };
        assert_eq!(interface(&path("vid_1b1c&pid_0c32&mi_00")), Some(0));
        assert_eq!(interface(&path("VID_1B1C&PID_0C2A&MI_01")), Some(1));
        assert_eq!(
            interface(&path("vid_1b1c&pid_0c33")),
            Some(0),
            "one interface"
        );
        assert_eq!(interface(&path("vid_046d&pid_c52b&mi_02&col01")), Some(2));
        let bluetooth =
            r"\\?\hid#{00001124-0000-1000-8000-00805f9b34fb}_vid&0002046d_pid&b031#9&1#{4d1e55b2}";
        assert_eq!(interface(bluetooth), None);
    }

    #[test]
    fn this_computer_can_be_listed() {
        let found = discover(Path::new("/sys"), UDEV.as_ref()).unwrap();
        for device in &found {
            if let Found::Hid { node, .. } = device {
                assert!(node.to_str().unwrap().starts_with(r"\\?\"));
            }
        }
    }
}
