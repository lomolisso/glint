//! What is on a bus, and how a data file recognizes it.

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::TransportError;
use crate::transport::{I2cAddress, I2cBus};

/// First SPD address, where memory slot 0 answers.
const SPD_BASE: u8 = 0x50;

/// PCI base class of graphics cards.
pub const DISPLAY_CLASS: u8 = 0x03;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PciId {
    pub vendor: u16,
    pub device: u16,
    pub subvendor: u16,
    pub subdevice: u16,
}

/// A device as sysfs describes it, before any byte is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Hid {
        node: PathBuf,
        vendor: u16,
        product: u16,
        interface: Option<u8>,
        /// Usage page and usage of every top-level collection. Linux has one node for all
        /// collections of an interface, Windows one for each.
        usages: Vec<(u16, u16)>,
        name: String,
        /// Serial number or USB path, to find the device again. Log at `debug` only.
        unique: String,
    },
    /// Only for adapters of a graphics card. Anything else is not reported this way.
    GpuI2c {
        node: PathBuf,
        /// Name of the adapter in sysfs.
        adapter: String,
        pci: PciId,
        /// PCI base class of the parent device, checked against [`DISPLAY_CLASS`].
        class: u8,
    },
    Memory {
        /// The adapter that carries the module.
        node: PathBuf,
        spd_address: u8,
        part: String,
    },
}

impl Found {
    /// The node to open. Devices with the same node share one thread.
    pub fn node(&self) -> &Path {
        match self {
            Found::Hid { node, .. } | Found::GpuI2c { node, .. } | Found::Memory { node, .. } => {
                node
            }
        }
    }

    /// The bus this device is really on, whatever a data file claims. An adapter that is not part
    /// of a graphics card gets the rules of the memory bus.
    pub fn i2c_bus(&self) -> Option<I2cBus> {
        match self {
            Found::Hid { .. } => None,
            Found::GpuI2c { class, .. } if *class == DISPLAY_CLASS => Some(I2cBus::Gpu),
            Found::GpuI2c { .. } | Found::Memory { .. } => Some(I2cBus::Smbus),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct HidMatch {
    pub vendor: u16,
    pub product: u16,
    pub interface: Option<u8>,
    pub usage_page: Option<u16>,
    pub usage: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct GpuI2cMatch {
    pub vendor: u16,
    pub device: u16,
    pub subvendor: u16,
    pub subdevice: u16,
    /// Adapter name without its PCI location, such as `NVIDIA i2c adapter 1`.
    pub adapter: String,
    pub address: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct MemoryMatch {
    /// Start of the part number in the module's SPD.
    pub part_prefix: String,
    /// Address of the lighting controller in slot 0. The slot number is added to it.
    pub base_address: u8,
}

/// How to recognize a device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Match {
    Hid(HidMatch),
    GpuI2c(GpuI2cMatch),
    Memory(MemoryMatch),
}

fn fits<T: PartialEq>(wanted: &Option<T>, actual: &T) -> bool {
    wanted.as_ref().is_none_or(|w| w == actual)
}

fn compatible<T: PartialEq>(a: &Option<T>, b: &Option<T>) -> bool {
    a.is_none() || b.is_none() || a == b
}

impl Match {
    pub fn matches(&self, found: &Found) -> bool {
        match (self, found) {
            (
                Match::Hid(m),
                Found::Hid {
                    vendor,
                    product,
                    interface,
                    usages,
                    ..
                },
            ) => {
                m.vendor == *vendor
                    && m.product == *product
                    && (m.interface.is_none() || m.interface == *interface)
                    && usages
                        .iter()
                        .any(|(page, usage)| fits(&m.usage_page, page) && fits(&m.usage, usage))
            }
            (
                Match::GpuI2c(m),
                Found::GpuI2c {
                    adapter,
                    pci,
                    class,
                    ..
                },
            ) => {
                let wanted = PciId {
                    vendor: m.vendor,
                    device: m.device,
                    subvendor: m.subvendor,
                    subdevice: m.subdevice,
                };
                let name = adapter.split(" at ").next().unwrap_or(adapter);
                *class == DISPLAY_CLASS && wanted == *pci && m.adapter == name
            }
            (Match::Memory(m), Found::Memory { part, .. }) => part.starts_with(&m.part_prefix),
            _ => false,
        }
    }

    /// Whether some device could match both. Usages do not tell devices apart, because one node can
    /// have several.
    pub fn overlaps(&self, other: &Match) -> bool {
        match (self, other) {
            (Match::Hid(a), Match::Hid(b)) => {
                a.vendor == b.vendor
                    && a.product == b.product
                    && compatible(&a.interface, &b.interface)
            }
            (Match::GpuI2c(a), Match::GpuI2c(b)) => a == b,
            (Match::Memory(a), Match::Memory(b)) => {
                a.part_prefix.starts_with(&b.part_prefix)
                    || b.part_prefix.starts_with(&a.part_prefix)
            }
            _ => false,
        }
    }

    /// The I2C address for `found`, after the deny list. `None` for HID.
    pub fn address(&self, found: &Found) -> Result<Option<I2cAddress>, TransportError> {
        match (self, found) {
            (Match::Hid(_), Found::Hid { .. }) => Ok(None),
            (Match::GpuI2c(m), Found::GpuI2c { .. }) => {
                let bus = found.i2c_bus().ok_or(TransportError::Denied)?;
                I2cAddress::new(bus, m.address).map(Some)
            }
            (Match::Memory(m), Found::Memory { spd_address, .. }) => {
                let slot = spd_address
                    .checked_sub(SPD_BASE)
                    .filter(|slot| *slot < 8)
                    .ok_or(TransportError::Denied)?;
                let address = m.base_address.checked_add(slot);
                I2cAddress::new(I2cBus::Smbus, address.ok_or(TransportError::Denied)?).map(Some)
            }
            _ => Err(TransportError::Denied),
        }
    }

    /// Rules every data file must follow.
    pub(crate) fn lint(&self) -> Result<(), String> {
        let check = |bus, address: u8| {
            I2cAddress::new(bus, address)
                .map(drop)
                .map_err(|_| format!("address {address:#04x} is on the deny list"))
        };
        match self {
            Match::Hid(_) => Ok(()),
            Match::GpuI2c(m) => check(I2cBus::Gpu, m.address),
            Match::Memory(m) => {
                if m.part_prefix.len() < 5 {
                    return Err("`part-prefix` needs at least 5 characters".into());
                }
                (0..8)
                    .try_for_each(|slot| check(I2cBus::Smbus, m.base_address.saturating_add(slot)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hid(interface: Option<u8>) -> Match {
        Match::Hid(HidMatch {
            vendor: 0x1b1c,
            product: 0x0c32,
            interface,
            usage_page: None,
            usage: None,
        })
    }

    fn memory(prefix: &str, base: u8) -> Match {
        Match::Memory(MemoryMatch {
            part_prefix: prefix.into(),
            base_address: base,
        })
    }

    fn module(spd_address: u8) -> Found {
        Found::Memory {
            node: "/dev/null".into(),
            spd_address,
            part: "CMT32GX5M2E6000C36".into(),
        }
    }

    #[test]
    fn hid_interface_narrows() {
        let found = |interface| Found::Hid {
            node: "/dev/null".into(),
            vendor: 0x1b1c,
            product: 0x0c32,
            interface: Some(interface),
            usages: vec![(0xff42, 1)],
            name: String::new(),
            unique: String::new(),
        };
        assert!(hid(Some(0)).matches(&found(0)));
        assert!(!hid(Some(0)).matches(&found(1)));
        assert!(hid(None).matches(&found(1)));
        assert!(hid(None).overlaps(&hid(Some(1))));
        assert!(!hid(Some(0)).overlaps(&hid(Some(1))));
    }

    #[test]
    fn any_collection_of_a_node_can_match() {
        let wanted = |usage_page, usage| {
            Match::Hid(HidMatch {
                vendor: 1,
                product: 2,
                interface: None,
                usage_page,
                usage,
            })
        };
        let found = Found::Hid {
            node: "/dev/null".into(),
            vendor: 1,
            product: 2,
            interface: Some(0),
            usages: vec![(1, 6), (0xff00, 2)],
            name: String::new(),
            unique: String::new(),
        };
        assert!(wanted(Some(0xff00), Some(2)).matches(&found));
        assert!(wanted(Some(0xff00), None).matches(&found));
        assert!(!wanted(Some(0xff00), Some(6)).matches(&found), "of two");
        assert!(wanted(Some(1), None).overlaps(&wanted(Some(0xff00), None)));
    }

    #[test]
    fn gpu_adapter_is_exact() {
        let m = Match::GpuI2c(GpuI2cMatch {
            vendor: 0x10de,
            device: 0x2684,
            subvendor: 0x1458,
            subdevice: 0x40c0,
            adapter: "NVIDIA i2c adapter 1".into(),
            address: 0x71,
        });
        let found = |adapter: &str| Found::GpuI2c {
            node: "/dev/null".into(),
            adapter: adapter.into(),
            pci: PciId {
                vendor: 0x10de,
                device: 0x2684,
                subvendor: 0x1458,
                subdevice: 0x40c0,
            },
            class: DISPLAY_CLASS,
        };
        assert!(m.matches(&found("NVIDIA i2c adapter 1 at 1:00.0")));
        assert!(!m.matches(&found("NVIDIA i2c adapter 10 at 1:00.0")));
        assert!(!m.matches(&found("NVIDIA i2c adapter 2 at 1:00.0")));
    }

    #[test]
    fn a_file_cannot_pass_the_memory_bus_off_as_a_gpu() {
        let pci = PciId {
            vendor: 0x8086,
            device: 0x7a23,
            subvendor: 0x1462,
            subdevice: 0x7d91,
        };
        let smbus = Found::GpuI2c {
            node: "/dev/null".into(),
            adapter: "SMBus I801 adapter at efa0".into(),
            pci,
            class: 0x0c,
        };
        for address in [0x31, 0x36, 0x48, 0x4f, 0x50] {
            let m = Match::GpuI2c(GpuI2cMatch {
                vendor: pci.vendor,
                device: pci.device,
                subvendor: pci.subvendor,
                subdevice: pci.subdevice,
                adapter: "SMBus I801 adapter".into(),
                address,
            });
            assert!(!m.matches(&smbus));
            assert_eq!(
                m.address(&smbus),
                Err(TransportError::Denied),
                "{address:#x}"
            );
        }
    }

    #[test]
    fn memory_address_follows_the_slot() {
        let m = memory("CMT32", 0x18);
        assert!(m.matches(&module(0x52)));
        let address = m.address(&module(0x52)).unwrap().unwrap();
        assert_eq!(address.get(), 0x1a);
        assert!(m.address(&module(0x58)).is_err());
        assert!(m.address(&module(0x18)).is_err());
    }

    #[test]
    fn lint_rejects_denied_ranges_and_short_prefixes() {
        assert!(memory("CMT32", 0x18).lint().is_ok());
        assert!(memory("CMT32", 0x50).lint().is_err());
        assert!(
            memory("CMT32", 0x44).lint().is_err(),
            "slot 4 would be 0x48"
        );
        assert!(memory("CM", 0x18).lint().is_err());
    }
}
