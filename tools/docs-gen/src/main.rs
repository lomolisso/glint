//! Writes the supported hardware page from the data files, and checks the built book.
//!
//! `glint-docs-gen` writes `docs/src/hardware.md`. `glint-docs-gen check docs/book` looks for
//! broken internal links and includes.

mod links;
mod page;

use std::env;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};

const PAGE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/src/hardware.md");

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => write_page(),
        ["check", book] => check(Path::new(book)),
        _ => bail!("usage: glint-docs-gen [check <book>]"),
    }
}

fn write_page() -> Result<()> {
    let catalog = match glint_drivers::catalog() {
        Ok(catalog) => catalog,
        Err(errors) => {
            let lines: Vec<_> = errors.iter().map(ToString::to_string).collect();
            bail!("{}", lines.join("\n"))
        }
    };
    fs::write(PAGE, page::render(catalog.entries())).with_context(|| format!("cannot write {PAGE}"))
}

fn check(book: &Path) -> Result<()> {
    let broken = links::broken(book)?;
    if !broken.is_empty() {
        bail!("broken links or includes:\n{}", broken.join("\n"));
    }
    Ok(())
}
