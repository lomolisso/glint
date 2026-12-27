//! All device drivers and the data files that ship with glint.
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use glint_core::Driver;
use glint_core::data::{Catalog, DataError};
use include_dir::{Dir, include_dir};

/// Declares the driver modules, the registry and one run of the shared suite per driver.
macro_rules! drivers {
    ($($name:ident),* $(,)?) => {
        $(pub mod $name;)*

        /// Every driver glint has.
        pub static DRIVERS: &[Driver] = &[$($name::DRIVER.validated()),*];

        #[cfg(test)]
        mod suite {
            $(#[test]
            fn $name() {
                glint_core::testing::suite::run(&crate::$name::DRIVER, crate::$name::tests::fixtures());
            })*
        }
    };
}

// To add a driver, create its directory and add its name here.
drivers! {
    aorus_lcd,
    corsair_ddr5,
    corsair_hub,
    corsair_lcd,
    gigabyte_gpu,
    glorious_gmmk,
    logitech_hidpp,
    msi_mystic,
    vialrgb,
}

static DEVICES: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/../../devices");

/// The shipped data files as file name and text.
pub fn shipped() -> impl Iterator<Item = (&'static str, &'static str)> {
    DEVICES
        .files()
        .filter_map(|f| Some((f.path().to_str()?, f.contents_utf8()?)))
}

/// All shipped data files, checked.
pub fn catalog() -> Result<Catalog, Vec<DataError>> {
    Catalog::new(DRIVERS, shipped())
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::Path;
    use std::{env, fs};

    use glint_core::bus::{DISPLAY_CLASS, Found, PciId};
    use glint_core::data::{Entry, Verification};
    use glint_core::recording::{Kind, Recording};

    use super::*;

    const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

    /// The lights and the panel of the graphics card share an adapter.
    #[test]
    fn one_gpu_adapter_carries_two_devices() {
        let adapter = Found::GpuI2c {
            node: "/dev/null".into(),
            adapter: "NVIDIA i2c adapter 1 at 1:00.0".into(),
            pci: PciId {
                vendor: 0x10de,
                device: 0x2684,
                subvendor: 0x1458,
                subdevice: 0x40c0,
            },
            class: DISPLAY_CLASS,
        };
        let catalog = catalog().unwrap();
        let mut names: Vec<_> = catalog
            .detect(vec![adapter])
            .into_iter()
            .map(|d| d.name)
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "gigabyte-aorus-rtx-4090-master",
                "gigabyte-aorus-rtx-4090-master-lcd"
            ]
        );
    }

    /// A local file for a shipped device at another address must not leave the shipped one at the
    /// old address as a second device.
    #[cfg(unix)]
    #[test]
    fn a_local_file_replaces_the_shipped_one_at_another_address() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let text = fs::read_to_string(format!(
            "{ROOT}/devices/corsair-dominator-platinum-ddr5.toml"
        ))
        .unwrap()
        .replace(
            "id = \"corsair-dominator-platinum-ddr5\"",
            "id = \"my-dram\"",
        )
        .replace("part-prefix = \"CMT32GX5\"", "part-prefix = \"CMT32GX5M2\"")
        .replace("base-address = 0x18", "base-address = 0x20");
        let path = dir.path().join("my-dram.toml");
        fs::write(&path, text).unwrap();
        let mut catalog = catalog().unwrap();
        let owner = fs::metadata(&path).unwrap().uid();
        assert!(catalog.add_local(dir.path(), owner).is_empty());
        let module = |part: &str| Found::Memory {
            node: "/dev/null".into(),
            spd_address: 0x50,
            part: part.into(),
        };
        let found = vec![module("CMT32GX5M2E6000C36"), module("CMT32GX5M4E6000C36")];
        let names: Vec<_> = catalog.detect(found).into_iter().map(|d| d.name).collect();
        assert_eq!(
            names,
            ["my-dram-slot0", "corsair-dominator-platinum-ddr5-slot0"],
            "other modules keep the shipped file"
        );
    }

    /// Each would otherwise send its commands to the other chip.
    #[test]
    fn gpu_protocols_are_tied_to_their_address() {
        for (_, text) in shipped().filter(|(_, text)| text.contains("[match.gpu-i2c]")) {
            let other = if text.contains("address = 0x71") {
                text.replace("address = 0x71", "address = 0x61")
            } else {
                text.replace("address = 0x61", "address = 0x71")
            };
            let error = glint_core::data::lint(&other, DRIVERS).err().unwrap();
            assert!(error.contains("is at address"), "{error}");
        }
    }

    #[test]
    fn protocol_names_are_unique() {
        let names: HashSet<_> = DRIVERS.iter().map(|d| d.protocol).collect();
        assert_eq!(names.len(), DRIVERS.len());
    }

    #[test]
    fn shipped_data_files_are_valid() {
        let catalog = catalog().unwrap_or_else(|errors| {
            let lines: Vec<_> = errors.iter().map(ToString::to_string).collect();
            panic!("\n{}", lines.join("\n"))
        });
        assert!(!catalog.entries().is_empty());
        for Entry { info, .. } in catalog.entries() {
            for evidence in &info.evidence {
                let exists = Path::new(ROOT).join(evidence).is_file();
                assert!(
                    exists || evidence.starts_with("https://"),
                    "{}: `{evidence}` is neither a file in this repo nor a link",
                    info.id
                );
            }
            let recorded = info.evidence.iter().any(|e| e.starts_with("recordings/"));
            assert!(
                info.verification != Verification::Hardware || recorded,
                "{}: `hardware` needs a recording",
                info.id
            );
        }
    }

    /// Run with `GLINT_BLESS=1` to write the schemas.
    #[test]
    fn json_schemas_are_up_to_date() {
        for driver in DRIVERS {
            let path = Path::new(ROOT).join(format!("schemas/{}.json", driver.protocol));
            let schema = serde_json::to_string_pretty(&(driver.schema)()).unwrap() + "\n";
            if env::var_os("GLINT_BLESS").is_some() {
                fs::write(&path, &schema).unwrap();
            }
            let current = fs::read_to_string(&path).unwrap_or_default();
            assert!(
                current == schema,
                "{} is out of date, run `GLINT_BLESS=1 cargo test`",
                path.display()
            );
        }
    }

    /// Serial numbers look like long runs of letters and digits. Pictures contain them by chance.
    #[test]
    fn recordings_parse_and_hold_no_serial_numbers() {
        for file in fs::read_dir(Path::new(ROOT).join("recordings")).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_none_or(|e| e != "rec") {
                continue;
            }
            let recording: Recording = fs::read_to_string(&path)
                .unwrap()
                .parse()
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let operations = recording
                .operations
                .iter()
                .filter(|op| op.name != "lcd-frame");
            for transfer in operations.flat_map(|op| op.transfers()) {
                if transfer.kind != Kind::In {
                    continue;
                }
                let longest = transfer
                    .data
                    .split(|b| !b.is_ascii_alphanumeric())
                    .map(<[u8]>::len)
                    .max();
                assert!(longest < Some(8), "{}: {transfer}", path.display());
            }
        }
    }
}
