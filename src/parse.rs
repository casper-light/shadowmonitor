//! Parsers for `/proc` text. These stay free of I/O so they can be tested
//! with fixed fixtures.

use std::collections::HashMap;
use std::net::Ipv6Addr;

/// Engine buckets shared by per-process fdinfo and the device total.
/// 0 render, 1 copy, 2 video-enhance, 3 compute, 4 encode, 5 video/decode, 6 other.
pub const GPU_ENGINES: usize = 8;

pub const ENGINE_NAMES: [&str; GPU_ENGINES] = [
    "Render",
    "Copy",
    "Video enhance",
    "Compute",
    "Encode",
    "Video",
    "Other",
    "Reserved",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuTimes {
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
}

impl CpuTimes {
    pub fn total(self) -> u64 {
        self.user
            + self.nice
            + self.system
            + self.idle
            + self.iowait
            + self.irq
            + self.softirq
            + self.steal
    }

    pub fn idle_all(self) -> u64 {
        self.idle + self.iowait
    }
}

/// Busy time as a percentage. `previous` and `now` are two readings of the same CPU line.
pub fn cpu_util(previous: CpuTimes, now: CpuTimes) -> f32 {
    let total = now.total().saturating_sub(previous.total());
    let idle = now.idle_all().saturating_sub(previous.idle_all());
    if total == 0 {
        0.0
    } else {
        (100.0 * (total - idle) as f64 / total as f64) as f32
    }
}

pub fn parse_cpu_line(line: &str) -> Option<(&str, CpuTimes)> {
    let mut parts = line.split_whitespace();
    let name = parts.next()?;
    if !name.starts_with("cpu") {
        return None;
    }
    let nums: Vec<u64> = parts.filter_map(|part| part.parse().ok()).collect();
    if nums.len() < 4 {
        return None;
    }
    let at = |index: usize| nums.get(index).copied().unwrap_or(0);
    Some((
        name,
        CpuTimes {
            user: at(0),
            nice: at(1),
            system: at(2),
            idle: at(3),
            iowait: at(4),
            irq: at(5),
            softirq: at(6),
            steal: at(7),
        },
    ))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawStat {
    pub pid: i32,
    pub comm: String,
    pub state: char,
    pub ppid: i32,
    pub utime: u64,
    pub stime: u64,
    pub nice: i32,
    pub threads: i32,
    pub start_ticks: u64,
    pub vsize: u64,
    pub rss_pages: u64,
}

/// `/proc/<pid>/stat`. `comm` may contain spaces and parentheses, so it is the
/// span between the first `(` and the last `)`.
pub fn parse_proc_stat(text: &str) -> Option<RawStat> {
    let text = text.trim_end_matches(['\n', '\r']);
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close < open {
        return None;
    }
    let pid = text[..open].trim().parse().ok()?;
    let comm = text[open + 1..close].to_string();
    let rest: Vec<&str> = text[close + 1..].split_whitespace().collect();
    if rest.len() < 22 {
        return None;
    }
    Some(RawStat {
        pid,
        comm,
        state: rest[0].chars().next()?,
        ppid: rest[1].parse().ok()?,
        utime: rest[11].parse().ok()?,
        stime: rest[12].parse().ok()?,
        nice: rest[16].parse().ok()?,
        threads: rest[17].parse().ok()?,
        start_ticks: rest[19].parse().ok()?,
        vsize: rest[20].parse().ok()?,
        rss_pages: rest[21].parse().ok()?,
    })
}

pub fn display_name(comm: &str, cmdline: &str) -> String {
    let argv0 = cmdline.split_whitespace().next().unwrap_or("");
    if argv0.is_empty() {
        return if comm.is_empty() {
            "unknown".to_string()
        } else {
            comm.to_string()
        };
    }
    let base = argv0.rsplit('/').next().unwrap_or(argv0);
    if base.is_empty() {
        comm.to_string()
    } else {
        base.to_string()
    }
}

/// Whole-disk names only, so a partition is not added on top of its disk.
pub fn is_whole_disk(name: &str) -> bool {
    if let Some(rest) = name.strip_prefix("nvme") {
        return rest.contains('n') && !rest.contains('p') && rest.chars().any(|c| c.is_ascii_digit());
    }
    if let Some(rest) = name.strip_prefix("mmcblk") {
        return !rest.is_empty() && !rest.contains('p');
    }
    for prefix in ["sd", "vd", "hd", "xvd"] {
        if let Some(rest) = name.strip_prefix(prefix) {
            return !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphabetic());
        }
    }
    false
}

pub fn parse_diskstats_line(line: &str) -> Option<(&str, u64, u64)> {
    let mut parts = line.split_whitespace();
    let _major = parts.next()?;
    let _minor = parts.next()?;
    let name = parts.next()?;
    let nums: Vec<u64> = parts.filter_map(|part| part.parse().ok()).collect();
    if nums.len() < 7 {
        return None;
    }
    // read sectors, write sectors
    Some((name, nums[2], nums[6]))
}

/// A real link the user is using. Loopback and interfaces with no carrier
/// (an unplugged Ethernet port, for example) are not connections.
pub fn iface_connected(name: &str, operstate: &str, carrier: Option<&str>) -> bool {
    if name.is_empty() || name == "lo" {
        return false;
    }
    let oper = operstate.trim();
    if matches!(oper, "down" | "notpresent" | "lowerlayerdown") {
        return false;
    }
    match carrier.map(str::trim) {
        Some("1") => true,
        Some("0") => false,
        _ => oper == "up",
    }
}

pub fn parse_netdev_line(line: &str) -> Option<(&str, u64, u64)> {
    let (name, rest) = line.split_once(':')?;
    let name = name.trim();
    if name.is_empty() || name == "face" {
        return None;
    }
    let nums: Vec<u64> = rest.split_whitespace().filter_map(|part| part.parse().ok()).collect();
    if nums.len() < 9 {
        return None;
    }
    Some((name, nums[0], nums[8]))
}

pub fn parse_meminfo_kb(text: &str, key: &str) -> u64 {
    let prefix = if key.ends_with(':') {
        key.to_string()
    } else {
        format!("{key}:")
    };
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix(&prefix) {
            return rest
                .split_whitespace()
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
        }
    }
    0
}

pub fn parse_psi_avg10(text: &str) -> f32 {
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("some") {
            for token in rest.split_whitespace() {
                if let Some(value) = token.strip_prefix("avg10=") {
                    return value.parse().unwrap_or(0.0);
                }
            }
        }
    }
    0.0
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SockAddr {
    pub ip: String,
    pub port: u16,
}

/// Address field from `/proc/net/tcp` or `tcp6`. The kernel prints each 32-bit
/// word in host byte order, little-endian on x86_64.
pub fn parse_proc_addr(field: &str) -> Option<SockAddr> {
    let (ip_hex, port_hex) = field.split_once(':')?;
    let port = u16::from_str_radix(port_hex, 16).ok()?;
    let ip = if ip_hex.len() == 8 {
        decode_ipv4_word(ip_hex)?
    } else if ip_hex.len() == 32 {
        let mut bytes = [0u8; 16];
        for index in 0..4 {
            let word = &ip_hex[index * 8..index * 8 + 8];
            let decoded = decode_ipv4_octets(word)?;
            bytes[index * 4..index * 4 + 4].copy_from_slice(&decoded);
        }
        Ipv6Addr::from(bytes).to_string()
    } else {
        return None;
    };
    Some(SockAddr { ip, port })
}

fn decode_ipv4_word(word: &str) -> Option<String> {
    let octets = decode_ipv4_octets(word)?;
    Some(format!("{}.{}.{}.{}", octets[0], octets[1], octets[2], octets[3]))
}

fn decode_ipv4_octets(word: &str) -> Option<[u8; 4]> {
    if word.len() != 8 {
        return None;
    }
    Some([
        u8::from_str_radix(&word[6..8], 16).ok()?,
        u8::from_str_radix(&word[4..6], 16).ok()?,
        u8::from_str_radix(&word[2..4], 16).ok()?,
        u8::from_str_radix(&word[0..2], 16).ok()?,
    ])
}

pub fn tcp_state_name(code: &str) -> &'static str {
    match code {
        "01" => "ESTABLISHED",
        "02" => "SYN_SENT",
        "03" => "SYN_RECV",
        "04" => "FIN_WAIT1",
        "05" => "FIN_WAIT2",
        "06" => "TIME_WAIT",
        "07" => "CLOSE",
        "08" => "CLOSE_WAIT",
        "09" => "LAST_ACK",
        "0A" => "LISTEN",
        "0B" => "CLOSING",
        _ => "UNKNOWN",
    }
}

pub fn format_endpoint(ip: &str, port: u16) -> String {
    if ip.contains(':') {
        format!("[{ip}]:{port}")
    } else {
        format!("{ip}:{port}")
    }
}

/// One socket row from `/proc/net/{tcp,tcp6,udp,udp6}` after the header.
pub fn parse_socket_line(line: &str, proto: &str) -> Option<ParsedSocket> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 10 || !parts[0].ends_with(':') {
        return None;
    }
    let local = parse_proc_addr(parts[1])?;
    let remote = parse_proc_addr(parts[2])?;
    let state_code = parts[3];
    let uid: u32 = parts[7].parse().ok()?;
    let inode: u64 = parts[9].parse().ok()?;
    let udp = proto.starts_with("UDP");
    let state = if udp && state_code == "07" {
        "UNCONN"
    } else if udp && state_code == "01" {
        "ESTABLISHED"
    } else {
        tcp_state_name(state_code)
    };
    let listening = state == "LISTEN";
    let remote_text = if listening { "*".to_string() } else { format_endpoint(&remote.ip, remote.port) };
    Some(ParsedSocket {
        local: format_endpoint(&local.ip, local.port),
        remote: remote_text,
        state: state.to_string(),
        uid,
        inode,
        local_port: local.port,
        remote_port: remote.port,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedSocket {
    pub local: String,
    pub remote: String,
    pub state: String,
    pub uid: u32,
    pub inode: u64,
    pub local_port: u16,
    pub remote_port: u16,
}

pub fn parse_loadavg(text: &str) -> Option<[f64; 3]> {
    let mut parts = text.split_whitespace();
    Some([
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ])
}

pub fn validate_unit_name(unit: &str) -> bool {
    let mut chars = unit.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '.' | '_' | '-' | ':' | '\\'))
        && unit.ends_with(".service")
        && unit.len() <= 256
}

pub fn validate_desktop_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 256
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && name.ends_with(".desktop")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@'))
}

/// Map a DRM fdinfo engine name onto a bucket that can run at the same time
/// as the others. Video and video-enhance stay apart so the busiest one wins.
pub fn engine_slot(name: &str) -> usize {
    let n = name.to_ascii_lowercase();
    if n.contains("render") || n.contains("gfx") || n == "graphics" || n.contains("3d") {
        0
    } else if n.contains("copy") || n.contains("dma") || n.contains("blit") {
        1
    } else if n.contains("enhance") {
        2
    } else if n.contains("compute") {
        3
    } else if n.contains("enc") {
        4
    } else if n.contains("dec") || n.contains("video") {
        5
    } else {
        6
    }
}

pub fn engine_percents(delta_ns: &[u64; GPU_ENGINES], dt: f64) -> [f32; GPU_ENGINES] {
    let mut out = [0.0; GPU_ENGINES];
    if !dt.is_finite() || dt <= 0.0 {
        return out;
    }
    for (index, delta) in delta_ns.iter().enumerate() {
        let pct = (*delta as f64 / 1_000_000_000.0) / dt * 100.0;
        out[index] = pct.clamp(0.0, 100.0) as f32;
    }
    out
}

pub fn busiest_engine(percents: &[f32; GPU_ENGINES]) -> f32 {
    percents.iter().copied().fold(0.0, f32::max)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrmClient {
    pub pdev: String,
    pub client_id: Option<u64>,
    pub engines_ns: [u64; GPU_ENGINES],
    pub resident: u64,
}

/// One DRM file descriptor's `fdinfo`. Memory lines are KiB when the unit is
/// omitted, which is how i915 prints a zero-sized region.
pub fn parse_drm_fdinfo(text: &str) -> Option<DrmClient> {
    let has_resident = text.lines().any(|line| {
        line.split_once(':')
            .is_some_and(|(key, _)| key.trim().starts_with("drm-resident-"))
    });
    let mut pdev = None;
    let mut client_id = None;
    let mut engines = [0u64; GPU_ENGINES];
    let mut resident = 0u64;
    let mut saw = false;
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if key == "drm-pdev" {
            if !value.is_empty() {
                pdev = Some(value.to_string());
                saw = true;
            }
        } else if key == "drm-client-id" {
            client_id = value.parse().ok();
            saw = true;
        } else if let Some(name) = key.strip_prefix("drm-engine-") {
            if name.starts_with("capacity-") {
                continue;
            }
            let mut parts = value.split_whitespace();
            let Some(ns) = parts.next().and_then(|token| token.parse::<u64>().ok()) else {
                continue;
            };
            if parts.next() != Some("ns") {
                continue;
            }
            let slot = engine_slot(name);
            engines[slot] = engines[slot].saturating_add(ns);
            saw = true;
        } else if has_resident {
            if key.starts_with("drm-resident-") {
                if let Some(bytes) = parse_drm_mem(value) {
                    resident = resident.saturating_add(bytes);
                    saw = true;
                }
            }
        } else if key.starts_with("drm-memory-") {
            if let Some(bytes) = parse_drm_mem(value) {
                resident = resident.saturating_add(bytes);
                saw = true;
            }
        }
    }
    if !saw {
        return None;
    }
    Some(DrmClient {
        pdev: pdev.unwrap_or_else(|| "unknown".into()),
        client_id,
        engines_ns: engines,
        resident,
    })
}

fn parse_drm_mem(value: &str) -> Option<u64> {
    let mut parts = value.split_whitespace();
    let amount: u64 = parts.next()?.parse().ok()?;
    let unit = parts.next().unwrap_or("KiB");
    let scale: u64 = match unit {
        "B" => 1,
        "KiB" | "kB" | "KB" => 1024,
        "MiB" | "MB" => 1024 * 1024,
        "GiB" | "GB" => 1024 * 1024 * 1024,
        _ => return None,
    };
    Some(amount.saturating_mul(scale))
}

/// Sum `bytes_sent` and `bytes_received` from `ss -tuanip` onto each owning pid.
/// A socket shared by two processes counts in full for each of them.
pub fn parse_ss_byte_totals(text: &str) -> HashMap<i32, u64> {
    let mut totals: HashMap<i32, u64> = HashMap::new();
    let mut pids: Vec<i32> = Vec::new();
    let mut counted = false;
    for line in text.lines() {
        if line.starts_with('\t') || line.starts_with(' ') {
            if !counted {
                if let Some(bytes) = socket_byte_total(line) {
                    for pid in &pids {
                        let entry = totals.entry(*pid).or_insert(0);
                        *entry = entry.saturating_add(bytes);
                    }
                    counted = true;
                }
            }
            continue;
        }
        pids.clear();
        counted = false;
        if line.contains("pid=") {
            pids = pids_from_ss(line);
        }
    }
    totals
}

fn socket_byte_total(line: &str) -> Option<u64> {
    let sent = ss_field(line, "bytes_sent:");
    let recv = ss_field(line, "bytes_received:");
    if sent.is_none() && recv.is_none() {
        return None;
    }
    Some(sent.unwrap_or(0).saturating_add(recv.unwrap_or(0)))
}

fn ss_field(line: &str, key: &str) -> Option<u64> {
    let rest = line.split(key).nth(1)?;
    let digits: String = rest
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

fn pids_from_ss(line: &str) -> Vec<i32> {
    let mut pids = Vec::new();
    let mut rest = line;
    while let Some(index) = rest.find("pid=") {
        rest = &rest[index + 4..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(pid) = digits.parse::<i32>() {
            if pid > 0 && !pids.contains(&pid) {
                pids.push(pid);
            }
        }
        if digits.is_empty() {
            break;
        }
    }
    pids
}

pub fn parse_smaps_rollup_pss_kb(text: &str) -> Option<u64> {
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Pss:") {
            return rest.split_whitespace().next()?.parse().ok();
        }
    }
    None
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedSwap {
    pub name: String,
    pub kind: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub is_zram: bool,
}

pub fn parse_swaps(text: &str) -> Vec<ParsedSwap> {
    let mut swaps = Vec::new();
    for line in text.lines().skip(1) {
        let mut parts = line.split_whitespace();
        let (Some(name), Some(kind), Some(size_kb), Some(used_kb)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Ok(size_kb) = size_kb.parse::<u64>() else {
            continue;
        };
        let Ok(used_kb) = used_kb.parse::<u64>() else {
            continue;
        };
        let is_zram = name.contains("zram");
        swaps.push(ParsedSwap {
            name: name.to_string(),
            kind: kind.to_string(),
            total_bytes: size_kb.saturating_mul(1024),
            used_bytes: used_kb.saturating_mul(1024),
            is_zram,
        });
    }
    swaps
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedMount {
    pub source: String,
    pub mount: String,
    pub fstype: String,
}

/// Real block/network filesystems from `/proc/mounts`, deduplicated by source.
pub fn parse_real_mounts(text: &str) -> Vec<ParsedMount> {
    const SKIP_FS: &[&str] = &[
        "proc",
        "sysfs",
        "devtmpfs",
        "devpts",
        "tmpfs",
        "securityfs",
        "cgroup",
        "cgroup2",
        "pstore",
        "efivarfs",
        "bpf",
        "tracefs",
        "debugfs",
        "hugetlbfs",
        "mqueue",
        "configfs",
        "fusectl",
        "autofs",
        "overlay",
        "squashfs",
        "nsfs",
        "ramfs",
        "binfmt_misc",
        "fuse.portal",
        "fuse.gvfsd-fuse",
    ];
    let mut out = Vec::new();
    let mut seen_mounts = Vec::new();
    let mut seen_sources = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(source), Some(mount), Some(fstype)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if SKIP_FS.contains(&fstype) {
            continue;
        }
        if !source.starts_with('/') {
            continue;
        }
        if source.starts_with("/dev/loop") {
            continue;
        }
        let mount = unescape_mount(mount);
        if mount.starts_with("/boot/efi") && mount.len() > 9 {
            continue;
        }
        if seen_mounts.contains(&mount) {
            continue;
        }
        // Keep distinct subvolume mounts like / and /home only if mountpoint differs from source root;
        // deduplicate identical bind mounts onto the same source unless it's a btrfs root/home split.
        if fstype != "btrfs" && seen_sources.contains(&source.to_string()) {
            continue;
        }
        if fstype == "btrfs" && !matches!(mount.as_str(), "/" | "/home" | "/var" | "/var/log" | "/.snapshots") && seen_sources.contains(&source.to_string()) {
            continue;
        }
        seen_mounts.push(mount.clone());
        seen_sources.push(source.to_string());
        out.push(ParsedMount {
            source: source.to_string(),
            mount,
            fstype: fstype.to_string(),
        });
    }
    out.sort_by(|a, b| a.mount.cmp(&b.mount));
    out
}

fn unescape_mount(input: &str) -> String {
    input
        .replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

/// Parse `ip -o addr show` lines into `(iface, [cidr...])`.
pub fn parse_ip_addrs(text: &str) -> HashMap<String, Vec<String>> {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        let iface = parts[1];
        let family = parts[2];
        if !matches!(family, "inet" | "inet6") {
            continue;
        }
        let addr = parts[3];
        if addr.starts_with("127.") || addr.starts_with("::1") || addr.starts_with("fe80:") {
            continue;
        }
        let entry = map.entry(iface.to_string()).or_default();
        if !entry.contains(&addr.to_string()) {
            entry.push(addr.to_string());
        }
    }
    map
}

/// Parse a CPU list string such as `"0-3,6,8-9"` into sorted unique CPU indices.
pub fn parse_cpulist(text: &str) -> Result<Vec<usize>, String> {
    let mut out = Vec::new();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("Enter at least one CPU core (e.g. 0-3 or 0,2).".into());
    }
    for part in trimmed.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((start, end)) = part.split_once('-') {
            let s: usize = start.trim().parse().map_err(|_| format!("Invalid CPU index: {start}"))?;
            let e: usize = end.trim().parse().map_err(|_| format!("Invalid CPU index: {end}"))?;
            if s > e || e >= 1024 {
                return Err(format!("Invalid CPU range: {part}"));
            }
            for cpu in s..=e {
                if !out.contains(&cpu) {
                    out.push(cpu);
                }
            }
        } else {
            let cpu: usize = part.parse().map_err(|_| format!("Invalid CPU index: {part}"))?;
            if cpu >= 1024 {
                return Err(format!("CPU index out of range: {cpu}"));
            }
            if !out.contains(&cpu) {
                out.push(cpu);
            }
        }
    }
    if out.is_empty() {
        return Err("Enter at least one CPU core.".into());
    }
    out.sort_unstable();
    Ok(out)
}

/// Format sorted CPU indices compactly as `"0-3,6,8-9"`.
pub fn format_cpulist(cpus: &[usize]) -> String {
    if cpus.is_empty() {
        return String::new();
    }
    let mut sorted = cpus.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut ranges = Vec::new();
    let mut start = sorted[0];
    let mut end = start;
    for &cpu in &sorted[1..] {
        if cpu == end + 1 {
            end = cpu;
        } else {
            ranges.push(if start == end {
                start.to_string()
            } else {
                format!("{start}-{end}")
            });
            start = cpu;
            end = cpu;
        }
    }
    ranges.push(if start == end {
        start.to_string()
    } else {
        format!("{start}-{end}")
    });
    ranges.join(",")
}

pub fn shorten_cgroup(text: &str) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    let path = line.rsplit_once(':').map(|(_, rest)| rest).unwrap_or(line);
    if path.is_empty() {
        "—".to_string()
    } else {
        path.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or(path).to_string()
    }
}

pub fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cpu_and_util() {
        let (_, prev) = parse_cpu_line("cpu  100 0 50 850 0 0 0 0 0 0").unwrap();
        let (_, now) = parse_cpu_line("cpu  150 0 80 870 0 0 0 0 0 0").unwrap();
        let util = cpu_util(prev, now);
        // delta total = 100, delta idle = 20, busy = 80
        assert!((util - 80.0).abs() < 0.01, "{util}");
    }

    #[test]
    fn parses_stat_with_spaces_in_comm() {
        let text = "42 (my app) S 1 42 42 0 -1 4194560 10 0 0 0 5 7 0 0 20 0 3 0 99 4096 12 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n";
        let raw = parse_proc_stat(text).unwrap();
        assert_eq!(raw.pid, 42);
        assert_eq!(raw.comm, "my app");
        assert_eq!(raw.state, 'S');
        assert_eq!(raw.ppid, 1);
        assert_eq!(raw.utime, 5);
        assert_eq!(raw.stime, 7);
        assert_eq!(raw.nice, 0);
        assert_eq!(raw.threads, 3);
        assert_eq!(raw.start_ticks, 99);
        assert_eq!(raw.vsize, 4096);
        assert_eq!(raw.rss_pages, 12);
    }

    #[test]
    fn parses_real_systemd_shape() {
        let text = "1 (systemd) S 0 1 1 0 -1 4194560 12734 403207 160 3994 30 101 3091 567 20 0 1 0 11 21221376 3491 18446744073709551615 1 2 3 0 0 0 0 0 0 0 0 0 0 17 4 0 0 0 0 0 4 5";
        let raw = parse_proc_stat(text).unwrap();
        assert_eq!(raw.comm, "systemd");
        assert_eq!(raw.utime, 30);
        assert_eq!(raw.stime, 101);
        assert_eq!(raw.threads, 1);
        assert_eq!(raw.start_ticks, 11);
        assert_eq!(raw.rss_pages, 3491);
    }

    #[test]
    fn decodes_ipv4_proc_address() {
        let addr = parse_proc_addr("0100007F:0050").unwrap();
        assert_eq!(addr.ip, "127.0.0.1");
        assert_eq!(addr.port, 80);
        let stub = parse_proc_addr("3500007F:0035").unwrap();
        assert_eq!(stub.ip, "127.0.0.53");
        assert_eq!(stub.port, 53);
    }

    #[test]
    fn parses_listen_socket_line() {
        let line = "   0: 3500007F:0035 00000000:0000 0A 00000000:00000000 00:00000000 00000000   974        0 7591 1 00000000e43b7fa5 100 0 0 10 5";
        let sock = parse_socket_line(line, "TCP").unwrap();
        assert_eq!(sock.local, "127.0.0.53:53");
        assert_eq!(sock.remote, "*");
        assert_eq!(sock.state, "LISTEN");
        assert_eq!(sock.inode, 7591);
        assert_eq!(sock.uid, 974);
    }

    #[test]
    fn classifies_whole_disks() {
        assert!(is_whole_disk("nvme0n1"));
        assert!(!is_whole_disk("nvme0n1p2"));
        assert!(is_whole_disk("sda"));
        assert!(!is_whole_disk("sda1"));
        assert!(is_whole_disk("vda"));
        assert!(!is_whole_disk("zram0"));
        assert!(!is_whole_disk("loop0"));
    }

    #[test]
    fn parses_disk_and_net() {
        let line = " 259 0 nvme0n1 29605 12839 2484273 8866 4420 11653 347787 11311 0 10530 20847";
        let (name, read, write) = parse_diskstats_line(line).unwrap();
        assert_eq!(name, "nvme0n1");
        assert_eq!(read, 2_484_273);
        assert_eq!(write, 347_787);
        let (iface, rx, tx) = parse_netdev_line("  enp0s31f6: 100 1 0 0 0 0 0 0 40 1 0 0 0 0 0 0").unwrap();
        assert_eq!(iface, "enp0s31f6");
        assert_eq!(rx, 100);
        assert_eq!(tx, 40);
        assert!(!iface_connected("lo", "unknown", Some("1")));
        assert!(!iface_connected("enp0s31f6", "down", Some("0")));
        assert!(iface_connected("wlan0", "up", Some("1")));
        assert!(!iface_connected("wlan0", "up", Some("0")));
    }

    #[test]
    fn rejects_shell_metacharacters_in_unit_names() {
        assert!(validate_unit_name("sshd.service"));
        assert!(validate_unit_name("user@1000.service"));
        assert!(!validate_unit_name("sshd.service;rm"));
        assert!(!validate_unit_name("sshd.socket"));
        assert!(!validate_unit_name("../sshd.service"));
        assert!(validate_desktop_name("firefox.desktop"));
        assert!(!validate_desktop_name("../firefox.desktop"));
        assert!(!validate_desktop_name("firefox.desktop;touch"));
    }

    #[test]
    fn display_name_uses_executable_base() {
        assert_eq!(display_name("kworker/0:0", ""), "kworker/0:0");
        assert_eq!(display_name("MainThread", "/usr/bin/firefox --profile x"), "firefox");
    }

    #[test]
    fn sums_ss_socket_bytes_per_pid() {
        let text = "\
Netid State Recv-Q Send-Q Local Address:Port Peer Address:Port Process
tcp ESTAB 0 0 192.0.2.10:1 203.0.113.20:443 users:((\"app\",pid=1898,fd=39))
\t bbr bytes_sent:3010 bytes_received:3146
tcp ESTAB 0 0 192.0.2.10:2 203.0.113.20:443 users:((\"app\",pid=1898,fd=40),(\"helper\",pid=42,fd=3))
\t bytes_sent:10 bytes_received:5
udp UNCONN 0 0 127.0.0.1:53 0.0.0.0:* users:((\"systemd-resolve\",pid=428,fd=20))
\t ts sack
tcp LISTEN 0 0 127.0.0.1:80 0.0.0.0:* users:((\"caddy\",pid=7,fd=4))
\t bytes_sent:0 bytes_received:0
";
        let totals = parse_ss_byte_totals(text);
        assert_eq!(totals.get(&1898), Some(&(3010 + 3146 + 10 + 5)));
        assert_eq!(totals.get(&42), Some(&(10 + 5)));
        assert_eq!(totals.get(&428), None);
        assert_eq!(totals.get(&7), Some(&0));
    }

    #[test]
    fn parses_i915_fdinfo_without_double_counting_capacity() {
        let text = "\
drm-driver:\ti915
drm-client-id:\t13
drm-pdev:\t0000:00:02.0
drm-resident-system0:\t33552 KiB
drm-resident-stolen-local0:\t0
drm-engine-render:\t508240673408 ns
drm-engine-copy:\t68744 ns
drm-engine-video:\t0 ns
drm-engine-capacity-video:\t2
drm-engine-video-enhance:\t4000 ns
drm-engine-compute:\t134264 ns
";
        let client = parse_drm_fdinfo(text).unwrap();
        assert_eq!(client.pdev, "0000:00:02.0");
        assert_eq!(client.client_id, Some(13));
        assert_eq!(client.resident, 33552 * 1024);
        assert_eq!(client.engines_ns[engine_slot("render")], 508240673408);
        assert_eq!(client.engines_ns[engine_slot("copy")], 68744);
        assert_eq!(client.engines_ns[engine_slot("video-enhance")], 4000);
        assert_eq!(client.engines_ns[engine_slot("compute")], 134264);
        assert_eq!(client.engines_ns.iter().filter(|n| **n == 2).count(), 0);
        let pct = engine_percents(&[1_000_000_000, 0, 0, 0, 0, 0, 0, 0], 1.0);
        assert!((pct[0] - 100.0).abs() < 0.01);
        assert_eq!(busiest_engine(&pct), pct[0]);
    }

    #[test]
    fn amd_fdinfo_uses_memory_key_when_resident_is_absent() {
        let text = "\
drm-driver: amdgpu
drm-pdev: 0000:03:00.0
drm-client-id: 4
drm-engine-gfx: 250000000 ns
drm-engine-dma: 1000 ns
drm-memory-vram: 8 MiB
drm-memory-gtt: 1 MiB
";
        let client = parse_drm_fdinfo(text).unwrap();
        assert_eq!(client.engines_ns[0], 250_000_000);
        assert_eq!(client.engines_ns[1], 1000);
        assert_eq!(client.resident, 8 * 1024 * 1024 + 1024 * 1024);
    }

    #[test]
    fn parses_swaps_mounts_and_pss() {
        let swaps = parse_swaps(
            "Filename\tType\tSize\tUsed\tPriority\n/dev/zram0\tpartition\t8388604\t1024\t100\n",
        );
        assert_eq!(swaps.len(), 1);
        assert!(swaps[0].is_zram);
        assert_eq!(swaps[0].used_bytes, 1024 * 1024);

        let mounts = parse_real_mounts(
            "proc /proc proc rw 0 0\n\
             /dev/nvme0n1p2 / btrfs rw 0 0\n\
             /dev/nvme0n1p2 /home btrfs rw 0 0\n\
             /dev/nvme0n1p1 /boot vfat rw 0 0\n\
             tmpfs /tmp tmpfs rw 0 0\n\
             /dev/loop0 /snap/x squashfs ro 0 0\n",
        );
        let paths: Vec<&str> = mounts.iter().map(|m| m.mount.as_str()).collect();
        assert_eq!(paths, vec!["/", "/boot", "/home"]);
        assert_eq!(parse_smaps_rollup_pss_kb("Rss: 2048 kB\nPss: 1024 kB\n"), Some(1024));
    }

    #[test]
    fn parses_cpulist_and_ip_addrs() {
        let cpus = parse_cpulist("0-2, 5, 8-9").unwrap();
        assert_eq!(cpus, vec![0, 1, 2, 5, 8, 9]);
        assert_eq!(format_cpulist(&cpus), "0-2,5,8-9");
        assert!(parse_cpulist("").is_err());
        assert!(parse_cpulist("5-2").is_err());

        let ips = parse_ip_addrs(
            "1: lo    inet 127.0.0.1/8 scope host lo\n\
             2: wlan0 inet 192.0.2.42/24 brd 192.0.2.255 scope global wlan0\n\
             2: wlan0 inet6 fe80::1/64 scope link\n\
             2: wlan0 inet6 2001:db8::42/64 scope global\n",
        );
        assert_eq!(ips.get("lo"), None);
        assert_eq!(
            ips.get("wlan0").unwrap(),
            &vec!["192.0.2.42/24".to_string(), "2001:db8::42/64".to_string()]
        );
        assert_eq!(shorten_cgroup("0::/user.slice/app-firefox.scope\n"), "app-firefox.scope");
        assert_eq!(json_escape("a\"b\nc"), "a\\\"b\\nc");
    }
}
