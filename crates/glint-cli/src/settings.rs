//! Shows and changes the settings of a device.

use std::fmt::Write as _;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use glint_client::Client;
use glint_client::settings::{flatten, tree};
use glint_client::types::{NewValue, Setting};

/// As a file that `--file` takes back.
fn text(settings: &[Setting]) -> Result<String> {
    if settings.is_empty() {
        bail!("glint knows no settings for this device");
    }
    let all = settings.iter().map(|s| (&*s.name, &*s.value));
    Ok(toml::to_string(&tree(all))?)
}

/// The settings with this name, or in this group, and what they accept.
fn explain(settings: &[Setting], names: &[String]) -> Result<String> {
    let mut text = String::new();
    for name in names {
        let group = format!("{name}.");
        let mut found = settings.iter();
        let mut found = found
            .by_ref()
            .filter(|s| s.name == *name || s.name.starts_with(&group))
            .peekable();
        if found.peek().is_none() {
            bail!("there is no setting `{name}`");
        }
        for setting in found {
            let kept = if setting.stored {
                "kept by the device"
            } else {
                "until the device is released"
            };
            let Setting {
                name,
                value,
                accepts,
                ..
            } = setting;
            writeln!(text, "{name} = {value}\n  {kept}\n  accepts {accepts}")?;
        }
    }
    Ok(text)
}

/// Reads a file as [`text`] writes it.
fn read(file: &Path) -> Result<Vec<NewValue>> {
    let name = file.display();
    let text = fs::read_to_string(file).with_context(|| name.to_string())?;
    let tree = toml::from_str(&text).with_context(|| name.to_string())?;
    flatten(tree).map_err(|key| anyhow!("{name}: `{key}` is neither text nor a whole number"))
}

/// What is to change, and whether the device keeps any of it.
struct Plan {
    values: Vec<NewValue>,
    text: String,
    store: bool,
}

fn plan(settings: &[Setting], values: Vec<NewValue>) -> Result<Plan> {
    let mut plan = Plan {
        values: Vec::new(),
        text: String::new(),
        store: false,
    };
    for new in values {
        let mut old = settings.iter();
        let old = old.find(|s| s.name == new.name);
        let old = old.ok_or_else(|| anyhow!("there is no setting `{}`", new.name))?;
        if old.value != new.value {
            writeln!(plan.text, "{}: {} -> {}", new.name, old.value, new.value)?;
            plan.store |= old.stored;
            plan.values.push(new);
        }
    }
    Ok(plan)
}

fn confirm(input: &mut impl BufRead, output: &mut impl Write) -> io::Result<bool> {
    write!(
        output,
        "The device keeps this without power, and its memory wears out, so do not do it often.\n\
         Do not unplug it meanwhile. Store it? [y/N] "
    )?;
    output.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}

/// Returns what to print.
pub fn run(
    client: &mut Client,
    device: &str,
    arguments: &[String],
    file: Option<&Path>,
    yes: bool,
) -> Result<String> {
    let settings = client.settings(device)?;
    let mut values = file.map(read).transpose()?.unwrap_or_default();
    let mut names = Vec::new();
    for argument in arguments {
        match argument.split_once('=') {
            Some((name, value)) => values.push(NewValue {
                name: name.trim().into(),
                value: value.trim().into(),
            }),
            None => names.push(argument.clone()),
        }
    }
    match (names.is_empty(), values.is_empty() && file.is_none()) {
        (true, true) => return text(&settings),
        (false, true) => return explain(&settings, &names),
        (false, false) => bail!("`{}` has no value, expected NAME=VALUE", names.join("`, `")),
        (true, false) => {}
    }
    let plan = plan(&settings, values)?;
    if plan.values.is_empty() {
        return Ok("The device has these values already.\n".into());
    }
    eprint!("{}", plan.text);
    if plan.store && !yes && !confirm(&mut io::stdin().lock(), &mut io::stderr())? {
        return Ok("Nothing was changed.\n".into());
    }
    client.set_settings(device, &plan.values, plan.store)?;
    Ok(if plan.store {
        "Stored.\n"
    } else {
        "Changed.\n"
    }
    .into())
}
