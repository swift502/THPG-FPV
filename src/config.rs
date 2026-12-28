//! `config.ini` in the home folder: the launcher's game folder (`[launcher]`), the menu's settings (`[settings]`, see
//! `menu`) and the last spawn point (`[spawn]`, see `ui::spawn`). Plain `key = value` lines under `[section]` headers;
//! values are taken as written, without quoting or escapes. Writing a section keeps the others.

use std::{collections::BTreeMap, fmt::Write};

use crate::paths;

type Sections = Vec<(String, BTreeMap<String, String>)>;

fn read() -> Sections {
    let text = std::fs::read_to_string(paths::config_file()).unwrap_or_default();
    let mut sections: Sections = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            sections.push((name.trim().to_owned(), BTreeMap::new()));
        } else if let Some((key, value)) = line.split_once('=')
            && let Some((_, entries)) = sections.last_mut()
        {
            entries.insert(key.trim().to_owned(), value.trim().to_owned());
        }
    }
    sections
}

/// A section's entries (empty when it or the file is missing).
pub fn section(name: &str) -> BTreeMap<String, String> {
    read()
        .into_iter()
        .find(|(n, _)| n == name)
        .map(|(_, e)| e)
        .unwrap_or_default()
}

pub fn get(section_name: &str, key: &str) -> Option<String> {
    section(section_name).remove(key)
}

/// Sets entries of a section and writes the file.
pub fn set(section_name: &str, entries: &[(&str, String)]) -> std::io::Result<()> {
    let mut sections = read();
    let index = sections
        .iter()
        .position(|(n, _)| n == section_name)
        .unwrap_or_else(|| {
            sections.push((section_name.to_owned(), BTreeMap::new()));
            sections.len() - 1
        });
    let section = &mut sections[index].1;
    for (key, value) in entries {
        section.insert((*key).to_owned(), value.clone());
    }
    let mut text = String::new();
    for (name, entries) in &sections {
        if !text.is_empty() {
            text.push('\n');
        }
        let _ = writeln!(text, "[{name}]");
        for (key, value) in entries {
            let _ = writeln!(text, "{key} = {value}");
        }
    }
    std::fs::create_dir_all(paths::home())?;
    std::fs::write(paths::config_file(), text)
}
