//! One-second samples from `/proc`, `/sys`, and `systemctl`.
//!
//! The sampler thread never touches GTK. It publishes an immutable snapshot
//! the interface clones by `Arc`.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::format::state_label;
use crate::model::{
    BatterySample, ConnRow, CoreSample, DiskSample, GpuSample, HistSnapshot, NetSample, ProcessRow,
    Publish, ServiceRow, Snapshot, TempSample, TopAt, HISTORY_CAP,
};
use crate::parse::{
    busiest_engine, cpu_util, display_name, engine_percents, iface_connected, is_whole_disk,
    parse_cpu_line, parse_diskstats_line, parse_drm_fdinfo, parse_loadavg, parse_meminfo_kb,
    parse_netdev_line, parse_proc_stat, parse_psi_avg10, parse_socket_line, parse_ss_byte_totals,
    CpuTimes, GPU_ENGINES,
};
use crate::startup::collect_startup;

struct ProcPrev {
    ticks: u64,
    read: u64,
    write: u64,
    net: u64,
    /// PCI slot (`0000:00:02.0`) and per-engine nanoseconds.
    gpu: Vec<(String, [u64; GPU_ENGINES])>,
}

struct PrevSnap {
    ticks: u64,
    read: u64,
    write: u64,
    net: u64,
    gpu: Vec<(String, [u64; GPU_ENGINES])>,
}

struct HistPoint {
    cpu: f32,
    mem: f32,
    swap: f32,
    disk_r: f32,
    disk_w: f32,
    net_rx: f32,
    net_tx: f32,
    gpu: f32,
    bat: f32,
    top: Arc<[TopAt]>,
}

struct ProcessScan {
    rows: Vec<ProcessRow>,
    inodes: HashMap<u64, i32>,
    names: HashMap<i32, String>,
    open_fds: u64,
    gpu_delta: HashMap<String, [u64; GPU_ENGINES]>,
    gpu_resident: HashMap<String, u64>,
}

struct HistBuilder {
    cpu: Vec<f32>,
    mem: Vec<f32>,
    swap: Vec<f32>,
    disk_r: Vec<f32>,
    disk_w: Vec<f32>,
    net_rx: Vec<f32>,
    net_tx: Vec<f32>,
    gpu: Vec<f32>,
    bat: Vec<f32>,
    tops: Vec<Arc<[TopAt]>>,
}

impl HistBuilder {
    fn new() -> Self {
        Self {
            cpu: Vec::new(),
            mem: Vec::new(),
            swap: Vec::new(),
            disk_r: Vec::new(),
            disk_w: Vec::new(),
            net_rx: Vec::new(),
            net_tx: Vec::new(),
            gpu: Vec::new(),
            bat: Vec::new(),
            tops: Vec::new(),
        }
    }

    fn push(&mut self, point: HistPoint) {
        self.cpu.push(point.cpu);
        self.mem.push(point.mem);
        self.swap.push(point.swap);
        self.disk_r.push(point.disk_r);
        self.disk_w.push(point.disk_w);
        self.net_rx.push(point.net_rx);
        self.net_tx.push(point.net_tx);
        self.gpu.push(point.gpu);
        self.bat.push(point.bat);
        self.tops.push(point.top);
        let overflow = self.cpu.len().saturating_sub(HISTORY_CAP);
        if overflow > 0 {
            self.cpu.drain(0..overflow);
            self.mem.drain(0..overflow);
            self.swap.drain(0..overflow);
            self.disk_r.drain(0..overflow);
            self.disk_w.drain(0..overflow);
            self.net_rx.drain(0..overflow);
            self.net_tx.drain(0..overflow);
            self.gpu.drain(0..overflow);
            self.bat.drain(0..overflow);
            self.tops.drain(0..overflow);
        }
    }

    fn freeze(&self) -> HistSnapshot {
        HistSnapshot {
            cpu: Arc::from(self.cpu.as_slice()),
            mem: Arc::from(self.mem.as_slice()),
            swap: Arc::from(self.swap.as_slice()),
            disk_r: Arc::from(self.disk_r.as_slice()),
            disk_w: Arc::from(self.disk_w.as_slice()),
            net_rx: Arc::from(self.net_rx.as_slice()),
            net_tx: Arc::from(self.net_tx.as_slice()),
            gpu: Arc::from(self.gpu.as_slice()),
            bat: Arc::from(self.bat.as_slice()),
            tops: Arc::from(self.tops.as_slice()),
        }
    }
}

pub struct Sampler {
    hz: f64,
    page_size: u64,
    at: Option<Instant>,
    cpu: HashMap<String, CpuTimes>,
    procs: HashMap<(i32, u64), ProcPrev>,
    disks: HashMap<String, (u64, u64)>,
    nets: HashMap<String, (u64, u64)>,
    /// SSID cache so `iw` is not spawned on every sample.
    ssids: HashMap<String, (Instant, String)>,
    users: HashMap<u32, String>,
    services: Vec<ServiceRow>,
    startup: Vec<crate::model::StartupRow>,
    service_ttl: u8,
    startup_ttl: u8,
    hist: HistBuilder,
    hostname: String,
    kernel: String,
    cpu_model: String,
    my_uid: u32,
}

impl Sampler {
    pub fn new() -> Self {
        let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        Self {
            hz: if hz > 0 { hz as f64 } else { 100.0 },
            page_size: if page > 0 { page as u64 } else { 4096 },
            at: None,
            cpu: HashMap::new(),
            procs: HashMap::new(),
            disks: HashMap::new(),
            nets: HashMap::new(),
            ssids: HashMap::new(),
            users: HashMap::new(),
            services: Vec::new(),
            startup: Vec::new(),
            service_ttl: 0,
            startup_ttl: 0,
            hist: HistBuilder::new(),
            hostname: read_trim("/proc/sys/kernel/hostname"),
            kernel: read_trim("/proc/sys/kernel/osrelease"),
            cpu_model: read_cpu_model(),
            my_uid: unsafe { libc::getuid() },
        }
    }

    pub fn refresh_aux(&mut self) {
        self.service_ttl = 0;
        self.startup_ttl = 0;
    }

    pub fn sample(&mut self) -> (Snapshot, HistSnapshot) {
        let started = Instant::now();
        let dt = self.at.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
        let have_delta = dt > 0.02;

        let (cpu_total, cores) = self.read_cpu(have_delta);
        let (mem_total, mem_used, mem_available, swap_total, swap_used, mem_cached) = read_memory();
        let (disks, disk_read_bps, disk_write_bps) = self.read_disks(have_delta, dt);
        let (nets, net_rx_bps, net_tx_bps) = self.read_nets(have_delta, dt);
        let ProcessScan {
            rows: processes,
            inodes,
            names,
            open_fds,
            gpu_delta,
            gpu_resident,
        } = self.read_processes(have_delta, dt);
        let connections = read_connections(&inodes, &names);
        self.refresh_services();
        self.refresh_startup();

        let load = fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|text| parse_loadavg(&text))
            .unwrap_or([0.0; 3]);
        let uptime_secs = fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|text| text.split_whitespace().next()?.parse::<f64>().ok())
            .map(|secs| secs as u64)
            .unwrap_or(0);
        let temps = read_temps();
        let gpus = read_gpus(dt, &gpu_delta, &gpu_resident);
        let battery = read_battery();
        let btime = read_btime();
        let processes = stamp_start(processes, btime, self.hz);

        if have_delta {
            let mem_pct = pct(mem_used, mem_total);
            let swap_pct = pct(swap_used, swap_total);
            let gpu = gpus.first().and_then(|gpu| gpu.busy).unwrap_or(-1.0);
            let bat = battery.as_ref().map(|bat| bat.percent).unwrap_or(-1.0);
            let top = top_processes(&processes);
            self.hist.push(HistPoint {
                cpu: cpu_total,
                mem: mem_pct,
                swap: swap_pct,
                disk_r: disk_read_bps as f32,
                disk_w: disk_write_bps as f32,
                net_rx: net_rx_bps as f32,
                net_tx: net_tx_bps as f32,
                gpu,
                bat,
                top,
            });
        }
        self.at = Some(Instant::now());

        let snap = Snapshot {
            hostname: self.hostname.clone(),
            kernel: self.kernel.clone(),
            arch: std::env::consts::ARCH.to_string(),
            cpu_model: self.cpu_model.clone(),
            logical_cpus: cores.len().max(1),
            uptime_secs,
            load,
            cpu_total,
            cores,
            mem_total,
            mem_used,
            mem_available,
            mem_cached,
            swap_total,
            swap_used,
            open_fds,
            psi_cpu: read_psi("/proc/pressure/cpu"),
            psi_mem: read_psi("/proc/pressure/memory"),
            psi_io: read_psi("/proc/pressure/io"),
            disks,
            nets,
            disk_read_bps,
            disk_write_bps,
            net_rx_bps,
            net_tx_bps,
            temps,
            gpus,
            battery,
            processes,
            connections,
            services: self.services.clone(),
            startup: self.startup.clone(),
            sample_ms: started.elapsed().as_millis(),
            my_uid: self.my_uid,
        };
        (snap, self.hist.freeze())
    }

    fn read_cpu(&mut self, have_delta: bool) -> (f32, Vec<CoreSample>) {
        let text = fs::read_to_string("/proc/stat").unwrap_or_default();
        let mut next = HashMap::new();
        let mut total = 0.0;
        let mut cores = Vec::new();
        for line in text.lines() {
            let Some((name, times)) = parse_cpu_line(line) else {
                continue;
            };
            let util = if have_delta {
                self.cpu.get(name).map(|prev| cpu_util(*prev, times)).unwrap_or(0.0)
            } else {
                0.0
            };
            if name == "cpu" {
                total = util;
            } else if name.starts_with("cpu") {
                cores.push(CoreSample {
                    name: name.to_string(),
                    util,
                });
            }
            next.insert(name.to_string(), times);
        }
        self.cpu = next;
        (total, cores)
    }

    fn read_disks(&mut self, have_delta: bool, dt: f64) -> (Vec<DiskSample>, f64, f64) {
        let text = fs::read_to_string("/proc/diskstats").unwrap_or_default();
        let mut next = HashMap::new();
        let mut rows = Vec::new();
        let mut read_sum = 0.0;
        let mut write_sum = 0.0;
        for line in text.lines() {
            let Some((name, sectors_r, sectors_w)) = parse_diskstats_line(line) else {
                continue;
            };
            if !is_whole_disk(name) {
                continue;
            }
            let (read_bps, write_bps) = if have_delta {
                match self.disks.get(name) {
                    Some((prev_r, prev_w)) => (
                        sectors_r.saturating_sub(*prev_r) as f64 * 512.0 / dt,
                        sectors_w.saturating_sub(*prev_w) as f64 * 512.0 / dt,
                    ),
                    None => (0.0, 0.0),
                }
            } else {
                (0.0, 0.0)
            };
            read_sum += read_bps;
            write_sum += write_bps;
            rows.push(DiskSample {
                name: name.to_string(),
                read_bps,
                write_bps,
            });
            next.insert(name.to_string(), (sectors_r, sectors_w));
        }
        self.disks = next;
        rows.sort_by(|a, b| a.name.cmp(&b.name));
        (rows, read_sum, write_sum)
    }

    fn read_nets(&mut self, have_delta: bool, dt: f64) -> (Vec<NetSample>, f64, f64) {
        let text = fs::read_to_string("/proc/net/dev").unwrap_or_default();
        let mut next = HashMap::new();
        let mut rows = Vec::new();
        let mut rx_sum = 0.0;
        let mut tx_sum = 0.0;
        for line in text.lines() {
            let Some((name, rx, tx)) = parse_netdev_line(line) else {
                continue;
            };
            let (rx_bps, tx_bps) = if have_delta {
                match self.nets.get(name) {
                    Some((prev_rx, prev_tx)) => (
                        rx.saturating_sub(*prev_rx) as f64 / dt,
                        tx.saturating_sub(*prev_tx) as f64 / dt,
                    ),
                    None => (0.0, 0.0),
                }
            } else {
                (0.0, 0.0)
            };
            if name != "lo" {
                rx_sum += rx_bps;
                tx_sum += tx_bps;
            }
            next.insert(name.to_string(), (rx, tx));
            let (oper, carrier) = iface_state(name);
            if !iface_connected(name, &oper, carrier.as_deref()) {
                continue;
            }
            rows.push(NetSample {
                name: name.to_string(),
                label: String::new(),
                detail: String::new(),
                rx_bps,
                tx_bps,
            });
        }
        self.nets = next;
        label_links(&mut rows, &mut self.ssids);
        rows.sort_by(|a, b| a.label.cmp(&b.label).then(a.name.cmp(&b.name)));
        (rows, rx_sum, tx_sum)
    }

    fn read_processes(&mut self, have_delta: bool, dt: f64) -> ProcessScan {
        let mut rows = Vec::new();
        let mut inodes = HashMap::new();
        let mut names = HashMap::new();
        let mut next_prev = HashMap::new();
        let mut open_fds = 0u64;
        let mut gpu_delta: HashMap<String, [u64; GPU_ENGINES]> = HashMap::new();
        let mut gpu_resident: HashMap<String, u64> = HashMap::new();
        let net_bytes = read_socket_bytes();
        let Ok(entries) = fs::read_dir("/proc") else {
            return ProcessScan { rows, inodes, names, open_fds, gpu_delta, gpu_resident };
        };
        for entry in entries.flatten() {
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else {
                continue;
            };
            let Ok(stat_text) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
                continue;
            };
            let Some(raw) = parse_proc_stat(&stat_text) else {
                continue;
            };
            let cmdline = read_cmdline(pid);
            let exe = fs::read_link(format!("/proc/{pid}/exe"))
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default();
            let userspace = !cmdline.is_empty() || !exe.is_empty();
            let uid = read_uid(pid);
            let user = self.user_name(uid);
            let (read_bytes, write_bytes) = read_io(pid);
            let ticks = raw.utime.saturating_add(raw.stime);
            let key = (pid, raw.start_ticks);
            let previous = self.procs.get(&key).map(|prev| PrevSnap {
                ticks: prev.ticks,
                read: prev.read,
                write: prev.write,
                net: prev.net,
                gpu: prev.gpu.clone(),
            });
            let (cpu, read_bps, write_bps) = if have_delta {
                match &previous {
                    Some(prev) => {
                        let cpu = (100.0 * ticks.saturating_sub(prev.ticks) as f64 / self.hz / dt) as f32;
                        let read_bps = read_bytes.saturating_sub(prev.read) as f64 / dt;
                        let write_bps = write_bytes.saturating_sub(prev.write) as f64 / dt;
                        (cpu, read_bps, write_bps)
                    }
                    None => (0.0, 0.0, 0.0),
                }
            } else {
                (0.0, 0.0, 0.0)
            };
            let net_now = match &net_bytes {
                Some(map) => map.get(&pid).copied().unwrap_or(0),
                None => previous.as_ref().map(|prev| prev.net).unwrap_or(0),
            };
            let net_bps = if have_delta && net_bytes.is_some() {
                previous
                    .as_ref()
                    .map(|prev| net_now.saturating_sub(prev.net) as f64 / dt)
                    .unwrap_or(0.0)
            } else {
                0.0
            };
            let mut gpu_engines = [0.0f32; GPU_ENGINES];
            let mut gpu_mem = 0u64;
            let mut gpu_now: Vec<(String, [u64; GPU_ENGINES])> = Vec::new();
            if userspace {
                let (seen, slots) = scan_task_fds(pid, &mut inodes);
                open_fds = open_fds.saturating_add(seen);
                for (pdev, ns, resident) in slots {
                    gpu_mem = gpu_mem.saturating_add(resident);
                    let resident_slot = gpu_resident.entry(pdev.clone()).or_insert(0);
                    *resident_slot = resident_slot.saturating_add(resident);
                    if have_delta {
                        if let Some(prev) = previous.as_ref().and_then(|prev| {
                            prev.gpu.iter().find(|(name, _)| name == &pdev).map(|(_, ns)| *ns)
                        }) {
                            let mut delta = [0u64; GPU_ENGINES];
                            for index in 0..GPU_ENGINES {
                                delta[index] = ns[index].saturating_sub(prev[index]);
                            }
                            let pct = engine_percents(&delta, dt);
                            let slot = gpu_delta.entry(pdev.clone()).or_insert([0; GPU_ENGINES]);
                            for index in 0..GPU_ENGINES {
                                slot[index] = slot[index].saturating_add(delta[index]);
                                gpu_engines[index] = gpu_engines[index].max(pct[index]);
                            }
                        }
                    }
                    gpu_now.push((pdev, ns));
                }
            }
            let gpu = busiest_engine(&gpu_engines);
            next_prev.insert(
                key,
                ProcPrev {
                    ticks,
                    read: read_bytes,
                    write: write_bytes,
                    net: net_now,
                    gpu: gpu_now,
                },
            );
            let name = display_name(&raw.comm, &cmdline);
            let app = userspace && is_session_app(pid);
            names.insert(pid, name.clone());
            rows.push(ProcessRow {
                pid,
                ppid: raw.ppid,
                uid,
                user,
                name,
                cmdline,
                exe,
                state: raw.state,
                state_label: state_label(raw.state).to_string(),
                threads: raw.threads.max(0),
                cpu,
                rss: raw.rss_pages.saturating_mul(self.page_size),
                vsz: raw.vsize,
                read_bps,
                write_bps,
                net_bps,
                gpu,
                gpu_engines,
                gpu_mem,
                nice: raw.nice,
                start_ticks: raw.start_ticks,
                started_unix: 0,
                userspace,
                app,
            });
        }
        self.procs = next_prev;
        ProcessScan { rows, inodes, names, open_fds, gpu_delta, gpu_resident }
    }

    fn user_name(&mut self, uid: u32) -> String {
        if let Some(name) = self.users.get(&uid) {
            return name.clone();
        }
        let name = lookup_user(uid);
        self.users.insert(uid, name.clone());
        name
    }

    fn refresh_services(&mut self) {
        if self.service_ttl > 0 {
            self.service_ttl -= 1;
            return;
        }
        let mut services = read_services(false);
        services.extend(read_services(true));
        self.services = services;
        self.service_ttl = 2;
    }

    fn refresh_startup(&mut self) {
        if self.startup_ttl > 0 {
            self.startup_ttl -= 1;
            return;
        }
        self.startup = collect_startup();
        self.startup_ttl = 5;
    }
}

fn stamp_start(mut rows: Vec<ProcessRow>, btime: u64, hz: f64) -> Vec<ProcessRow> {
    if btime == 0 || hz <= 0.0 {
        return rows;
    }
    for row in &mut rows {
        row.started_unix = btime + (row.start_ticks as f64 / hz) as u64;
    }
    rows
}

fn top_processes(processes: &[ProcessRow]) -> Arc<[TopAt]> {
    let mut order: Vec<usize> = (0..processes.len()).collect();
    order.sort_by(|&a, &b| {
        processes[b]
            .cpu
            .total_cmp(&processes[a].cpu)
            .then(processes[b].rss.cmp(&processes[a].rss))
    });
    let top: Vec<TopAt> = order
        .into_iter()
        .take(6)
        .map(|index| {
            let row = &processes[index];
            TopAt {
                pid: row.pid,
                name: Arc::from(row.name.as_str()),
                cpu: row.cpu,
                rss: row.rss,
                net_bps: row.net_bps,
                gpu: row.gpu,
            }
        })
        .collect();
    Arc::from(top)
}

fn pct(used: u64, total: u64) -> f32 {
    if total == 0 {
        0.0
    } else {
        used as f32 / total as f32 * 100.0
    }
}

fn read_trim(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_default().trim().to_string()
}

fn read_cpu_model() -> String {
    let text = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    for key in ["model name", "Model", "Hardware", "cpu model"] {
        for line in text.lines() {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            if name.trim().eq_ignore_ascii_case(key) {
                let value = value.trim();
                if !value.is_empty() {
                    return value.to_string();
                }
            }
        }
    }
    "Unknown CPU".to_string()
}

fn read_btime() -> u64 {
    let text = fs::read_to_string("/proc/stat").unwrap_or_default();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("btime ") {
            if let Ok(value) = rest.trim().parse() {
                return value;
            }
        }
    }
    0
}

fn read_memory() -> (u64, u64, u64, u64, u64, u64) {
    let text = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let total = parse_meminfo_kb(&text, "MemTotal") * 1024;
    let available = parse_meminfo_kb(&text, "MemAvailable") * 1024;
    let used = total.saturating_sub(available);
    let cached = parse_meminfo_kb(&text, "Cached") * 1024;
    let swap_total = parse_meminfo_kb(&text, "SwapTotal") * 1024;
    let swap_free = parse_meminfo_kb(&text, "SwapFree") * 1024;
    (total, used, available, swap_total, swap_total.saturating_sub(swap_free), cached)
}

/// Session and app scopes are user applications.
/// Services, system daemons, and kernel threads are background.
fn is_session_app(pid: i32) -> bool {
    let text = fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
    if text.contains("init.scope") || text.contains(".service") {
        return false;
    }
    text.contains("session-") || (text.contains(".scope") && text.contains("app-"))
}

fn read_psi(path: &str) -> f32 {
    fs::read_to_string(path)
        .map(|text| parse_psi_avg10(&text))
        .unwrap_or(0.0)
}

fn read_cmdline(pid: i32) -> String {
    let bytes = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let mut parts = Vec::new();
    for piece in bytes.split(|byte| *byte == 0) {
        if piece.is_empty() {
            continue;
        }
        parts.push(String::from_utf8_lossy(piece).into_owned());
        if parts.len() == 64 {
            break;
        }
    }
    let joined = parts.join(" ");
    if joined.len() > 4096 {
        joined.chars().take(4096).collect()
    } else {
        joined
    }
}

fn read_uid(pid: i32) -> u32 {
    let text = fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("Uid:") else {
            continue;
        };
        if let Some(first) = rest.split_whitespace().next() {
            if let Ok(uid) = first.parse() {
                return uid;
            }
        }
    }
    0
}

fn read_io(pid: i32) -> (u64, u64) {
    let text = fs::read_to_string(format!("/proc/{pid}/io")).unwrap_or_default();
    let mut read = 0;
    let mut write = 0;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("read_bytes:") {
            read = value.trim().parse().unwrap_or(0);
        } else if let Some(value) = line.strip_prefix("write_bytes:") {
            write = value.trim().parse().unwrap_or(0);
        }
    }
    (read, write)
}

/// Walk a process's file descriptors once. Socket inodes feed the connection
/// table. DRM file descriptors feed per-process GPU time and memory.
/// Clients are keyed by PCI slot and `drm-client-id`, so the card node and the
/// render node of one client are not added twice.
fn scan_task_fds(pid: i32, sockets: &mut HashMap<u64, i32>) -> (u64, Vec<(String, [u64; GPU_ENGINES], u64)>) {
    let Ok(dir) = fs::read_dir(format!("/proc/{pid}/fd")) else {
        return (0, Vec::new());
    };
    let mut seen = 0u64;
    let mut dri_reads = 0u32;
    let mut clients: HashMap<(String, u64), ([u64; GPU_ENGINES], u64)> = HashMap::new();
    for (count, fd) in dir.flatten().enumerate() {
        if count >= 4096 {
            break;
        }
        seen += 1;
        let Ok(target) = fs::read_link(fd.path()) else {
            continue;
        };
        let text = target.to_string_lossy();
        if let Some(rest) = text.strip_prefix("socket:[") {
            if let Some(inode) = rest.strip_suffix(']') {
                if let Ok(inode) = inode.parse::<u64>() {
                    sockets.entry(inode).or_insert(pid);
                }
            }
            continue;
        }
        if dri_reads >= 128 || !text.contains("/dev/dri/") {
            continue;
        }
        dri_reads += 1;
        let info_path = format!("/proc/{pid}/fdinfo/{}", fd.file_name().to_string_lossy());
        let Ok(info) = fs::read_to_string(info_path) else {
            continue;
        };
        let Some(client) = parse_drm_fdinfo(&info) else {
            continue;
        };
        let id = client.client_id.unwrap_or(1_000_000 + u64::from(dri_reads));
        clients.entry((client.pdev, id)).or_insert((client.engines_ns, client.resident));
    }
    let mut by_pdev: HashMap<String, ([u64; GPU_ENGINES], u64)> = HashMap::new();
    for ((pdev, _), (ns, resident)) in clients {
        let slot = by_pdev.entry(pdev).or_insert(([0; GPU_ENGINES], 0));
        for index in 0..GPU_ENGINES {
            slot.0[index] = slot.0[index].saturating_add(ns[index]);
        }
        slot.1 = slot.1.saturating_add(resident);
    }
    let slots = by_pdev
        .into_iter()
        .map(|(pdev, (ns, resident))| (pdev, ns, resident))
        .collect();
    (seen, slots)
}

fn read_socket_bytes() -> Option<HashMap<i32, u64>> {
    let output = Command::new("ss").args(["-tuanip"]).output().ok()?;
    if !output.status.success() && output.stdout.is_empty() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Some(parse_ss_byte_totals(&text))
}

fn read_connections(inodes: &HashMap<u64, i32>, names: &HashMap<i32, String>) -> Vec<ConnRow> {
    let mut rows = Vec::new();
    for (file, proto) in [("tcp", "TCP"), ("tcp6", "TCP6"), ("udp", "UDP"), ("udp6", "UDP6")] {
        let Ok(text) = fs::read_to_string(format!("/proc/net/{file}")) else {
            continue;
        };
        for line in text.lines().skip(1) {
            let Some(sock) = parse_socket_line(line, proto) else {
                continue;
            };
            let pid = inodes.get(&sock.inode).copied().unwrap_or(-1);
            let process = if pid > 0 {
                names.get(&pid).cloned().unwrap_or_else(|| pid.to_string())
            } else {
                String::new()
            };
            rows.push(ConnRow {
                proto: proto.to_string(),
                local: sock.local,
                remote: sock.remote,
                state: sock.state,
                pid,
                process,
                inode: sock.inode,
            });
            if rows.len() >= 4000 {
                return rows;
            }
        }
    }
    rows
}

fn read_services(user_unit: bool) -> Vec<ServiceRow> {
    let Some(text) = systemctl_stdout(
        user_unit,
        &[
            "list-units",
            "--type=service",
            "--all",
            "--no-legend",
            "--no-pager",
            "--plain",
            "--full",
        ],
    ) else {
        return Vec::new();
    };
    let enabled = enabled_map(user_unit);
    let mut rows = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(unit) = parts.next() else {
            continue;
        };
        if !unit.ends_with(".service") {
            continue;
        }
        let load = parts.next().unwrap_or("").to_string();
        let active = parts.next().unwrap_or("").to_string();
        let sub = parts.next().unwrap_or("").to_string();
        let description = parts.collect::<Vec<_>>().join(" ");
        rows.push(ServiceRow {
            unit: unit.to_string(),
            load,
            active,
            sub,
            description,
            enabled: enabled.get(unit).cloned().unwrap_or_else(|| "—".to_string()),
            user_unit,
        });
    }
    rows
}

fn enabled_map(user_unit: bool) -> HashMap<String, String> {
    let Some(text) = systemctl_stdout(
        user_unit,
        &[
            "list-unit-files",
            "--type=service",
            "--no-legend",
            "--no-pager",
            "--plain",
        ],
    ) else {
        return HashMap::new();
    };
    let mut map = HashMap::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(unit) = parts.next() else {
            continue;
        };
        let Some(state) = parts.next() else {
            continue;
        };
        map.insert(unit.to_string(), state.to_string());
    }
    map
}

fn systemctl_stdout(user_unit: bool, args: &[&str]) -> Option<String> {
    let mut command = Command::new("systemctl");
    if user_unit {
        command.arg("--user");
    }
    command.args(args);
    let output = command.output().ok()?;
    if output.stdout.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn read_temps() -> Vec<TempSample> {
    let mut temps = Vec::new();
    let Ok(dir) = fs::read_dir("/sys/class/hwmon") else {
        return temps;
    };
    for hwmon in dir.flatten() {
        let path = hwmon.path();
        let chip = fs::read_to_string(path.join("name"))
            .unwrap_or_default()
            .trim()
            .to_string();
        let Ok(entries) = fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name().to_string_lossy().to_string();
            if !(file_name.starts_with("temp") && file_name.ends_with("_input")) {
                continue;
            }
            let Ok(raw) = fs::read_to_string(entry.path()) else {
                continue;
            };
            let Ok(milli) = raw.trim().parse::<i32>() else {
                continue;
            };
            if !(1_000..=150_000).contains(&milli) {
                continue;
            }
            let label_path = path.join(file_name.replace("_input", "_label"));
            let sensor = fs::read_to_string(label_path)
                .ok()
                .map(|text| text.trim().to_string())
                .filter(|text| !text.is_empty());
            let label = match (&chip, sensor) {
                (chip, Some(sensor)) if !chip.is_empty() && sensor != *chip => {
                    format!("{chip} {sensor}")
                }
                (_, Some(sensor)) => sensor,
                (chip, None) if !chip.is_empty() => chip.clone(),
                _ => file_name,
            };
            temps.push(TempSample {
                label,
                celsius: milli as f32 / 1000.0,
            });
        }
    }
    temps.sort_by(|a, b| a.label.cmp(&b.label));
    temps.dedup_by(|a, b| a.label == b.label);
    if temps.len() > 12 {
        temps.retain(|temp| {
            let label = temp.label.to_lowercase();
            ["package", "core", "cpu", "tctl", "composite", "gpu", "edge", "nvme", "junction", "pch"]
                .iter()
                .any(|needle| label.contains(needle))
        });
    }
    temps.truncate(12);
    temps
}

fn read_gpus(
    dt: f64,
    delta_ns: &HashMap<String, [u64; GPU_ENGINES]>,
    resident: &HashMap<String, u64>,
) -> Vec<GpuSample> {
    let mut drafts: Vec<(String, GpuSample)> = Vec::new();
    let Ok(dir) = fs::read_dir("/sys/class/drm") else {
        return Vec::new();
    };
    for entry in dir.flatten() {
        let card = entry.file_name().to_string_lossy().to_string();
        if !(card.starts_with("card") && card[4..].chars().all(|c| c.is_ascii_digit())) {
            continue;
        }
        let path = entry.path();
        let device = path.join("device");
        let uevent = fs::read_to_string(device.join("uevent")).unwrap_or_default();
        let driver = uevent_value(&uevent, "DRIVER").unwrap_or("drm").to_string();
        let pci = uevent_value(&uevent, "PCI_ID").unwrap_or("").to_string();
        let slot = uevent_value(&uevent, "PCI_SLOT_NAME").unwrap_or("").to_string();
        // amdgpu publishes a hardware busy counter. Everywhere else, including
        // Intel i915, the device percent is the busiest engine across clients.
        let sysfs_busy = read_f32(device.join("gpu_busy_percent"));
        let fd_busy = delta_ns.get(&slot).map(|ns| busiest_engine(&engine_percents(ns, dt)));
        let busy = sysfs_busy.or(fd_busy).or(Some(0.0));
        let sysfs_used = read_u64(device.join("mem_info_vram_used"));
        let vram_total = read_u64(device.join("mem_info_vram_total"));
        let vram_used = sysfs_used.or_else(|| resident.get(&slot).copied()).or(Some(0));
        let clock_mhz = read_u64(path.join("gt/gt0/rps_act_freq_mhz"))
            .or_else(|| read_u64(path.join("gt_act_freq_mhz")))
            .map(|mhz| mhz as u32);
        let name = vendor_gpu_name(&pci).unwrap_or_else(|| {
            if pci.is_empty() {
                format!("{card} ({driver})")
            } else {
                format!("{card} {driver} {pci}")
            }
        });
        drafts.push((
            card,
            GpuSample {
                name,
                busy,
                vram_used,
                vram_total,
                clock_mhz,
            },
        ));
    }
    let mut counts: HashMap<String, usize> = HashMap::new();
    for (_, gpu) in &drafts {
        *counts.entry(gpu.name.clone()).or_insert(0) += 1;
    }
    let mut gpus: Vec<GpuSample> = drafts
        .into_iter()
        .map(|(card, mut gpu)| {
            if counts.get(&gpu.name).copied().unwrap_or(0) > 1 {
                gpu.name = format!("{} ({card})", gpu.name);
            }
            gpu
        })
        .collect();
    gpus.sort_by(|a, b| a.name.cmp(&b.name));
    gpus
}

fn iface_state(name: &str) -> (String, Option<String>) {
    if !safe_iface(name) {
        return (String::new(), None);
    }
    let oper = fs::read_to_string(format!("/sys/class/net/{name}/operstate")).unwrap_or_default();
    let carrier = fs::read_to_string(format!("/sys/class/net/{name}/carrier")).ok();
    (oper, carrier)
}

fn is_wireless(name: &str) -> bool {
    if !safe_iface(name) {
        return false;
    }
    Path::new(&format!("/sys/class/net/{name}/phy80211")).exists()
        || Path::new(&format!("/sys/class/net/{name}/wireless")).exists()
}

fn label_links(rows: &mut [NetSample], ssids: &mut HashMap<String, (Instant, String)>) {
    for row in rows.iter_mut() {
        let wireless = is_wireless(&row.name);
        row.label = if wireless { "Wi-Fi".into() } else { "Ethernet".into() };
        row.detail = if wireless { cached_ssid(ssids, &row.name) } else { String::new() };
    }
    let mut counts: HashMap<String, usize> = HashMap::new();
    for row in rows.iter() {
        *counts.entry(row.label.clone()).or_default() += 1;
    }
    for row in rows.iter_mut() {
        if counts.get(&row.label).copied().unwrap_or(0) > 1 {
            let iface = row.name.clone();
            row.label = format!("{} ({iface})", row.label);
        }
    }
}

fn cached_ssid(cache: &mut HashMap<String, (Instant, String)>, iface: &str) -> String {
    if let Some((at, value)) = cache.get(iface) {
        if at.elapsed() < Duration::from_secs(8) {
            return value.clone();
        }
    }
    let value = read_ssid(iface);
    cache.insert(iface.to_string(), (Instant::now(), value.clone()));
    value
}

fn read_ssid(iface: &str) -> String {
    if !safe_iface(iface) {
        return String::new();
    }
    let Ok(output) = Command::new("iw").args(["dev", iface, "link"]).output() else {
        return String::new();
    };
    if !output.status.success() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix("SSID:") {
            return rest.trim().to_string();
        }
    }
    String::new()
}

/// Interface names are interpolated into `/sys` paths. Reject anything that
/// is not a kernel device name.
fn safe_iface(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b'@'))
}

fn vendor_gpu_name(pci_id: &str) -> Option<String> {
    let vendor = pci_id.split(':').next()?.to_ascii_lowercase();
    let name = match vendor.as_str() {
        "8086" => "Intel Graphics",
        "1002" | "1022" => "AMD Graphics",
        "10de" => "NVIDIA Graphics",
        _ => return None,
    };
    Some(name.to_string())
}

fn uevent_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let prefix = format!("{key}=");
    text.lines().find_map(|line| line.strip_prefix(&prefix))
}

fn read_f32(path: impl AsRef<Path>) -> Option<f32> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn read_u64(path: impl AsRef<Path>) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn read_battery() -> Option<BatterySample> {
    let dir = fs::read_dir("/sys/class/power_supply").ok()?;
    for entry in dir.flatten() {
        let path = entry.path();
        let kind = fs::read_to_string(path.join("type")).unwrap_or_default();
        if !kind.to_lowercase().contains("battery") {
            continue;
        }
        let percent = read_f32(path.join("capacity"))?;
        let status = fs::read_to_string(path.join("status"))
            .unwrap_or_default()
            .trim()
            .to_string();
        let watts = read_watts(&path);
        return Some(BatterySample {
            name: entry.file_name().to_string_lossy().to_string(),
            percent,
            status,
            watts,
        });
    }
    None
}

fn read_watts(path: &Path) -> Option<f32> {
    if let Some(microwatts) = read_u64(path.join("power_now")) {
        return Some(microwatts as f32 / 1_000_000.0);
    }
    let microamps = read_u64(path.join("current_now"))? as f64;
    let microvolts = read_u64(path.join("voltage_now"))? as f64;
    Some((microamps * microvolts / 1_000_000_000_000.0) as f32)
}

fn lookup_user(uid: u32) -> String {
    let mut buf = vec![0u8; 16 * 1024];
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result = std::ptr::null_mut();
    let rc = unsafe {
        libc::getpwuid_r(
            uid,
            &mut pwd,
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            &mut result,
        )
    };
    if rc == 0 && !result.is_null() && !pwd.pw_name.is_null() {
        unsafe { std::ffi::CStr::from_ptr(pwd.pw_name) }
            .to_string_lossy()
            .into_owned()
    } else {
        uid.to_string()
    }
}

pub struct Slot {
    inner: Mutex<Publish>,
}

impl Slot {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Publish {
                snap: Arc::new(Snapshot::empty()),
                hist: Arc::new(HistSnapshot::empty()),
                gen: 0,
            }),
        })
    }

    pub fn store(&self, snap: Arc<Snapshot>, hist: Arc<HistSnapshot>) {
        let mut guard = self.inner.lock().expect("sample slot");
        guard.gen = guard.gen.wrapping_add(1);
        guard.snap = snap;
        guard.hist = hist;
    }

    pub fn load(&self) -> Publish {
        self.inner.lock().expect("sample slot").clone()
    }
}

pub struct Control {
    stop: AtomicBool,
    refresh_aux: AtomicBool,
    wake: Condvar,
    lock: Mutex<()>,
}

impl Control {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            stop: AtomicBool::new(false),
            refresh_aux: AtomicBool::new(false),
            wake: Condvar::new(),
            lock: Mutex::new(()),
        })
    }

    pub fn poke(&self) {
        let _guard = self.lock.lock().expect("sampler wake");
        self.wake.notify_one();
    }

    pub fn request_aux(&self) {
        self.refresh_aux.store(true, Ordering::SeqCst);
        self.poke();
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.poke();
    }

    fn refresh_requested(&self) -> bool {
        self.refresh_aux.swap(false, Ordering::SeqCst)
    }
}

pub fn spawn(slot: Arc<Slot>, control: Arc<Control>) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("shadow-sample".into())
        .spawn(move || {
            let mut sampler = Sampler::new();
            loop {
                if control.stop.load(Ordering::SeqCst) {
                    break;
                }
                if control.refresh_requested() {
                    sampler.refresh_aux();
                }
                let started = Instant::now();
                let (snap, hist) = sampler.sample();
                slot.store(Arc::new(snap), Arc::new(hist));
                let rest = Duration::from_millis(1000).saturating_sub(started.elapsed());
                let guard = control.lock.lock().expect("sampler wait");
                if control.stop.load(Ordering::SeqCst) {
                    break;
                }
                let _ = control.wake.wait_timeout(guard, rest);
            }
        })
        .expect("spawn sampler")
}

pub fn dump_stdout() {
    let mut sampler = Sampler::new();
    let _ = sampler.sample();
    thread::sleep(Duration::from_millis(350));
    let (snap, _) = sampler.sample();
    println!(
        "ShadowMonitor  {}  {}  {}",
        snap.hostname, snap.cpu_model, snap.kernel
    );
    println!(
        "cpu {:.1}%   mem {} / {}   load {:.2} {:.2} {:.2}   up {}",
        snap.cpu_total,
        crate::format::bytes(snap.mem_used),
        crate::format::bytes(snap.mem_total),
        snap.load[0],
        snap.load[1],
        snap.load[2],
        crate::format::uptime(snap.uptime_secs)
    );
    println!(
        "processes {}   connections {}   services {}   sample {} ms",
        snap.processes.len(),
        snap.connections.len(),
        snap.services.len(),
        snap.sample_ms
    );
    let mut ranked = snap.processes.clone();
    ranked.sort_by(|a, b| b.cpu.total_cmp(&a.cpu));
    println!("top:");
    for gpu in &snap.gpus {
        println!(
            "gpu {}  {}  mem {}  clock {}",
            gpu.name,
            gpu.busy.map(|busy| format!("{busy:.1}%")).unwrap_or_else(|| "n/a".into()),
            crate::format::memory_pair(gpu.vram_used, gpu.vram_total),
            gpu.clock_mhz.map(|mhz| format!("{mhz} MHz")).unwrap_or_else(|| "n/a".into())
        );
    }
    if let Some(bat) = &snap.battery {
        println!("battery {:.0}% {}", bat.percent, bat.status);
    }
    for row in ranked.into_iter().filter(|row| row.userspace).take(8) {
        println!(
            "  {:>7}  {:>6.1}%  {:>10}  net {:>10}  gpu {:>5.1}%  {}",
            row.pid,
            row.cpu,
            crate::format::bytes(row.rss),
            crate::format::rate(row.net_bps),
            row.gpu,
            row.name
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_sample_includes_this_process() {
        let mut sampler = Sampler::new();
        let _ = sampler.sample();
        thread::sleep(Duration::from_millis(200));
        let (snap, hist) = sampler.sample();
        assert!(snap.mem_total > 0, "meminfo");
        assert!(snap.logical_cpus >= 1, "cores");
        assert!(
            snap.processes.iter().any(|row| row.pid == std::process::id() as i32),
            "missing self"
        );
        assert!(!snap.hostname.is_empty());
        assert!(hist.len() >= 1);
        assert!(snap.cpu_total.is_finite());
        assert!(snap.processes.iter().all(|row| row.net_bps.is_finite() && row.gpu.is_finite()));
        let has_card = fs::read_dir("/sys/class/drm").ok().is_some_and(|dir| {
            dir.flatten().any(|entry| {
                let name = entry.file_name().to_string_lossy().to_string();
                name.starts_with("card") && name[4..].chars().all(|c| c.is_ascii_digit())
            })
        });
        if has_card {
            assert!(snap.gpus.iter().any(|gpu| gpu.busy.is_some()), "drm card produced no GPU sample");
        }
    }
}
