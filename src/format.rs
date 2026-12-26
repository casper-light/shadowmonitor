//! Human-readable sizes, rates, and durations.

pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} {}", UNITS[0])
    } else if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

pub fn rate(bps: f64) -> String {
    if !bps.is_finite() || bps < 0.0 {
        return "—".to_string();
    }
    format!("{}/s", bytes(bps.round() as u64))
}

/// `used / total` when both ends are known. A known used value with no total
/// is still shown, which is the Intel shared-memory case.
pub fn memory_pair(used: Option<u64>, total: Option<u64>) -> String {
    match (used, total) {
        (Some(used), Some(total)) => format!("{} / {}", bytes(used), bytes(total)),
        (Some(used), None) => bytes(used),
        (None, Some(total)) => bytes(total),
        (None, None) => "—".to_string(),
    }
}

pub fn percent(value: f32) -> String {
    if !value.is_finite() {
        return "—".to_string();
    }
    format!("{value:.1}%")
}

pub fn uptime(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

pub fn format_unix(secs: u64) -> String {
    if secs == 0 {
        return "—".to_string();
    }
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let clock = secs as libc::time_t;
    if unsafe { libc::localtime_r(&clock, &mut tm) }.is_null() {
        return "—".to_string();
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min
    )
}

pub fn state_label(state: char) -> &'static str {
    match state {
        'R' => "Running",
        'S' => "Sleeping",
        'D' => "Disk sleep",
        'Z' => "Zombie",
        'T' => "Stopped",
        't' => "Tracing",
        'I' => "Idle",
        'X' => "Dead",
        'P' => "Parked",
        _ => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_bytes_and_rates() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1024), "1.0 KB");
        assert_eq!(bytes(1536), "1.5 KB");
        assert_eq!(rate(2_621_440.0), "2.5 MB/s");
    }

    #[test]
    fn formats_uptime() {
        assert_eq!(uptime(59), "0m");
        assert_eq!(uptime(125), "2m");
        assert_eq!(uptime(3_700), "1h 1m");
        assert_eq!(uptime(90_000), "1d 1h");
    }
}
