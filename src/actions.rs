//! Process and service actions.
//!
//! A signal is sent only after the process start time still matches the row
//! the user selected, so a recycled PID is not signaled. Unit names are
//! checked before they are passed to `systemctl`.

use std::fs;
use std::io::Error;
use std::path::Path;
use std::process::Command;

use crate::parse::{parse_proc_stat, validate_unit_name};

pub fn signal_if_same_process(pid: i32, start_ticks: u64, signal: i32) -> Result<(), String> {
    if pid <= 1 {
        return Err("PID 1 is not a target ShadowMonitor will signal.".into());
    }
    if pid == std::process::id() as i32 {
        return Err("ShadowMonitor will not signal its own process.".into());
    }
    let current = read_start_ticks(pid)?;
    if current != start_ticks {
        return Err("That process has already exited, or its PID was reused.".into());
    }
    let rc = unsafe { libc::kill(pid, signal) };
    if rc == 0 {
        Ok(())
    } else {
        Err(Error::last_os_error().to_string())
    }
}

pub fn renice_if_same_process(pid: i32, start_ticks: u64, nice: i32) -> Result<(), String> {
    if !(-20..=19).contains(&nice) {
        return Err("Nice values must be between -20 and 19.".into());
    }
    if pid <= 1 {
        return Err("PID 1 is not a target ShadowMonitor will renice.".into());
    }
    let current = read_start_ticks(pid)?;
    if current != start_ticks {
        return Err("That process has already exited, or its PID was reused.".into());
    }
    let rc = unsafe { libc::setpriority(libc::PRIO_PROCESS, pid as libc::id_t, nice) };
    if rc == 0 {
        Ok(())
    } else {
        Err(Error::last_os_error().to_string())
    }
}

pub fn read_start_ticks(pid: i32) -> Result<u64, String> {
    let text = fs::read_to_string(format!("/proc/{pid}/stat")).map_err(|_| {
        "That process has already exited.".to_string()
    })?;
    parse_proc_stat(&text)
        .map(|raw| raw.start_ticks)
        .ok_or_else(|| "Could not read the process start time.".to_string())
}

pub fn systemctl(user_unit: bool, verb: &str, unit: &str) -> Result<(), String> {
    if !matches!(verb, "start" | "stop" | "restart") {
        return Err("Unsupported service action.".into());
    }
    if !validate_unit_name(unit) {
        return Err("That unit name is not usable.".into());
    }
    if !user_unit && is_protected_unit(unit) && verb != "restart" {
        return Err(format!("{unit} keeps the session running. ShadowMonitor will not {verb} it."));
    }
    let mut command = Command::new("systemctl");
    if user_unit {
        command.arg("--user");
    }
    command.args([verb, unit]);
    let output = command.output().map_err(|err| {
        format!("Could not run systemctl ({err}). Install systemd and make sure it is on PATH.")
    })?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let message = format!("{stderr}{stdout}").trim().to_string();
        if message.is_empty() {
            Err(format!("systemctl {verb} {unit} failed."))
        } else {
            Err(message)
        }
    }
}

fn is_protected_unit(unit: &str) -> bool {
    const PROTECTED: &[&str] = &[
        "systemd-journald.service",
        "systemd-logind.service",
        "systemd-udevd.service",
        "systemd-userdbd.service",
        "dbus.service",
        "dbus-broker.service",
        "polkit.service",
        "systemd-oomd.service",
    ];
    PROTECTED.contains(&unit)
}

#[derive(Clone, Debug)]
pub struct FileUser {
    pub pid: i32,
    pub name: String,
    pub via: String,
    pub target: String,
}

/// Processes that have `path` open as a file descriptor or mapped into memory.
pub fn find_file_users(path: &Path) -> Result<Vec<FileUser>, String> {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let needle = canonical.to_string_lossy().to_string();
    if needle.is_empty() || needle == "/" {
        return Err("Pick a file or a directory below the root.".into());
    }
    let mut found = Vec::new();
    let entries = fs::read_dir("/proc").map_err(|err| err.to_string())?;
    for entry in entries.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        let name = process_name(pid);
        scan_fds(pid, &name, &needle, &mut found);
        if found.len() < 400 {
            scan_maps(pid, &name, &needle, &mut found);
        }
        if found.len() >= 500 {
            break;
        }
    }
    found.sort_by(|a, b| a.pid.cmp(&b.pid).then(a.target.cmp(&b.target)));
    found.dedup_by(|a, b| a.pid == b.pid && a.target == b.target && a.via == b.via);
    Ok(found)
}

fn process_name(pid: i32) -> String {
    let text = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    parse_proc_stat(&text)
        .map(|raw| raw.comm)
        .unwrap_or_else(|| pid.to_string())
}

fn scan_fds(pid: i32, name: &str, needle: &str, found: &mut Vec<FileUser>) {
    let Ok(dir) = fs::read_dir(format!("/proc/{pid}/fd")) else {
        return;
    };
    for (count, fd) in dir.flatten().enumerate() {
        if count > 4096 {
            break;
        }
        let Ok(target) = fs::read_link(fd.path()) else {
            continue;
        };
        let text = target.to_string_lossy();
        let text = text.strip_suffix(" (deleted)").unwrap_or(&text);
        if path_hits(text, needle) {
            found.push(FileUser {
                pid,
                name: name.to_string(),
                via: "fd".to_string(),
                target: text.to_string(),
            });
        }
    }
}

fn scan_maps(pid: i32, name: &str, needle: &str, found: &mut Vec<FileUser>) {
    let Ok(text) = fs::read_to_string(format!("/proc/{pid}/maps")) else {
        return;
    };
    for line in text.lines() {
        let Some(path) = map_path(line) else {
            continue;
        };
        if path_hits(path, needle) {
            found.push(FileUser {
                pid,
                name: name.to_string(),
                via: "map".to_string(),
                target: path.to_string(),
            });
        }
    }
}

fn map_path(line: &str) -> Option<&str> {
    let mut parts = line.split_whitespace();
    let _addr = parts.next()?;
    let _perm = parts.next()?;
    let _offset = parts.next()?;
    let _dev = parts.next()?;
    let _inode = parts.next()?;
    let path = parts.next()?;
    if path.starts_with('[') || path.starts_with('(') {
        return None;
    }
    Some(path)
}

fn path_hits(candidate: &str, needle: &str) -> bool {
    candidate == needle || candidate.strip_suffix(" (deleted)").is_some_and(|c| c == needle) || {
        let prefix = format!("{needle}/");
        candidate.starts_with(&prefix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_hit_matches_children_only() {
        assert!(path_hits("/tmp/demo/file", "/tmp/demo"));
        assert!(path_hits("/tmp/demo", "/tmp/demo"));
        assert!(!path_hits("/tmp/demonstration", "/tmp/demo"));
        assert!(!path_hits("/tmp/demo2", "/tmp/demo"));
    }

    #[test]
    fn refuses_pid_one_without_signaling() {
        let err = signal_if_same_process(1, 0, libc::SIGTERM).unwrap_err();
        assert!(err.contains("PID 1"));
    }

    #[test]
    fn refuses_protected_units_without_systemctl() {
        let err = systemctl(false, "stop", "systemd-logind.service").unwrap_err();
        assert!(err.contains("systemd-logind.service"));
        assert!(err.contains("will not stop"));
        let err = systemctl(false, "start", "dbus.service").unwrap_err();
        assert!(err.contains("will not start"));
        let err = systemctl(false, "disable", "systemd-logind.service").unwrap_err();
        assert!(err.contains("Unsupported"));
        let err = systemctl(false, "stop", "not a unit").unwrap_err();
        assert!(err.contains("not usable"));
        let err = systemctl(true, "stop", "../evil.service").unwrap_err();
        assert!(err.contains("not usable"));
    }
}
