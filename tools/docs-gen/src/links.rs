//! Finds internal links of a built book that lead nowhere, and includes that mdBook could not fill
//! in. mdBook does not check links, and only logs a missing include.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, ensure};

/// Every file of a book by its path in the book. Only pages have their text.
type Files = BTreeMap<PathBuf, String>;

/// One line per broken link or include, as page and target.
pub fn broken(book: &Path) -> Result<Vec<String>> {
    let mut files = Files::new();
    read(book, book, &mut files)?;
    ensure!(
        files.contains_key(Path::new("index.html")),
        "no book in {}",
        book.display()
    );
    // It is served from any folder, so its links start at the address of the site.
    files.remove(Path::new("404.html"));
    Ok(search(&files))
}

fn read(book: &Path, dir: &Path, files: &mut Files) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let path = entry?.path();
        if path.is_dir() {
            read(book, &path, files)?;
            continue;
        }
        let html = path.extension().is_some_and(|e| e == "html");
        let text = if html {
            fs::read_to_string(&path)?
        } else {
            String::new()
        };
        files.insert(path.strip_prefix(book)?.to_path_buf(), text);
    }
    Ok(())
}

fn search(files: &Files) -> Vec<String> {
    let mut broken = Vec::new();
    for (page, html) in files {
        for link in attributes(html, "href").chain(attributes(html, "src")) {
            let external = link.contains("://") || link.starts_with("data:");
            if !external && !leads_somewhere(files, page, link) {
                broken.push(format!("{}: {link}", page.display()));
            }
        }
        // mdBook leaves the text of an include in the page if it cannot read the file.
        for rest in html.split("{{#").skip(1) {
            let include = rest.split(['}', '\n']).next().unwrap_or_default();
            broken.push(format!("{}: {{{{#{include}}}}}", page.display()));
        }
    }
    broken
}

/// Values of an attribute. mdBook escapes quotes in text, so this needs no parser.
fn attributes<'a>(html: &'a str, name: &str) -> impl Iterator<Item = &'a str> + use<'a> {
    let start = format!(" {name}=\"");
    let values: Vec<_> = html
        .split(&start)
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .collect();
    values.into_iter()
}

fn leads_somewhere(files: &Files, page: &Path, link: &str) -> bool {
    let (file, id) = link.split_once('#').unwrap_or((link, ""));
    let target = if file.is_empty() {
        Some(page.to_path_buf())
    } else {
        resolve(page, file)
    };
    target
        .and_then(|target| files.get(&target))
        .is_some_and(|html| id.is_empty() || attributes(html, "id").any(|i| i == id))
}

/// `None` if the link leaves the book.
fn resolve(page: &Path, file: &str) -> Option<PathBuf> {
    let mut path = page.parent()?.to_path_buf();
    for part in Path::new(file).components() {
        match part {
            Component::Normal(name) => path.push(name),
            Component::ParentDir if path.pop() => {}
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn includes_that_were_not_filled_in_are_found() {
        let page = "<p>{{#include ../a.toml}}</p>\n<pre>{{#include b.toml:2:}}\n</pre> {#id} {{x}}";
        let files = [("index.html", "<p>x</p>"), ("guide/a.html", page)];
        let files = files.map(|(path, text)| (path.into(), text.into()));
        assert_eq!(
            search(&files.into()),
            [
                "guide/a.html: {{#include ../a.toml}}",
                "guide/a.html: {{#include b.toml:2:}}",
            ]
        );
    }

    #[test]
    fn broken_links_are_found() {
        let index = r##"<h2 id="top">x</h2> <img src="a.png"> <img src="b.png">
            <a href="#top">x</a> <a href="#gone">x</a> <a href="https://example.org">x</a>
            <a href="guide/a.html#part">x</a> <a href="guide/a.html#nowhere">x</a>"##;
        let guide = r#"<h2 id="part">x</h2> <a href="../index.html">x</a>
            <a href="../missing.html">x</a> <a href="../../index.html">x</a>"#;
        let files = [
            ("a.png", ""),
            ("index.html", index),
            ("guide/a.html", guide),
        ];
        let files = files.map(|(path, text)| (path.into(), text.into()));
        let mut found = search(&files.into());
        found.sort();
        assert_eq!(
            found,
            [
                "guide/a.html: ../../index.html",
                "guide/a.html: ../missing.html",
                "index.html: #gone",
                "index.html: b.png",
                "index.html: guide/a.html#nowhere",
            ]
        );
    }
}
