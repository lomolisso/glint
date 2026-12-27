//! Lists devices from sysfs. Opens no device node and sends nothing.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Once;

use crate::bus::{DISPLAY_CLASS, Found, PciId};

/// Where the SPD of a DDR5 module holds its part number: 0x209 to 0x21A.
const PART_OFFSET: u64 = 0x209;
const PART_LENGTH: usize = 18;

/// Where udev keeps what it knows about devices.
pub const UDEV: &str = "/run/udev/data";

/// Reads `<sysfs>/class/hidraw`, `<sysfs>/class/i2c-dev` and the `spd5118` eeprom files.
/// `sysfs` is `/sys` and `udev` is [`UDEV`], or copies of them in tests.
pub fn discover(sysfs: &Path, udev: &Path) -> io::Result<Vec<Found>> {
    let mut found = Vec::new();
    for dir in entries(&sysfs.join("class/hidraw"))? {
        let device = hid(&dir);
        if device.is_none() {
            // Also happens when a device is unplugged right now.
            tracing::debug!("skipped {}: incomplete", dir.display());
        }
        found.extend(device);
    }
    let adapters = entries(&sysfs.join("class/i2c-dev"))?;
    if adapters.is_empty() {
        tracing::warn!("no I2C adapters found, the kernel module i2c-dev may be missing");
    }
    for dir in adapters {
        found.extend(gpu_adapter(&dir));
        found.extend(memory(&dir, udev));
    }
    Ok(found)
}

/// The entries of a directory in natural order, so `hidraw2` comes before `hidraw10`.
/// Empty if there is no such directory.
fn entries(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let list = match fs::read_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        list => list?,
    };
    let mut paths = list
        .map(|entry| entry.map(|e| e.path()))
        .collect::<io::Result<Vec<_>>>()?;
    paths.sort_by_cached_key(|path| (path.as_os_str().len(), path.clone()));
    Ok(paths)
}

/// The device node of an entry in `/sys/class`.
fn node(dir: &Path) -> Option<PathBuf> {
    Some(Path::new("/dev").join(dir.file_name()?))
}

fn text(path: impl AsRef<Path>) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).trim().into())
}

fn hex(digits: &str) -> Option<u32> {
    u32::from_str_radix(digits.trim_start_matches("0x"), 16).ok()
}

fn hid(dir: &Path) -> Option<Found> {
    let device = dir.join("device");
    let uevent = text(device.join("uevent"))?;
    let value = |key: &str| {
        let mut pairs = uevent.lines().filter_map(|line| line.split_once('='));
        pairs.find(|(k, _)| *k == key).map(|(_, v)| v.trim())
    };
    // Bus, vendor and product, as in 0003:00001B1C:00000C32.
    let mut id = value("HID_ID")?.split(':').skip(1).map(hex);
    let mut id = || u16::try_from(id.next()??).ok();
    let (vendor, product) = (id()?, id()?);
    // As in usb-0000:00:14.0-10.3/input0. The end is the interface.
    let usb_path = || value("HID_PHYS")?.split("/input").next();
    let serial = value("HID_UNIQ").filter(|serial| !serial.is_empty());
    Some(Found::Hid {
        node: node(dir)?,
        vendor,
        product,
        // The parent of a USB HID device is its interface. Other buses have none.
        interface: text(device.join("../bInterfaceNumber"))
            .and_then(|number| u8::try_from(hex(&number)?).ok()),
        usages: usages(&fs::read(device.join("report_descriptor")).ok()?),
        name: value("HID_NAME").unwrap_or_default().into(),
        unique: serial.or_else(usb_path).unwrap_or_default().into(),
    })
}

/// Usage page and usage of every top-level collection in a report descriptor.
fn usages(descriptor: &[u8]) -> Vec<(u16, u16)> {
    let mut found = Vec::new();
    let (mut page, mut usage, mut depth) = (0, None, 0u32);
    let mut rest = descriptor;
    while let Some((&prefix, tail)) = rest.split_first() {
        // The two lowest bits are the size of the data, the others say what it is.
        let size = [0, 1, 2, 4].get(usize::from(prefix & 3)).copied();
        let Some((data, tail)) = tail.split_at_checked(size.unwrap_or(0)) else {
            break;
        };
        let value = data.iter().rev().fold(0, |v, b| v << 8 | u32::from(*b));
        let low = (value & 0xffff) as u16;
        match prefix & 0xfc {
            0x04 => page = low,
            // A usage of four bytes brings its own page.
            0x08 if data.len() == 4 => usage = usage.or(Some(((value >> 16) as u16, low))),
            0x08 => usage = usage.or(Some((page, low))),
            0xa0 => {
                if depth == 0 {
                    found.push(usage.unwrap_or((page, 0)));
                }
                depth += 1;
            }
            0xc0 => depth = depth.saturating_sub(1),
            _ => {}
        }
        // A usage only counts up to the next main item.
        if prefix & 0x0c == 0 {
            usage = None;
        }
        rest = tail;
    }
    found
}

/// An adapter whose parent is a graphics card.
fn gpu_adapter(dir: &Path) -> Option<Found> {
    let parent = dir.join("device/..");
    let number = |file: &str| hex(&text(parent.join(file))?);
    let id = |file: &str| u16::try_from(number(file)?).ok();
    let class = u8::try_from(number("class")? >> 16).ok()?;
    if class != DISPLAY_CLASS {
        return None;
    }
    Some(Found::GpuI2c {
        node: node(dir)?,
        adapter: text(dir.join("name"))?,
        pci: PciId {
            vendor: id("vendor")?,
            device: id("device")?,
            subvendor: id("subsystem_vendor")?,
            subdevice: id("subsystem_device")?,
        },
        class,
    })
}

/// The memory modules on an adapter, as far as the kernel driver `spd5118` holds them.
/// glint never reads an SPD over the bus itself.
fn memory(adapter: &Path, udev: &Path) -> Vec<Found> {
    let chip = |dir: PathBuf| {
        // Bus number and address, as in 0-0050.
        let (_, address) = dir.file_name()?.to_str()?.split_once('-')?;
        let address = u8::try_from(hex(address)?).ok()?;
        let held = fs::read_link(dir.join("driver")).ok()?.ends_with("spd5118");
        held.then_some((dir, address))
    };
    let entries = entries(&adapter.join("device")).unwrap_or_default();
    let chips: Vec<_> = entries.into_iter().filter_map(chip).collect();
    let module = |(dir, spd_address): &(PathBuf, u8)| {
        let part = part_number(dir).or_else(|e| {
            firmware_part(udev, chips.len()).ok_or_else(|| {
                static WARN: Once = Once::new();
                WARN.call_once(|| {
                    tracing::warn!("memory skipped, {} cannot be read: {e}", dir.display());
                });
            })
        });
        Some(Found::Memory {
            node: node(adapter)?,
            spd_address: *spd_address,
            part: part.ok()?,
        })
    };
    chips.iter().filter_map(module).collect()
}

/// Fails on every board whose firmware protects the SPD from writes: the part number is on another
/// page than the one that is open, and turning the page is a write.
fn part_number(chip: &Path) -> io::Result<String> {
    let mut part = [0; PART_LENGTH];
    File::open(chip.join("eeprom"))?.read_exact_at(&mut part, PART_OFFSET)?;
    let part = String::from_utf8_lossy(&part);
    Ok(part.trim_end_matches(['\0', ' ']).into())
}

/// The part number from the memory list of the firmware, which udev keeps. The list does not say
/// which address a module has, so this works only if all modules are the same.
fn firmware_part(udev: &Path, modules: usize) -> Option<String> {
    let list = text(udev.join("+dmi:id"))?;
    let parts: Vec<_> = list
        .lines()
        .filter_map(|line| line.strip_prefix("E:MEMORY_DEVICE_")?.split_once('='))
        .filter(|(key, _)| key.ends_with("_PART_NUMBER"))
        .map(|(_, part)| part.trim())
        .collect();
    let part = *parts.first()?;
    let same = parts.len() == modules && parts.iter().all(|p| *p == part);
    (same && !part.is_empty()).then(|| part.into())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    const ROOT: &str = "devices/pci0000:00";
    const USB: &str = "devices/pci0000:00/0000:00:14.0/usb1";
    const GPU: &str = "0000:00:01.0/0000:01:00.0";
    /// Start of the report descriptors of both Commander hubs, interfaces 0 and 1.
    const HUB: &[u8] = &[0x06, 0x42, 0xff, 0x09, 0x01, 0xa1, 0x01];
    const HUB_SECOND: &[u8] = &[0x06, 0x42, 0xff, 0x09, 0x02, 0xa1, 0x01];

    /// A copy of the parts of sysfs that discovery reads, with the links of a real one.
    struct Tree(tempfile::TempDir);

    impl Tree {
        fn discover(&self) -> io::Result<Vec<Found>> {
            discover(self.0.path(), &self.0.path().join("udev"))
        }

        fn file(&self, path: &str, data: impl AsRef<[u8]>) {
            let path = self.0.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, data).unwrap();
        }

        fn link(&self, path: &str, target: &str) {
            let path = self.0.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            symlink(target, path).unwrap();
        }

        /// `usb` is a path such as `1-10/1-10.3`, `id` is vendor and product.
        fn hid(&self, n: u8, usb: &str, interface: u8, id: [&str; 2], serial: &str, desc: &[u8]) {
            let port = usb.rsplit('/').next().unwrap();
            let [vendor, product] = id;
            let parent = format!("{USB}/{usb}/{port}:1.{interface}");
            let hid = format!("0003:{vendor}:{product}.{n:04X}");
            let path = port.trim_start_matches("1-");
            let uevent = format!(
                "DRIVER=hid-generic\nHID_ID=0003:0000{vendor}:0000{product}\nHID_NAME=Some name \n\
                 HID_PHYS=usb-0000:00:14.0-{path}/input{interface}\nHID_UNIQ={serial}\n"
            );
            self.file(
                &format!("{parent}/bInterfaceNumber"),
                format!("{interface:02x}\n"),
            );
            self.file(&format!("{parent}/{hid}/uevent"), uevent);
            self.file(&format!("{parent}/{hid}/report_descriptor"), desc);
            let class = format!("{parent}/{hid}/hidraw/hidraw{n}");
            self.link(&format!("{class}/device"), &format!("../../../{hid}"));
            self.link(
                &format!("class/hidraw/hidraw{n}"),
                &format!("../../{class}"),
            );
        }

        fn pci(&self, path: &str, class: &str, ids: [&str; 4]) {
            self.file(&format!("{ROOT}/{path}/class"), format!("{class}\n"));
            let files = ["vendor", "device", "subsystem_vendor", "subsystem_device"];
            for (file, id) in files.iter().zip(ids) {
                self.file(&format!("{ROOT}/{path}/{file}"), format!("{id}\n"));
            }
        }

        /// `parent` is the path of the device that carries the adapter.
        fn adapter(&self, n: u8, parent: &str, name: &str) {
            let class = format!("{ROOT}/{parent}/i2c-{n}/i2c-dev/i2c-{n}");
            self.file(&format!("{class}/name"), format!("{name}\n"));
            self.link(&format!("{class}/device"), &format!("../../../i2c-{n}"));
            self.link(&format!("class/i2c-dev/i2c-{n}"), &format!("../../{class}"));
        }

        /// A chip on the memory bus, with an eeprom file if a driver is bound.
        fn chip(&self, address: u8, driver: Option<&str>) {
            let dir = format!("{ROOT}/0000:00:1f.4/i2c-0/0-{address:04x}");
            self.file(&format!("{dir}/name"), "spd5118\n");
            if let Some(driver) = driver {
                let target = format!("../../../../../bus/i2c/drivers/{driver}");
                self.link(&format!("{dir}/driver"), &target);
                let mut eeprom = [0; 1024];
                eeprom[0x209..0x21b].copy_from_slice(b"CMT32GX5M2E6000C36");
                self.file(&format!("{dir}/eeprom"), eeprom);
            }
        }
    }

    /// The machine glint was written for, with made-up serial numbers.
    fn machine(memory_driver: Option<&str>) -> Tree {
        let tree = Tree(tempfile::tempdir().unwrap());
        let xt = ["1B1C", "0C2A"];
        let core = ["1B1C", "0C32"];
        tree.hid(4, "1-10/1-10.2", 0, xt, "0123456789abcdef", HUB);
        tree.hid(5, "1-10/1-10.2", 1, xt, "0123456789abcdef", HUB_SECOND);
        tree.hid(8, "1-10/1-10.3", 0, core, "0011223344AA", HUB);
        tree.hid(9, "1-10/1-10.3", 1, core, "0011223344AA", HUB_SECOND);
        let cap = [0x05, 0x0c, 0x09, 0x01, 0xa1, 0x01];
        tree.hid(
            10,
            "1-10/1-10.4",
            0,
            ["1B1C", "0C33"],
            "0000000000001",
            &cap,
        );
        let board = [0x05, 0x01, 0x09, 0x00, 0xa1, 0x01];
        tree.hid(12, "1-12", 0, ["1462", "7D91"], "", &board);

        let smbus = "0000:00:1f.4";
        let intel = "0000:00:02.0";
        let board = ["0x1462", "0x7d91"];
        tree.pci(smbus, "0x0c0500", ["0x8086", "0x7a23", board[0], board[1]]);
        tree.pci(intel, "0x038000", ["0x8086", "0xa780", board[0], board[1]]);
        tree.pci(GPU, "0x030000", ["0x10de", "0x2684", "0x1458", "0x40c0"]);
        tree.adapter(0, smbus, "SMBus I801 adapter at 0000:00:1f.4");
        tree.adapter(1, intel, "i915 gmbus dpa");
        tree.adapter(10, &format!("{intel}/drm/card1/card1-DP-1"), "AUX USBC3");
        for n in 1..=6 {
            tree.adapter(11 + n, GPU, &format!("NVIDIA i2c adapter {n} at 1:00.0"));
        }
        for address in 0x50..=0x53 {
            tree.chip(address, memory_driver);
        }
        tree
    }

    fn is_memory(found: &Found) -> bool {
        matches!(found, Found::Memory { .. })
    }

    #[test]
    fn finds_the_hid_devices_with_their_interfaces() {
        let tree = machine(None);
        let mut hids = Vec::new();
        for found in tree.discover().unwrap() {
            if let Found::Hid {
                node,
                vendor,
                product,
                interface,
                usages,
                name,
                unique,
            } = found
            {
                assert_eq!(name, "Some name");
                let node = node.to_str().unwrap().to_owned();
                let id = (vendor, product, interface.unwrap());
                hids.push((node, id, usages, unique));
            }
        }
        let expected = [
            (4, (0x1b1c, 0x0c2a, 0), (0xff42, 1), "0123456789abcdef"),
            (5, (0x1b1c, 0x0c2a, 1), (0xff42, 2), "0123456789abcdef"),
            (8, (0x1b1c, 0x0c32, 0), (0xff42, 1), "0011223344AA"),
            (9, (0x1b1c, 0x0c32, 1), (0xff42, 2), "0011223344AA"),
            (10, (0x1b1c, 0x0c33, 0), (0x0c, 1), "0000000000001"),
            (12, (0x1462, 0x7d91, 0), (1, 0), "usb-0000:00:14.0-12"),
        ]
        .map(|(n, id, usage, unique)| {
            (
                format!("/dev/hidraw{n}"),
                id,
                vec![usage],
                unique.to_owned(),
            )
        });
        assert_eq!(hids, expected);
    }

    #[test]
    fn finds_the_adapters_of_graphics_cards_only() {
        let mut nvidia = Vec::new();
        for found in machine(Some("spd5118")).discover().unwrap() {
            let Found::GpuI2c {
                node,
                adapter,
                pci,
                class,
            } = found
            else {
                continue;
            };
            assert_eq!(class, DISPLAY_CLASS);
            assert!(!adapter.contains("I801"));
            if pci.vendor == 0x10de {
                let ids = (pci.device, pci.subvendor, pci.subdevice);
                assert_eq!(ids, (0x2684, 0x1458, 0x40c0));
                nvidia.push((node, adapter));
            } else {
                assert_eq!(adapter, "i915 gmbus dpa");
            }
        }
        let expected = (1..=6).map(|n| {
            let node = PathBuf::from(format!("/dev/i2c-{}", 11 + n));
            (node, format!("NVIDIA i2c adapter {n} at 1:00.0"))
        });
        assert_eq!(nvidia, expected.collect::<Vec<_>>());
    }

    #[test]
    fn finds_the_memory_modules() {
        let mut found = machine(Some("spd5118")).discover().unwrap();
        found.retain(is_memory);
        let expected = [0x50, 0x51, 0x52, 0x53].map(|spd_address| Found::Memory {
            node: "/dev/i2c-0".into(),
            spd_address,
            part: "CMT32GX5M2E6000C36".into(),
        });
        assert_eq!(found, expected);
    }

    /// Only the first page of each SPD can be read, as with a write protection.
    fn protected(parts: &[&str]) -> Tree {
        let tree = machine(Some("spd5118"));
        for address in 0x50..=0x53 {
            let chip = format!("{ROOT}/0000:00:1f.4/i2c-0/0-{address:04x}");
            tree.file(&format!("{chip}/eeprom"), [0; 128]);
        }
        let mut list = String::from("E:MEMORY_ARRAY_NUM_DEVICES=4\n");
        for (n, part) in parts.iter().enumerate() {
            let device = format!("E:MEMORY_DEVICE_{n}");
            list += &format!("{device}_MANUFACTURER=Corsair\n{device}_PART_NUMBER={part}\n");
        }
        tree.file("udev/+dmi:id", list);
        tree
    }

    #[test]
    fn protected_modules_are_known_from_the_firmware() {
        let mut found = protected(&["CMT32GX5M2E6000C36"; 4]).discover().unwrap();
        found.retain(is_memory);
        let mut readable = machine(Some("spd5118")).discover().unwrap();
        readable.retain(is_memory);
        assert_eq!(found, readable);
    }

    #[test]
    fn protected_modules_that_differ_are_skipped() {
        let part = "CMT32GX5M2E6000C36";
        let lists: [&[&str]; 4] = [&[part, part, part, "other"], &[part; 3], &[""; 4], &[]];
        for parts in lists {
            let found = protected(parts).discover().unwrap();
            assert!(!found.iter().any(is_memory), "{parts:?}");
        }
    }

    #[test]
    fn no_memory_without_its_kernel_driver() {
        for driver in [None, Some("ee1004")] {
            let found = machine(driver).discover().unwrap();
            assert!(!found.iter().any(is_memory), "{driver:?}");
            assert!(!found.is_empty());
        }
    }

    #[test]
    fn a_broken_entry_does_not_hide_the_others() {
        let tree = machine(None);
        tree.link("class/hidraw/hidraw99", "../../devices/gone");
        let complete = machine(None).discover().unwrap();
        assert_eq!(tree.discover().unwrap(), complete);
    }

    #[test]
    fn a_system_without_these_buses_is_empty() {
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(discover(empty.path(), empty.path()).unwrap(), []);
    }

    #[test]
    fn usages_are_read_in_every_size() {
        let wide = [0x05, 0x0c, 0x0a, 0x34, 0x12, 0xa1, 0x01];
        assert_eq!(usages(&wide), [(0x0c, 0x1234)]);
        let with_page = [0x05, 0x0c, 0x0b, 0x02, 0x00, 0x42, 0xff, 0xa1, 0x01];
        assert_eq!(usages(&with_page), [(0xff42, 2)]);
        assert_eq!(usages(&[0x06, 0x42]), [], "cut off");
        assert_eq!(usages(&[]), []);
    }

    /// Interface 1 of a Logitech G502 HERO: keys, media, power, and its own two channels.
    #[test]
    fn every_top_level_collection_is_found() {
        let descriptor = [
            0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x85, 0x01, 0x05, 0x07, 0x19, 0xe0, 0x29, 0xe7,
            0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x08, 0x81, 0x02, 0x81, 0x03, 0x95, 0x06,
            0x75, 0x08, 0x15, 0x00, 0x26, 0xa4, 0x00, 0x19, 0x00, 0x2a, 0xa4, 0x00, 0x81, 0x00,
            0xc0, 0x05, 0x0c, 0x09, 0x01, 0xa1, 0x01, 0x85, 0x03, 0x75, 0x10, 0x95, 0x02, 0x15,
            0x01, 0x26, 0x8c, 0x02, 0x19, 0x01, 0x2a, 0x8c, 0x02, 0x81, 0x00, 0xc0, 0x05, 0x01,
            0x09, 0x80, 0xa1, 0x01, 0x85, 0x04, 0x75, 0x02, 0x95, 0x01, 0x15, 0x01, 0x25, 0x03,
            0x09, 0x82, 0x09, 0x81, 0x09, 0x83, 0x81, 0x60, 0x75, 0x06, 0x81, 0x03, 0xc0, 0x06,
            0x00, 0xff, 0x09, 0x01, 0xa1, 0x01, 0x85, 0x10, 0x75, 0x08, 0x95, 0x06, 0x15, 0x00,
            0x26, 0xff, 0x00, 0x09, 0x01, 0x81, 0x00, 0x09, 0x01, 0x91, 0x00, 0xc0, 0x06, 0x00,
            0xff, 0x09, 0x02, 0xa1, 0x01, 0x85, 0x11, 0x75, 0x08, 0x95, 0x13, 0x15, 0x00, 0x26,
            0xff, 0x00, 0x09, 0x02, 0x81, 0x00, 0x09, 0x02, 0x91, 0x00, 0xc0,
        ];
        let expected = [(1, 6), (0x0c, 1), (1, 0x80), (0xff00, 1), (0xff00, 2)];
        assert_eq!(usages(&descriptor), expected);
    }
}
