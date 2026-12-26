//! Snapshot types shared by the sampler and the interface.
//!
//! Rates are bytes per second or a percentage of one logical CPU, matching
//! the way `top` reports a process that can exceed 100% on a multi-core machine.

use std::sync::Arc;

pub const HISTORY_CAP: usize = 1800;

#[derive(Clone, Debug, Default)]
pub struct CpuInfo {
    pub physical_cores: usize,
    pub cur_mhz: Option<f32>,
    pub base_mhz: Option<f32>,
    pub max_mhz: Option<f32>,
    pub governor: String,
    pub driver: String,
    pub caches: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default)]
pub struct SwapDevice {
    pub name: String,
    pub total: u64,
    pub used: u64,
    pub is_zram: bool,
}

#[derive(Clone, Debug, Default)]
pub struct MemInfo {
    pub total: u64,
    pub used: u64,
    pub available: u64,
    pub buffers: u64,
    pub cached: u64,
    pub slab: u64,
    pub shmem: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub swaps: Vec<SwapDevice>,
}

#[derive(Clone, Debug)]
pub struct CoreSample {
    pub name: String,
    pub util: f32,
}

#[derive(Clone, Debug)]
pub struct DiskSample {
    pub name: String,
    pub model: String,
    pub capacity: u64,
    pub rotational: Option<bool>,
    pub read_bps: f64,
    pub write_bps: f64,
    pub read_total: u64,
    pub write_total: u64,
}

#[derive(Clone, Debug)]
pub struct FsSample {
    pub mount: String,
    pub fstype: String,
    pub total: u64,
    pub used: u64,
    pub available: u64,
}

#[derive(Clone, Debug)]
pub struct NetSample {
    /// Kernel interface name, such as `wlan0`.
    pub name: String,
    /// What the user sees: `Wi-Fi` or `Ethernet`.
    pub label: String,
    /// SSID when this is a joined wireless network.
    pub detail: String,
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub rx_total: u64,
    pub tx_total: u64,
    pub speed_mbps: Option<u32>,
    pub mtu: Option<u32>,
    pub driver: String,
    pub addrs: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct TempSample {
    pub label: String,
    pub celsius: f32,
}

#[derive(Clone, Debug)]
pub struct FanSample {
    pub label: String,
    pub rpm: u32,
}

#[derive(Clone, Debug)]
pub struct VoltageSample {
    pub label: String,
    pub volts: f32,
}

#[derive(Clone, Debug)]
pub struct PowerSample {
    pub label: String,
    pub watts: f32,
}

#[derive(Clone, Debug)]
pub struct GpuSample {
    pub name: String,
    pub driver: String,
    pub pci_slot: String,
    /// Busiest engine, 0–100. `None` only when the machine has no measurable GPU.
    pub busy: Option<f32>,
    pub vram_used: Option<u64>,
    pub vram_total: Option<u64>,
    /// Actual render clock. `Some(0)` means the clock is gated.
    pub clock_mhz: Option<u32>,
    pub power_watts: Option<f32>,
    pub engines: Vec<(&'static str, f32)>,
}

#[derive(Clone, Debug)]
pub struct NpuSample {
    pub name: String,
    pub driver: String,
    pub pci_slot: String,
    pub busy: Option<f32>,
    pub freq_mhz: Option<u32>,
    pub max_freq_mhz: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct BatterySample {
    pub name: String,
    pub model: String,
    pub percent: f32,
    pub status: String,
    pub watts: Option<f32>,
    pub voltage_v: Option<f32>,
    pub health_pct: Option<f32>,
    pub cycles: Option<u32>,
    pub energy_now_wh: Option<f32>,
    pub energy_full_wh: Option<f32>,
    pub energy_design_wh: Option<f32>,
    pub eta_secs: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct UserSummary {
    pub user: String,
    pub processes: usize,
    pub cpu: f32,
    pub rss: u64,
    pub logged_in: bool,
}

#[derive(Clone, Debug)]
pub struct ProcessRow {
    pub pid: i32,
    pub ppid: i32,
    pub uid: u32,
    pub user: String,
    pub name: String,
    pub cmdline: String,
    pub exe: String,
    pub state: char,
    pub state_label: String,
    pub threads: i32,
    pub cpu: f32,
    pub rss: u64,
    pub pss: Option<u64>,
    pub vsz: u64,
    pub open_fds: u32,
    pub cgroup: String,
    pub read_bps: f64,
    pub write_bps: f64,
    /// Combined send and receive rate for sockets owned by this process.
    pub net_bps: f64,
    /// Busiest GPU engine, as a percentage of one engine.
    pub gpu: f32,
    /// Per-engine percentages. Index matches `parse::engine_slot`.
    pub gpu_engines: [f32; 8],
    /// Resident GPU memory in bytes (dedicated, or shared system memory on Intel).
    pub gpu_mem: u64,
    pub nice: i32,
    pub start_ticks: u64,
    pub started_unix: u64,
    /// Userspace task. Kernel threads have neither a command line nor an executable.
    pub userspace: bool,
    /// Foreground session process, as opposed to a service or another user's daemon.
    pub app: bool,
}

#[derive(Clone, Debug)]
pub struct ConnRow {
    pub proto: String,
    pub local: String,
    pub remote: String,
    pub state: String,
    pub pid: i32,
    pub process: String,
    pub inode: u64,
}

#[derive(Clone, Debug)]
pub struct ServiceRow {
    pub unit: String,
    pub load: String,
    pub active: String,
    pub sub: String,
    pub description: String,
    pub enabled: String,
    pub user_unit: bool,
}

#[derive(Clone, Debug)]
pub struct StartupRow {
    pub name: String,
    pub exec: String,
    pub file_name: String,
    pub hidden: bool,
    pub source: String,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub hostname: String,
    pub kernel: String,
    pub arch: String,
    pub cpu_model: String,
    pub cpu_info: CpuInfo,
    pub logical_cpus: usize,
    pub uptime_secs: u64,
    pub load: [f64; 3],
    pub cpu_total: f32,
    pub cores: Vec<CoreSample>,
    pub mem_total: u64,
    pub mem_used: u64,
    pub mem_available: u64,
    pub mem_cached: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub mem: MemInfo,
    pub open_fds: u64,
    pub psi_cpu: f32,
    pub psi_mem: f32,
    pub psi_io: f32,
    pub disks: Vec<DiskSample>,
    pub filesystems: Vec<FsSample>,
    pub nets: Vec<NetSample>,
    pub disk_read_bps: f64,
    pub disk_write_bps: f64,
    pub net_rx_bps: f64,
    pub net_tx_bps: f64,
    pub temps: Vec<TempSample>,
    pub fans: Vec<FanSample>,
    pub voltages: Vec<VoltageSample>,
    pub powers: Vec<PowerSample>,
    pub gpus: Vec<GpuSample>,
    pub npus: Vec<NpuSample>,
    pub battery: Option<BatterySample>,
    pub users: Vec<UserSummary>,
    pub processes: Vec<ProcessRow>,
    pub connections: Vec<ConnRow>,
    pub services: Vec<ServiceRow>,
    pub startup: Vec<StartupRow>,
    pub sample_ms: u128,
    pub my_uid: u32,
}

impl Snapshot {
    pub fn empty() -> Self {
        Self {
            hostname: String::new(),
            kernel: String::new(),
            arch: std::env::consts::ARCH.to_string(),
            cpu_model: String::new(),
            cpu_info: CpuInfo::default(),
            logical_cpus: 1,
            uptime_secs: 0,
            load: [0.0; 3],
            cpu_total: 0.0,
            cores: Vec::new(),
            mem_total: 0,
            mem_used: 0,
            mem_available: 0,
            mem_cached: 0,
            swap_total: 0,
            swap_used: 0,
            mem: MemInfo::default(),
            open_fds: 0,
            psi_cpu: 0.0,
            psi_mem: 0.0,
            psi_io: 0.0,
            disks: Vec::new(),
            filesystems: Vec::new(),
            nets: Vec::new(),
            disk_read_bps: 0.0,
            disk_write_bps: 0.0,
            net_rx_bps: 0.0,
            net_tx_bps: 0.0,
            temps: Vec::new(),
            fans: Vec::new(),
            voltages: Vec::new(),
            powers: Vec::new(),
            gpus: Vec::new(),
            npus: Vec::new(),
            battery: None,
            users: Vec::new(),
            processes: Vec::new(),
            connections: Vec::new(),
            services: Vec::new(),
            startup: Vec::new(),
            sample_ms: 0,
            my_uid: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct TopAt {
    pub pid: i32,
    pub name: Arc<str>,
    pub cpu: f32,
    pub rss: u64,
    pub net_bps: f64,
    pub gpu: f32,
}

/// Frozen chart series. Each `Arc` is replaced as a whole on the next sample.
#[derive(Clone, Debug)]
pub struct HistSnapshot {
    pub cpu: Arc<[f32]>,
    pub mem: Arc<[f32]>,
    pub swap: Arc<[f32]>,
    pub disk_r: Arc<[f32]>,
    pub disk_w: Arc<[f32]>,
    pub net_rx: Arc<[f32]>,
    pub net_tx: Arc<[f32]>,
    pub gpu: Arc<[f32]>,
    /// Battery charge, or negative when the machine has no battery.
    pub bat: Arc<[f32]>,
    pub tops: Arc<[Arc<[TopAt]>]>,
}

impl HistSnapshot {
    pub fn empty() -> Self {
        Self {
            cpu: Arc::from([]),
            mem: Arc::from([]),
            swap: Arc::from([]),
            disk_r: Arc::from([]),
            disk_w: Arc::from([]),
            net_rx: Arc::from([]),
            net_tx: Arc::from([]),
            gpu: Arc::from([]),
            bat: Arc::from([]),
            tops: Arc::from([]),
        }
    }

    pub fn len(&self) -> usize {
        self.cpu.len()
    }
}

#[derive(Clone, Debug)]
pub struct Publish {
    pub snap: Arc<Snapshot>,
    pub hist: Arc<HistSnapshot>,
    pub gen: u64,
}
