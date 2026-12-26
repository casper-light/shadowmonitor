//! One-second samples from `/proc`, `/sys`, and `systemctl`.
//!
//! The sampler thread never touches GTK. It publishes an immutable snapshot
//! the interface clones by `Arc`.

use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::format::state_label;
use crate::model::{
    BatterySample, ConnRow, CoreSample, CpuInfo, DiskSample, FanSample, FsSample, GpuSample,
    HistSnapshot, MemInfo, NetSample, NpuSample, PowerSample, ProcessRow, Publish, ServiceRow,
    Snapshot, SwapDevice, TempSample, TopAt, UserSummary, VoltageSample, HISTORY_CAP,
};
use crate::parse::{
    busiest_engine, cpu_util, display_name, engine_percents, iface_connected, is_whole_disk,
    json_escape, parse_cpu_line, parse_diskstats_line, parse_drm_fdinfo, parse_ip_addrs,
    parse_loadavg, parse_meminfo_kb, parse_netdev_line, parse_proc_stat, parse_psi_avg10,
    parse_real_mounts, parse_smaps_rollup_pss_kb, parse_socket_line, parse_ss_byte_totals,
    parse_swaps, shorten_cgroup, CpuTimes, ENGINE_NAMES, GPU_ENGINES,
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
    ip_cache: Option<(Instant, HashMap<String, Vec<String>>)>,
    npu_busy_prev: HashMap<String, u64>,
    logged_users: HashSet<String>,
    filesystems: Vec<FsSample>,
    users: HashMap<u32, String>,
    services: Vec<ServiceRow>,
    startup: Vec<crate::model::StartupRow>,
    service_ttl: u8,
    startup_ttl: u8,
    fs_ttl: u8,
    who_ttl: u8,
    use_pss: bool,
    hist: HistBuilder,
    hostname: String,
    kernel: String,
    cpu_model: String,
    cpu_caches: Vec<(String, String)>,
    physical_cores: usize,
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
            ip_cache: None,
            npu_busy_prev: HashMap::new(),
            logged_users: HashSet::new(),
            filesystems: Vec::new(),
            users: HashMap::new(),
            services: Vec::new(),
            startup: Vec::new(),
            service_ttl: 0,
            startup_ttl: 0,
            fs_ttl: 0,
            who_ttl: 0,
            use_pss: false,
            hist: HistBuilder::new(),
            hostname: read_trim("/proc/sys/kernel/hostname"),
            kernel: read_trim("/proc/sys/kernel/osrelease"),
            cpu_model: read_cpu_model(),
            cpu_caches: read_cpu_caches(),
            physical_cores: read_physical_cores(),
            my_uid: unsafe { libc::getuid() },
        }
    }

    pub fn set_use_pss(&mut self, use_pss: bool) {
        self.use_pss = use_pss;
    }

    pub fn refresh_aux(&mut self) {
        self.service_ttl = 0;
        self.startup_ttl = 0;
        self.fs_ttl = 0;
        self.who_ttl = 0;
        self.ip_cache = None;
    }

    pub fn sample(&mut self) -> (Snapshot, HistSnapshot) {
        let started = Instant::now();
        let dt = self.at.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
        let have_delta = dt > 0.02;

        let (cpu_total, cores) = self.read_cpu(have_delta);
        let cpu_info = read_cpu_info(
            self.physical_cores,
            cores.len().max(1),
            &self.cpu_caches,
        );
        let mem = read_memory();
        let (disks, disk_read_bps, disk_write_bps) = self.read_disks(have_delta, dt);
        self.refresh_filesystems();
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
        self.refresh_logged_users();
        let users = summarize_users(&processes, &self.logged_users);

        let load = fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|text| parse_loadavg(&text))
            .unwrap_or([0.0; 3]);
        let uptime_secs = fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|text| text.split_whitespace().next()?.parse::<f64>().ok())
            .map(|secs| secs as u64)
            .unwrap_or(0);
        let (temps, fans, voltages, powers) = read_hwmon();
        let gpus = read_gpus(dt, &gpu_delta, &gpu_resident);
        let npus = self.read_npus(have_delta, dt);
        let battery = read_battery();
        let btime = read_btime();
        let processes = stamp_start(processes, btime, self.hz);

        if have_delta {
            let mem_pct = pct(mem.used, mem.total);
            let swap_pct = pct(mem.swap_used, mem.swap_total);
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
            cpu_info,
            logical_cpus: cores.len().max(1),
            uptime_secs,
            load,
            cpu_total,
            cores,
            mem_total: mem.total,
            mem_used: mem.used,
            mem_available: mem.available,
            mem_cached: mem.cached,
            swap_total: mem.swap_total,
            swap_used: mem.swap_used,
            mem,
            open_fds,
            psi_cpu: read_psi("/proc/pressure/cpu"),
            psi_mem: read_psi("/proc/pressure/memory"),
            psi_io: read_psi("/proc/pressure/io"),
            disks,
            filesystems: self.filesystems.clone(),
            nets,
            disk_read_bps,
            disk_write_bps,
            net_rx_bps,
            net_tx_bps,
            temps,
            fans,
            voltages,
            powers,
            gpus,
            npus,
            battery,
            users,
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
                model: read_disk_model(name),
                capacity: read_disk_capacity(name),
                rotational: read_disk_rotational(name),
                read_bps,
                write_bps,
                read_total: sectors_r.saturating_mul(512),
                write_total: sectors_w.saturating_mul(512),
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
            let (speed_mbps, mtu, driver) = read_iface_meta(name);
            rows.push(NetSample {
                name: name.to_string(),
                label: String::new(),
                detail: String::new(),
                rx_bps,
                tx_bps,
                rx_total: rx,
                tx_total: tx,
                speed_mbps,
                mtu,
                driver,
                addrs: Vec::new(),
            });
        }
        self.nets = next;
        let ips = self.cached_ips();
        for row in &mut rows {
            if let Some(addrs) = ips.get(&row.name) {
                row.addrs = addrs.clone();
            }
        }
        label_links(&mut rows, &mut self.ssids);
        rows.sort_by(|a, b| a.label.cmp(&b.label).then(a.name.cmp(&b.name)));
        (rows, rx_sum, tx_sum)
    }

    fn cached_ips(&mut self) -> HashMap<String, Vec<String>> {
        if let Some((at, map)) = &self.ip_cache {
            if at.elapsed() < Duration::from_secs(8) {
                return map.clone();
            }
        }
        let map = read_ip_addrs();
        self.ip_cache = Some((Instant::now(), map.clone()));
        map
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
            let mut proc_fds = 0u32;
            let mut gpu_now: Vec<(String, [u64; GPU_ENGINES])> = Vec::new();
            if userspace {
                let (seen, slots) = scan_task_fds(pid, &mut inodes);
                open_fds = open_fds.saturating_add(seen);
                proc_fds = seen.min(u32::MAX as u64) as u32;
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
            let cgroup = read_cgroup(pid);
            let app = userspace && is_session_app_text(&cgroup);
            let pss = if self.use_pss && userspace {
                read_pss_bytes(pid)
            } else {
                None
            };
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
                pss,
                vsz: raw.vsize,
                open_fds: proc_fds,
                cgroup: shorten_cgroup(&cgroup),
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

    fn refresh_filesystems(&mut self) {
        if self.fs_ttl > 0 {
            self.fs_ttl -= 1;
            return;
        }
        self.filesystems = read_filesystems();
        self.fs_ttl = 3;
    }

    fn refresh_logged_users(&mut self) {
        if self.who_ttl > 0 {
            self.who_ttl -= 1;
            return;
        }
        self.logged_users = read_logged_users();
        self.who_ttl = 5;
    }

    fn read_npus(&mut self, have_delta: bool, dt: f64) -> Vec<NpuSample> {
        let mut npus = Vec::new();
        let Ok(dir) = fs::read_dir("/sys/class/accel") else {
            return npus;
        };
        for entry in dir.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with("accel") {
                continue;
            }
            let device = entry.path().join("device");
            let uevent = fs::read_to_string(device.join("uevent")).unwrap_or_default();
            let driver = uevent_value(&uevent, "DRIVER").unwrap_or("accel").to_string();
            let pci_slot = uevent_value(&uevent, "PCI_SLOT_NAME").unwrap_or("").to_string();
            let freq_mhz = read_u64(device.join("npu_current_frequency_mhz"))
                .or_else(|| read_u64(device.join("freq_mhz")))
                .map(|v| v as u32);
            let max_freq_mhz = read_u64(device.join("npu_max_frequency_mhz"))
                .or_else(|| read_u64(device.join("max_freq_mhz")))
                .map(|v| v as u32);
            let busy = read_u64(device.join("npu_busy_time_us")).and_then(|now_us| {
                let prev = self.npu_busy_prev.insert(name.clone(), now_us);
                if have_delta && dt > 0.0 {
                    prev.map(|p| {
                        let delta_us = now_us.saturating_sub(p) as f64;
                        ((delta_us / (dt * 1_000_000.0)) * 100.0).clamp(0.0, 100.0) as f32
                    })
                } else {
                    None
                }
            });
            let display = match driver.as_str() {
                "intel_vpu" => "Intel NPU".to_string(),
                "amdxdna" => "AMD NPU".to_string(),
                other => format!("NPU ({other})"),
            };
            npus.push(NpuSample {
                name: display,
                driver,
                pci_slot,
                busy,
                freq_mhz,
                max_freq_mhz,
            });
        }
        npus.sort_by(|a, b| a.name.cmp(&b.name));
        npus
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

fn read_memory() -> MemInfo {
    let text = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let total = parse_meminfo_kb(&text, "MemTotal") * 1024;
    let available = parse_meminfo_kb(&text, "MemAvailable") * 1024;
    let used = total.saturating_sub(available);
    let buffers = parse_meminfo_kb(&text, "Buffers") * 1024;
    let cached = parse_meminfo_kb(&text, "Cached") * 1024;
    let slab = parse_meminfo_kb(&text, "SReclaimable") * 1024;
    let shmem = parse_meminfo_kb(&text, "Shmem") * 1024;
    let swap_total = parse_meminfo_kb(&text, "SwapTotal") * 1024;
    let swap_free = parse_meminfo_kb(&text, "SwapFree") * 1024;
    let swaps = fs::read_to_string("/proc/swaps")
        .ok()
        .map(|s| {
            parse_swaps(&s)
                .into_iter()
                .map(|sw| SwapDevice {
                    name: sw.name,
                    total: sw.total_bytes,
                    used: sw.used_bytes,
                    is_zram: sw.is_zram,
                })
                .collect()
        })
        .unwrap_or_default();
    MemInfo {
        total,
        used,
        available,
        buffers,
        cached,
        slab,
        shmem,
        swap_total,
        swap_used: swap_total.saturating_sub(swap_free),
        swaps,
    }
}

fn read_cgroup(pid: i32) -> String {
    fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default()
}

/// Session and app scopes are user applications.
/// Services, system daemons, and kernel threads are background.
fn is_session_app_text(text: &str) -> bool {
    if text.contains("init.scope") || text.contains(".service") {
        return false;
    }
    text.contains("session-") || (text.contains(".scope") && text.contains("app-"))
}

fn read_pss_bytes(pid: i32) -> Option<u64> {
    let text = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).ok()?;
    parse_smaps_rollup_pss_kb(&text).map(|kb| kb.saturating_mul(1024))
}

fn read_physical_cores() -> usize {
    let text = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let mut pairs = HashSet::new();
    let mut pkg = None::<String>;
    let mut core = None::<String>;
    for line in text.lines() {
        if line.trim().is_empty() {
            if let (Some(p), Some(c)) = (pkg.take(), core.take()) {
                pairs.insert((p, c));
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            match k.trim() {
                "physical id" => pkg = Some(v.trim().to_string()),
                "core id" => core = Some(v.trim().to_string()),
                _ => {}
            }
        }
    }
    if let (Some(p), Some(c)) = (pkg, core) {
        pairs.insert((p, c));
    }
    pairs.len()
}

fn read_cpu_caches() -> Vec<(String, String)> {
    let Ok(dir) = fs::read_dir("/sys/devices/system/cpu/cpu0/cache") else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for entry in dir.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("index") {
            continue;
        }
        let path = entry.path();
        let level = read_trim(&path.join("level").to_string_lossy());
        let kind = read_trim(&path.join("type").to_string_lossy());
        let size = read_trim(&path.join("size").to_string_lossy());
        if !level.is_empty() && !size.is_empty() {
            let short = match kind.as_str() {
                "Data" => format!("L{level}d"),
                "Instruction" => format!("L{level}i"),
                _ => format!("L{level}"),
            };
            entries.push((short, size));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
}

fn read_cpu_info(
    physical_cores: usize,
    logical_cpus: usize,
    caches: &[(String, String)],
) -> CpuInfo {
    let cur_mhz = cpu_mhz_avg();
    let base_mhz = read_u64("/sys/devices/system/cpu/cpu0/cpufreq/base_frequency")
        .map(|khz| khz as f32 / 1000.0);
    let max_mhz = read_u64("/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq")
        .map(|khz| khz as f32 / 1000.0);
    let governor = read_trim("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor");
    let driver = read_trim("/sys/devices/system/cpu/cpu0/cpufreq/scaling_driver");
    CpuInfo {
        physical_cores: if physical_cores == 0 { logical_cpus } else { physical_cores },
        cur_mhz,
        base_mhz,
        max_mhz,
        governor,
        driver,
        caches: caches.to_vec(),
    }
}

fn cpu_mhz_avg() -> Option<f32> {
    let text = fs::read_to_string("/proc/cpuinfo").ok()?;
    let mut sum = 0.0_f32;
    let mut n = 0.0_f32;
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("cpu MHz") else { continue };
        let Some((_, value)) = rest.split_once(':') else { continue };
        if let Ok(mhz) = value.trim().parse::<f32>() {
            sum += mhz;
            n += 1.0;
        }
    }
    (n > 0.0).then_some(sum / n)
}

fn read_disk_model(name: &str) -> String {
    read_trim(&format!("/sys/block/{name}/device/model"))
}

fn read_disk_capacity(name: &str) -> u64 {
    read_u64(format!("/sys/block/{name}/size"))
        .map(|sectors| sectors.saturating_mul(512))
        .unwrap_or(0)
}

fn read_disk_rotational(name: &str) -> Option<bool> {
    match read_u64(format!("/sys/block/{name}/queue/rotational")) {
        Some(0) => Some(false),
        Some(1) => Some(true),
        _ => None,
    }
}

fn read_filesystems() -> Vec<FsSample> {
    let Ok(text) = fs::read_to_string("/proc/mounts") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for m in parse_real_mounts(&text) {
        let Ok(cpath) = CString::new(m.mount.as_str()) else {
            continue;
        };
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(cpath.as_ptr(), &mut st) } != 0 {
            continue;
        }
        let block = st.f_frsize as u64;
        let total = (st.f_blocks as u64).saturating_mul(block);
        let free = (st.f_bfree as u64).saturating_mul(block);
        let available = (st.f_bavail as u64).saturating_mul(block);
        if total == 0 {
            continue;
        }
        out.push(FsSample {
            mount: m.mount,
            fstype: m.fstype,
            total,
            used: total.saturating_sub(free),
            available,
        });
    }
    out
}

fn read_iface_meta(name: &str) -> (Option<u32>, Option<u32>, String) {
    if !safe_iface(name) {
        return (None, None, String::new());
    }
    let speed = fs::read_to_string(format!("/sys/class/net/{name}/speed"))
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .filter(|&v| v > 0)
        .map(|v| v as u32);
    let mtu = read_u64(format!("/sys/class/net/{name}/mtu")).map(|v| v as u32);
    let driver = fs::read_link(format!("/sys/class/net/{name}/device/driver"))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
    (speed, mtu, driver)
}

fn read_ip_addrs() -> HashMap<String, Vec<String>> {
    let Ok(output) = Command::new("ip").args(["-o", "addr", "show"]).output() else {
        return HashMap::new();
    };
    if !output.status.success() {
        return HashMap::new();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    parse_ip_addrs(&text)
}

fn read_logged_users() -> HashSet<String> {
    let Ok(output) = Command::new("who").output() else {
        return HashSet::new();
    };
    if !output.status.success() {
        return HashSet::new();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .filter_map(|line| line.split_whitespace().next().map(str::to_string))
        .collect()
}

fn summarize_users(processes: &[ProcessRow], logged: &HashSet<String>) -> Vec<UserSummary> {
    let mut by_uid: HashMap<u32, UserSummary> = HashMap::new();
    for row in processes {
        if !row.userspace {
            continue;
        }
        let entry = by_uid.entry(row.uid).or_insert_with(|| UserSummary {
            user: row.user.clone(),
            processes: 0,
            cpu: 0.0,
            rss: 0,
            logged_in: logged.contains(&row.user),
        });
        entry.processes += 1;
        entry.cpu += row.cpu;
        entry.rss = entry.rss.saturating_add(row.pss.unwrap_or(row.rss));
    }
    let mut list: Vec<UserSummary> = by_uid.into_values().collect();
    list.sort_by(|a, b| {
        b.logged_in
            .cmp(&a.logged_in)
            .then(b.rss.cmp(&a.rss))
            .then(a.user.cmp(&b.user))
    });
    list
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

fn read_hwmon() -> (Vec<TempSample>, Vec<FanSample>, Vec<VoltageSample>, Vec<PowerSample>) {
    let mut temps = Vec::new();
    let mut fans = Vec::new();
    let mut voltages = Vec::new();
    let mut powers = Vec::new();
    let Ok(dir) = fs::read_dir("/sys/class/hwmon") else {
        return (temps, fans, voltages, powers);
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
            let Some(stem) = file_name.strip_suffix("_input") else {
                continue;
            };
            let Ok(raw) = fs::read_to_string(entry.path()) else {
                continue;
            };
            let label = sensor_label(&path, &chip, stem);
            if stem.starts_with("temp") {
                if let Ok(milli) = raw.trim().parse::<i32>() {
                    if (1_000..=150_000).contains(&milli) {
                        temps.push(TempSample {
                            label,
                            celsius: milli as f32 / 1000.0,
                        });
                    }
                }
            } else if stem.starts_with("fan") {
                if let Ok(rpm) = raw.trim().parse::<u32>() {
                    fans.push(FanSample { label, rpm });
                }
            } else if stem.starts_with("in") {
                if let Ok(mv) = raw.trim().parse::<i64>() {
                    if (0..=500_000).contains(&mv) {
                        voltages.push(VoltageSample {
                            label,
                            volts: mv as f32 / 1000.0,
                        });
                    }
                }
            } else if stem.starts_with("power") {
                if let Ok(uw) = raw.trim().parse::<u64>() {
                    powers.push(PowerSample {
                        label,
                        watts: uw as f32 / 1_000_000.0,
                    });
                }
            }
        }
    }
    temps.sort_by(|a, b| a.label.cmp(&b.label));
    temps.dedup_by(|a, b| a.label == b.label);
    if temps.len() > 24 {
        temps.retain(|temp| {
            let label = temp.label.to_lowercase();
            ["package", "core", "cpu", "tctl", "composite", "gpu", "edge", "nvme", "junction", "pch", "wifi", "spd"]
                .iter()
                .any(|needle| label.contains(needle))
        });
    }
    temps.truncate(24);
    fans.sort_by(|a, b| a.label.cmp(&b.label));
    voltages.sort_by(|a, b| a.label.cmp(&b.label));
    powers.sort_by(|a, b| a.label.cmp(&b.label));
    (temps, fans, voltages, powers)
}

fn sensor_label(path: &Path, chip: &str, stem: &str) -> String {
    let label_path = path.join(format!("{stem}_label"));
    let sensor = fs::read_to_string(label_path)
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty());
    match (chip, sensor) {
        (chip, Some(sensor)) if !chip.is_empty() && sensor != chip => format!("{chip} {sensor}"),
        (_, Some(sensor)) => sensor,
        (chip, None) if !chip.is_empty() => format!("{chip} {stem}"),
        _ => stem.to_string(),
    }
}

fn read_device_power_watts(device: &Path) -> Option<f32> {
    let dir = fs::read_dir(device.join("hwmon")).ok()?;
    for entry in dir.flatten() {
        let p = entry.path();
        if let Some(uw) = read_u64(p.join("power1_average")).or_else(|| read_u64(p.join("power1_input"))) {
            return Some(uw as f32 / 1_000_000.0);
        }
    }
    None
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
        let fd_percents = delta_ns.get(&slot).map(|ns| engine_percents(ns, dt));
        let fd_busy = fd_percents.map(|p| busiest_engine(&p));
        let busy = sysfs_busy.or(fd_busy).or(Some(0.0));
        let engines: Vec<(&'static str, f32)> = fd_percents
            .map(|p| {
                ENGINE_NAMES
                    .iter()
                    .copied()
                    .zip(p.iter().copied())
                    .filter(|(_, val)| *val > 0.0)
                    .collect()
            })
            .unwrap_or_default();
        let sysfs_used = read_u64(device.join("mem_info_vram_used"));
        let vram_total = read_u64(device.join("mem_info_vram_total"));
        let vram_used = sysfs_used.or_else(|| resident.get(&slot).copied()).or(Some(0));
        let clock_mhz = read_u64(path.join("gt/gt0/rps_act_freq_mhz"))
            .or_else(|| read_u64(path.join("gt_act_freq_mhz")))
            .map(|mhz| mhz as u32);
        let power_watts = read_device_power_watts(&device);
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
                driver,
                pci_slot: slot,
                busy,
                vram_used,
                vram_total,
                clock_mhz,
                power_watts,
                engines,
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
        let model = read_trim(&path.join("model_name").to_string_lossy());
        let watts = read_watts(&path);
        let voltage_v = read_u64(path.join("voltage_now")).map(|uv| uv as f32 / 1_000_000.0);
        let cycles = read_u64(path.join("cycle_count")).map(|v| v as u32);
        let (energy_now_wh, energy_full_wh, energy_design_wh) = read_battery_energy(&path);
        let health_pct = energy_full_wh
            .zip(energy_design_wh)
            .filter(|(_, design)| *design > 0.0)
            .map(|(full, design)| (full / design * 100.0).clamp(0.0, 100.0));
        let eta_secs = match (status.as_str(), energy_now_wh, energy_full_wh, watts) {
            ("Discharging", Some(now), _, Some(w)) if w > 0.1 => Some((now / w * 3600.0) as u64),
            ("Charging", Some(now), Some(full), Some(w)) if w > 0.1 && full > now => {
                Some(((full - now) / w * 3600.0) as u64)
            }
            _ => None,
        };
        return Some(BatterySample {
            name: entry.file_name().to_string_lossy().to_string(),
            model,
            percent,
            status,
            watts,
            voltage_v,
            health_pct,
            cycles,
            energy_now_wh,
            energy_full_wh,
            energy_design_wh,
            eta_secs,
        });
    }
    None
}

fn read_battery_energy(path: &Path) -> (Option<f32>, Option<f32>, Option<f32>) {
    if let (Some(now), Some(full), Some(design)) = (
        read_u64(path.join("energy_now")),
        read_u64(path.join("energy_full")),
        read_u64(path.join("energy_full_design")),
    ) {
        return (
            Some(now as f32 / 1_000_000.0),
            Some(full as f32 / 1_000_000.0),
            Some(design as f32 / 1_000_000.0),
        );
    }
    if let (Some(v), Some(now), Some(full), Some(design)) = (
        read_u64(path.join("voltage_now")),
        read_u64(path.join("charge_now")),
        read_u64(path.join("charge_full")),
        read_u64(path.join("charge_full_design")),
    ) {
        let vf = v as f64 / 1_000_000.0;
        return (
            Some((now as f64 / 1_000_000.0 * vf) as f32),
            Some((full as f64 / 1_000_000.0 * vf) as f32),
            Some((design as f64 / 1_000_000.0 * vf) as f32),
        );
    }
    (None, None, None)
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
    use_pss: AtomicBool,
    interval_ms: AtomicU64,
    wake: Condvar,
    lock: Mutex<()>,
}

impl Control {
    pub fn new(interval_ms: u64, use_pss: bool) -> Arc<Self> {
        Arc::new(Self {
            stop: AtomicBool::new(false),
            refresh_aux: AtomicBool::new(false),
            use_pss: AtomicBool::new(use_pss),
            interval_ms: AtomicU64::new(interval_ms.clamp(250, 10_000)),
            wake: Condvar::new(),
            lock: Mutex::new(()),
        })
    }

    pub fn set_interval_ms(&self, ms: u64) {
        self.interval_ms.store(ms.clamp(250, 10_000), Ordering::SeqCst);
        self.poke();
    }

    pub fn set_use_pss(&self, use_pss: bool) {
        self.use_pss.store(use_pss, Ordering::SeqCst);
        self.poke();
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
                sampler.set_use_pss(control.use_pss.load(Ordering::SeqCst));
                if control.refresh_requested() {
                    sampler.refresh_aux();
                }
                let started = Instant::now();
                let (snap, hist) = sampler.sample();
                slot.store(Arc::new(snap), Arc::new(hist));
                let target = Duration::from_millis(control.interval_ms.load(Ordering::SeqCst));
                let rest = target.saturating_sub(started.elapsed());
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
    for npu in &snap.npus {
        println!(
            "npu {}  {}  freq {}",
            npu.name,
            npu.busy.map(|b| format!("{b:.1}%")).unwrap_or_else(|| "n/a".into()),
            npu.freq_mhz.map(|m| format!("{m} MHz")).unwrap_or_else(|| "n/a".into())
        );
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

pub fn dump_json() {
    let mut sampler = Sampler::new();
    let _ = sampler.sample();
    thread::sleep(Duration::from_millis(350));
    let (snap, _) = sampler.sample();
    let mut out = String::from("{");
    out.push_str(&format!(
        "\"hostname\":\"{}\",\"kernel\":\"{}\",\"cpu_model\":\"{}\",\"logical_cpus\":{},\"uptime_secs\":{},\"cpu_percent\":{:.2},\"mem_used\":{},\"mem_total\":{},\"swap_used\":{},\"swap_total\":{},\"disk_read_bps\":{:.1},\"disk_write_bps\":{:.1},\"net_rx_bps\":{:.1},\"net_tx_bps\":{:.1},\"processes\":{},\"connections\":{},\"services\":{},\"fans\":{},\"npus\":{},\"sample_ms\":{}",
        json_escape(&snap.hostname),
        json_escape(&snap.kernel),
        json_escape(&snap.cpu_model),
        snap.logical_cpus,
        snap.uptime_secs,
        snap.cpu_total,
        snap.mem_used,
        snap.mem_total,
        snap.swap_used,
        snap.swap_total,
        snap.disk_read_bps,
        snap.disk_write_bps,
        snap.net_rx_bps,
        snap.net_tx_bps,
        snap.processes.len(),
        snap.connections.len(),
        snap.services.len(),
        snap.fans.len(),
        snap.npus.len(),
        snap.sample_ms,
    ));
    out.push('}');
    println!("{out}");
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
