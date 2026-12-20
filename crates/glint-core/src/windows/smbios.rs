//! Memory modules from the SMBIOS tables of the firmware, which Windows hands out as they are.
//! glint never reads an SPD over the bus itself; on Linux the kernel driver `spd5118` gives the
//! part number, here the firmware does.
//!
//! Each Memory Device (type 17) is one slot, empty or not, in the order of the slots. The SPD of
//! slot N answers at 0x50 + N, as on Linux.

use windows_sys::Win32::System::SystemInformation::GetSystemFirmwareTable;

/// `RSMB`, the provider of the raw SMBIOS data.
const RSMB: u32 = u32::from_be_bytes(*b"RSMB");
const MEMORY_DEVICE: u8 = 17;
const END: u8 = 127;
/// Memory type of DDR5. Only DDR5 modules have an SPD hub at 0x50 + slot.
const DDR5: u8 = 0x22;
/// SPD addresses run from 0x50 to 0x57.
const MAX_SLOTS: usize = 8;

/// A filled DDR5 slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    pub slot: u8,
    pub part: String,
    /// Such as `DIMMA1`, for people.
    pub locator: String,
}

/// The DDR5 modules of this computer. Empty if the firmware does not say.
pub fn memory() -> Vec<Module> {
    // SAFETY: a null buffer asks for the size.
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) };
    if size == 0 {
        return Vec::new();
    }
    let mut raw = vec![0u8; size as usize];
    // SAFETY: the buffer has the size the first call gave.
    let written = unsafe { GetSystemFirmwareTable(RSMB, 0, raw.as_mut_ptr().cast(), size) };
    raw.truncate(written as usize);
    // RawSMBIOSData: four bytes of version, the length, then the tables.
    let Some(length) = raw
        .get(4..8)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
    else {
        return Vec::new();
    };
    let tables = raw.get(8..).unwrap_or_default();
    parse(tables.get(..length as usize).unwrap_or(tables))
}

/// The DDR5 modules in a table area.
fn parse(mut tables: &[u8]) -> Vec<Module> {
    let mut modules = Vec::new();
    let mut slot = 0;
    while let [kind, length, ..] = *tables {
        let length = usize::from(length);
        let Some(formatted) = tables.get(..length).filter(|_| length >= 4) else {
            break;
        };
        // Strings follow, each ending with 0, and the area ends with two 0.
        let rest = tables.get(length..).unwrap_or_default();
        let end = rest
            .windows(2)
            .position(|w| w == [0, 0])
            .map_or(rest.len(), |p| p + 2);
        let strings: Vec<&[u8]> = rest
            .get(..end)
            .unwrap_or_default()
            .split(|&b| b == 0)
            .collect();
        let string = |offset: usize| {
            let index = usize::from(*formatted.get(offset)?);
            let text = strings.get(index.checked_sub(1)?)?;
            Some(String::from_utf8_lossy(text).trim().to_string())
        };
        if kind == MEMORY_DEVICE {
            let size = formatted
                .get(0x0c..0x0e)
                .and_then(|b| b.try_into().ok())
                .map(u16::from_le_bytes);
            let installed = size.is_some_and(|s| s != 0);
            let ddr5 = formatted.get(0x12) == Some(&DDR5);
            if installed && ddr5 && slot < MAX_SLOTS {
                modules.push(Module {
                    slot: slot as u8,
                    part: string(0x1a).unwrap_or_default(),
                    locator: string(0x10).unwrap_or_default(),
                });
            }
            slot += 1;
        }
        if kind == END {
            break;
        }
        tables = rest.get(end..).unwrap_or_default();
    }
    modules
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A type 17 table of SMBIOS 3.x, 0x28 bytes, with its strings.
    fn memory_device(size: u16, kind: u8, locator: &str, part: &str) -> Vec<u8> {
        let mut table = vec![0u8; 0x28];
        table[0] = MEMORY_DEVICE;
        table[1] = 0x28;
        table[0x0c..0x0e].copy_from_slice(&size.to_le_bytes());
        table[0x10] = 1; // device locator: string 1
        table[0x11] = 2; // bank locator: string 2
        table[0x12] = kind;
        // Part number: string 3. SMBIOS has no empty strings, a missing one is number 0.
        table[0x1a] = if part.is_empty() { 0 } else { 3 };
        for text in [locator, "BANK 0", part]
            .into_iter()
            .filter(|t| !t.is_empty())
        {
            table.extend_from_slice(text.as_bytes());
            table.push(0);
        }
        table.push(0);
        table
    }

    fn other(kind: u8) -> Vec<u8> {
        vec![kind, 4, 0, 0, 0, 0]
    }

    #[test]
    fn filled_ddr5_slots_are_found_in_slot_order() {
        let mut tables = other(0);
        tables.extend(memory_device(32768, DDR5, "DIMMA1", "CMT32GX5M2E6000C36  "));
        tables.extend(memory_device(0, DDR5, "DIMMA2", ""));
        tables.extend(memory_device(32768, DDR5, "DIMMB1", "CMT32GX5M2E6000C36"));
        tables.extend(other(END));
        let modules = parse(&tables);
        let parts: Vec<_> = modules
            .iter()
            .map(|m| (m.slot, m.part.as_str(), m.locator.as_str()))
            .collect();
        assert_eq!(
            parts,
            [
                (0, "CMT32GX5M2E6000C36", "DIMMA1"),
                (2, "CMT32GX5M2E6000C36", "DIMMB1")
            ]
        );
    }

    #[test]
    fn other_memory_has_no_spd_hub_to_light() {
        let ddr4 = 0x1a;
        assert_eq!(parse(&memory_device(16384, ddr4, "DIMM1", "CMT16GX4")), []);
    }

    #[test]
    fn broken_tables_end_the_list() {
        assert_eq!(parse(&[]), []);
        assert_eq!(parse(&[MEMORY_DEVICE, 2]), []);
        let mut cut = memory_device(32768, DDR5, "A", "B");
        cut.truncate(10);
        assert_eq!(parse(&cut), []);
    }

    #[test]
    fn this_computer_can_be_read() {
        // Whatever it holds, reading it must not fail.
        let _ = memory();
    }
}
