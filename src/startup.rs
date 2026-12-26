//! XDG autostart entries. A user file with the same name replaces the system
//! file entirely, so disabling a system entry copies it into the user directory
//! before setting `Hidden=true`.

use std::fs;
use std::path::{Path, PathBuf};

use crate::model::StartupRow;
use crate::parse::validate_desktop_name;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopEntry {
    pub name: String,
    pub exec: String,
    pub hidden: bool,
}

pub fn parse_desktop(text: &str) -> Option<DesktopEntry> {
    let mut in_entry = false;
    let mut name = None;
    let mut exec = None;
    let mut hidden = false;
    let mut gnome_enabled: Option<bool> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_entry = line.eq_ignore_ascii_case("[Desktop Entry]");
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "Name" if name.is_none() => name = Some(value.to_string()),
            "Exec" if exec.is_none() => exec = Some(value.to_string()),
            "Hidden" => hidden = value.eq_ignore_ascii_case("true"),
            "X-GNOME-Autostart-enabled" => gnome_enabled = Some(!value.eq_ignore_ascii_case("false")),
            _ => {}
        }
    }
    let name = name.unwrap_or_else(|| "Unnamed".to_string());
    if name.is_empty() {
        return None;
    }
    let disabled = hidden || gnome_enabled == Some(false);
    Some(DesktopEntry {
        name,
        exec: exec.unwrap_or_default(),
        hidden: disabled,
    })
}

/// Rewrite `Hidden` and `X-GNOME-Autostart-enabled` inside `[Desktop Entry]`.
pub fn set_hidden_key(text: &str, hidden: bool) -> String {
    let hidden_line = if hidden { "Hidden=true" } else { "Hidden=false" };
    let gnome_line = if hidden {
        "X-GNOME-Autostart-enabled=false"
    } else {
        "X-GNOME-Autostart-enabled=true"
    };
    let mut out = String::new();
    let mut in_entry = false;
    let mut saw_header = false;
    let mut wrote_hidden = false;
    let mut wrote_gnome = false;
    let mut inserted = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            if in_entry && !inserted {
                push_missing(&mut out, wrote_hidden, wrote_gnome, hidden_line, gnome_line);
                inserted = true;
            }
            in_entry = trimmed.eq_ignore_ascii_case("[Desktop Entry]");
            if in_entry {
                saw_header = true;
            }
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if in_entry && trimmed.starts_with("Hidden=") {
            out.push_str(hidden_line);
            out.push('\n');
            wrote_hidden = true;
            continue;
        }
        if in_entry && trimmed.starts_with("X-GNOME-Autostart-enabled=") {
            out.push_str(gnome_line);
            out.push('\n');
            wrote_gnome = true;
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    if in_entry && !inserted {
        push_missing(&mut out, wrote_hidden, wrote_gnome, hidden_line, gnome_line);
        inserted = true;
    }
    if !saw_header {
        out.push_str("[Desktop Entry]\n");
        out.push_str(hidden_line);
        out.push('\n');
        out.push_str(gnome_line);
        out.push('\n');
    } else if !inserted {
        push_missing(&mut out, wrote_hidden, wrote_gnome, hidden_line, gnome_line);
    }
    out
}

fn push_missing(out: &mut String, wrote_hidden: bool, wrote_gnome: bool, hidden_line: &str, gnome_line: &str) {
    if !wrote_hidden {
        out.push_str(hidden_line);
        out.push('\n');
    }
    if !wrote_gnome {
        out.push_str(gnome_line);
        out.push('\n');
    }
}

pub fn collect_startup() -> Vec<StartupRow> {
    let mut by_file: Vec<(String, StartupRow)> = Vec::new();
    for (dir, user) in autostart_dirs() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !validate_desktop_name(file_name) {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let Some(parsed) = parse_desktop(&text) else {
                continue;
            };
            let row = StartupRow {
                name: parsed.name,
                exec: parsed.exec,
                file_name: file_name.to_string(),
                hidden: parsed.hidden,
                source: if user { "User".to_string() } else { "System".to_string() },
            };
            if let Some(existing) = by_file.iter_mut().find(|(name, _)| name == file_name) {
                existing.1 = row;
            } else {
                by_file.push((file_name.to_string(), row));
            }
        }
    }
    let mut rows: Vec<_> = by_file.into_iter().map(|(_, row)| row).collect();
    rows.sort_by_key(|a| a.name.to_lowercase());
    rows
}

pub fn set_startup_enabled(file_name: &str, enabled: bool) -> Result<(), String> {
    if !validate_desktop_name(file_name) {
        return Err("That startup file name is not usable.".into());
    }
    let user_dir = user_autostart_dir()?;
    fs::create_dir_all(&user_dir).map_err(|err| err.to_string())?;
    let dest = user_dir.join(file_name);
    if !dest.exists() {
        let Some(source) = find_system_desktop(file_name) else {
            return Err("That startup file is no longer on disk.".into());
        };
        fs::copy(&source, &dest).map_err(|err| err.to_string())?;
    }
    let text = fs::read_to_string(&dest).map_err(|err| err.to_string())?;
    let updated = set_hidden_key(&text, !enabled);
    let tmp = dest.with_extension("desktop.tmp");
    fs::write(&tmp, updated).map_err(|err| err.to_string())?;
    fs::rename(&tmp, &dest).map_err(|err| err.to_string())?;
    Ok(())
}

fn find_system_desktop(file_name: &str) -> Option<PathBuf> {
    for (dir, user) in autostart_dirs() {
        if user {
            continue;
        }
        let path = dir.join(file_name);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

fn user_autostart_dir() -> Result<PathBuf, String> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Ok(PathBuf::from(xdg).join("autostart"));
        }
    }
    let home = std::env::var("HOME").map_err(|_| "HOME is not set.".to_string())?;
    Ok(PathBuf::from(home).join(".config").join("autostart"))
}

fn autostart_dirs() -> Vec<(PathBuf, bool)> {
    let mut dirs = Vec::new();
    if let Ok(xdg) = std::env::var("XDG_CONFIG_DIRS") {
        for part in xdg.split(':').filter(|part| !part.is_empty()) {
            dirs.push((Path::new(part).join("autostart"), false));
        }
    }
    if dirs.is_empty() {
        dirs.push((PathBuf::from("/etc/xdg/autostart"), false));
    }
    if let Ok(user) = user_autostart_dir() {
        dirs.push((user, true));
    }
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_toggles_hidden() {
        let text = "[Desktop Entry]\nName=Example\nExec=/usr/bin/example --flag\nHidden=false\n";
        let entry = parse_desktop(text).unwrap();
        assert_eq!(entry.name, "Example");
        assert!(!entry.hidden);
        let hidden = set_hidden_key(text, true);
        assert!(hidden.contains("Hidden=true"));
        assert!(hidden.contains("X-GNOME-Autostart-enabled=false"));
        assert!(parse_desktop(&hidden).unwrap().hidden);
        let shown = set_hidden_key(&hidden, false);
        assert!(!parse_desktop(&shown).unwrap().hidden);
        assert!(shown.contains("Name=Example"));
        assert!(shown.contains("Exec=/usr/bin/example --flag"));
    }

    #[test]
    fn inserts_keys_when_missing() {
        let text = "[Desktop Entry]\nName=Only\n";
        let hidden = set_hidden_key(text, true);
        let entry = parse_desktop(&hidden).unwrap();
        assert!(entry.hidden);
        assert_eq!(entry.name, "Only");
    }
}
