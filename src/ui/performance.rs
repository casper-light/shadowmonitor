//! Performance page: a device rail and one large chart.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{DrawingArea, Orientation};
use crate::format::{bytes, memory_pair, percent, rate, uptime};
use crate::model::{HistSnapshot, Snapshot};
use crate::ui::spark;

const CPU: (f64, f64, f64) = (0.275, 0.812, 0.957);
const MEM: (f64, f64, f64) = (0.608, 0.549, 1.0);
const DISK: (f64, f64, f64) = (0.957, 0.706, 0.275);
const NET: (f64, f64, f64) = (0.310, 0.820, 0.545);
const GPU: (f64, f64, f64) = (1.0, 0.478, 0.659);
const BAT: (f64, f64, f64) = (0.714, 0.863, 0.294);
const NPU: (f64, f64, f64) = (0.98, 0.56, 0.25);
const SENS: (f64, f64, f64) = (0.95, 0.42, 0.42);

type MemSegs = (Vec<(f64, (f64, f64, f64))>, f64);

struct Device {
    key: String,
    button: gtk4::ToggleButton,
    value: gtk4::Label,
    sub: gtk4::Label,
    series: Rc<RefCell<Vec<f32>>>,
    color: (f64, f64, f64),
    ceiling: Option<f32>,
}

pub struct PerformancePage {
    pub root: gtk4::Box,
    rail: gtk4::Box,
    devices: RefCell<Vec<Device>>,
    selected: Rc<Cell<usize>>,
    title: gtk4::Label,
    aside: gtk4::Label,
    stats: gtk4::Grid,
    plot: DrawingArea,
    plot_series: Rc<RefCell<Vec<f32>>>,
    plot_color: Rc<Cell<(f64, f64, f64)>>,
    plot_ceiling: Rc<Cell<i32>>,
    dark: Rc<Cell<bool>>,
    privacy: Cell<bool>,
    detail_plot: DrawingArea,
    detail_cores: Rc<RefCell<Vec<(String, f32)>>>,
    detail_mem_segs: Rc<RefCell<MemSegs>>,
    detail_engines: Rc<RefCell<Vec<(String, f32)>>>,
    detail_kind: Rc<Cell<u8>>,
    extra: gtk4::Label,
}

impl PerformancePage {
    pub fn new() -> Self {
        let rail = gtk4::Box::new(Orientation::Vertical, 0);
        rail.add_css_class("rail");
        let rail_scroll = gtk4::ScrolledWindow::new();
        rail_scroll.set_child(Some(&rail));
        rail_scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        rail_scroll.set_size_request(160, -1);
        rail_scroll.set_propagate_natural_width(false);
        rail_scroll.set_propagate_natural_height(false);
        rail_scroll.set_vexpand(true);

        let title = gtk4::Label::new(Some("CPU"));
        title.add_css_class("page-title");
        title.set_xalign(0.0);
        let aside = gtk4::Label::new(None);
        aside.add_css_class("ink-2");
        aside.set_hexpand(true);
        aside.set_xalign(1.0);
        aside.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        aside.set_width_chars(8);
        let head = gtk4::Box::new(Orientation::Horizontal, 8);
        head.append(&title);
        head.append(&aside);

        let plot_series = Rc::new(RefCell::new(Vec::new()));
        let plot_color = Rc::new(Cell::new(CPU));
        let plot_ceiling = Rc::new(Cell::new(100));
        let dark = Rc::new(Cell::new(true));
        let plot = DrawingArea::new();
        plot.add_css_class("plot");
        plot.set_content_height(190);
        plot.set_hexpand(true);
        let series = Rc::clone(&plot_series);
        let color = Rc::clone(&plot_color);
        let ceiling = Rc::clone(&plot_ceiling);
        let plot_dark = Rc::clone(&dark);
        plot.set_draw_func(move |_, cr, width, height| {
            let max = if ceiling.get() < 0 { None } else { Some(ceiling.get() as f32) };
            spark::plot(cr, width, height, &series.borrow(), max, color.get(), plot_dark.get());
        });

        let detail_kind = Rc::new(Cell::new(0u8));
        let detail_cores = Rc::new(RefCell::new(Vec::new()));
        let detail_mem_segs: Rc<RefCell<MemSegs>> =
            Rc::new(RefCell::new((Vec::new(), 0.0)));
        let detail_engines = Rc::new(RefCell::new(Vec::new()));
        let detail_plot = DrawingArea::new();
        detail_plot.add_css_class("plot");
        detail_plot.set_hexpand(true);
        detail_plot.set_visible(false);
        detail_plot.set_content_height(120);
        let kind = Rc::clone(&detail_kind);
        let cores = Rc::clone(&detail_cores);
        let mem_segs = Rc::clone(&detail_mem_segs);
        let engines = Rc::clone(&detail_engines);
        let detail_dark = Rc::clone(&dark);
        detail_plot.set_draw_func(move |_, cr, width, height| {
            let is_dark = detail_dark.get();
            match kind.get() {
                1 => spark::cores(cr, width, height, &cores.borrow(), is_dark),
                2 => {
                    let (segs, total) = mem_segs.borrow().clone();
                    spark::stacked_bar(cr, width, height, &segs, total, is_dark);
                }
                3 => spark::labeled_bars(cr, width, height, &engines.borrow(), GPU, is_dark),
                _ => {}
            }
        });

        let stats = gtk4::Grid::new();
        stats.set_column_spacing(22);
        stats.set_row_spacing(2);
        stats.set_margin_top(8);
        stats.set_column_homogeneous(true);

        let extra = gtk4::Label::new(None);
        extra.set_xalign(0.0);
        extra.set_yalign(0.0);
        extra.set_wrap(true);
        extra.set_selectable(true);
        extra.add_css_class("ink-2");
        extra.add_css_class("num");
        extra.set_margin_top(8);

        let main = gtk4::Box::new(Orientation::Vertical, 8);
        main.add_css_class("panel");
        main.set_hexpand(true);
        main.set_vexpand(true);
        main.append(&head);
        main.append(&plot);
        main.append(&detail_plot);
        main.append(&stats);
        main.append(&extra);

        let main_scroll = gtk4::ScrolledWindow::new();
        main_scroll.set_child(Some(&main));
        main_scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        main_scroll.set_vexpand(true);
        main_scroll.set_hexpand(true);
        main_scroll.set_propagate_natural_width(false);
        main_scroll.set_propagate_natural_height(false);

        let root = gtk4::Box::new(Orientation::Horizontal, 0);
        root.set_overflow(gtk4::Overflow::Hidden);
        root.append(&rail_scroll);
        root.append(&main_scroll);

        Self {
            root,
            rail,
            devices: RefCell::new(Vec::new()),
            selected: Rc::new(Cell::new(0)),
            title,
            aside,
            stats,
            plot,
            plot_series,
            plot_color,
            plot_ceiling,
            dark,
            privacy: Cell::new(false),
            detail_plot,
            detail_cores,
            detail_mem_segs,
            detail_engines,
            detail_kind,
            extra,
        }
    }

    pub fn set_dark(&self, dark: bool) {
        self.dark.set(dark);
        self.plot.queue_draw();
        self.detail_plot.queue_draw();
    }

    pub fn set_privacy(&self, privacy: bool) {
        self.privacy.set(privacy);
    }

    pub fn update(&self, snap: &Snapshot, hist: &HistSnapshot) {
        let keys = device_keys(snap);
        let same = self.devices.borrow().len() == keys.len()
            && self.devices.borrow().iter().zip(keys.iter()).all(|(device, key)| device.key == *key);
        if !same {
            self.rebuild_rail(snap);
        }
        self.fill(snap, hist);
    }

    fn rebuild_rail(&self, snap: &Snapshot) {
        while let Some(child) = self.rail.first_child() {
            self.rail.remove(&child);
        }
        let mut devices = Vec::new();
        let mut index = 0usize;
        let mut push = |devices: &mut Vec<Device>, key: String, name: &str, color: (f64, f64, f64), ceiling: Option<f32>| {
            let button = rail_button(name);
            let value = labeled(&button, true);
            let sub = labeled(&button, false);
            let series = Rc::new(RefCell::new(Vec::new()));
            let draw = button
                .child()
                .and_then(|child| child.last_child())
                .and_downcast::<DrawingArea>()
                .expect("spark");
            let series_draw = Rc::clone(&series);
            draw.set_draw_func(move |_, cr, width, height| {
                spark::series(cr, width, height, &series_draw.borrow(), ceiling, color);
            });
            let selected = Rc::clone(&self.selected);
            let rail_buttons = self.rail.clone();
            let this_index = index;
            button.connect_clicked(move |button| {
                selected.set(this_index);
                let mut child = rail_buttons.first_child();
                while let Some(widget) = child {
                    if let Some(other) = widget.downcast_ref::<gtk4::ToggleButton>() {
                        other.set_active(other == button);
                    }
                    child = widget.next_sibling();
                }
                button.activate_action("win.refresh", None).ok();
            });
            if index == 0 {
                button.set_active(true);
            }
            self.rail.append(&button);
            devices.push(Device { key, button, value, sub, series, color, ceiling });
            index += 1;
        };
        push(&mut devices, "cpu".into(), "CPU", CPU, Some(100.0));
        push(&mut devices, "mem".into(), "Memory", MEM, Some(100.0));
        for disk in &snap.disks {
            push(&mut devices, format!("disk:{}", disk.name), &disk.name, DISK, None);
        }
        for net in &snap.nets {
            push(&mut devices, format!("net:{}", net.name), &net.label, NET, None);
        }
        for gpu in &snap.gpus {
            push(&mut devices, format!("gpu:{}", gpu.name), &gpu.name, GPU, Some(100.0));
        }
        for npu in &snap.npus {
            push(&mut devices, format!("npu:{}", npu.name), &npu.name, NPU, Some(100.0));
        }
        if let Some(bat) = &snap.battery {
            push(&mut devices, format!("bat:{}", bat.name), "Battery", BAT, Some(100.0));
        }
        if has_sensors(snap) {
            push(&mut devices, "sensors".into(), "Sensors", SENS, None);
        }
        *self.devices.borrow_mut() = devices;
        if self.selected.get() >= self.devices.borrow().len() {
            self.selected.set(0);
        }
    }

    fn fill(&self, snap: &Snapshot, hist: &HistSnapshot) {
        let hide = self.privacy.get();
        let psi_cpu = snap.psi_cpu;
        let psi_mem = snap.psi_mem;
        let psi_io = snap.psi_io;
        let anon_used = snap
            .mem
            .used
            .saturating_sub(snap.mem.buffers)
            .saturating_sub(snap.mem.slab);
        *self.detail_mem_segs.borrow_mut() = (
            vec![
                (anon_used as f64, MEM),
                (snap.mem.buffers as f64, (0.31, 0.82, 0.55)),
                (snap.mem.cached as f64, (0.28, 0.72, 0.96)),
                (snap.mem.slab as f64, (0.96, 0.71, 0.28)),
            ],
            snap.mem.total as f64,
        );
        *self.detail_cores.borrow_mut() = snap
            .cores
            .iter()
            .map(|core| (core.name.clone(), core.util))
            .collect();
        let disk: Vec<f32> = hist.disk_r.iter().zip(hist.disk_w.iter()).map(|(r, w)| r + w).collect();
        let net: Vec<f32> = hist.net_rx.iter().zip(hist.net_tx.iter()).map(|(r, t)| r + t).collect();
        let threads: i64 = snap.processes.iter().map(|row| row.threads as i64).sum();
        for device in self.devices.borrow().iter() {
            match device.key.as_str() {
                "cpu" => {
                    device.value.set_label(&format!("{:.0}%", snap.cpu_total));
                    let freq = snap
                        .cpu_info
                        .cur_mhz
                        .map(|m| format!("  {:.2} GHz", m / 1000.0))
                        .unwrap_or_default();
                    device.sub.set_label(&format!("{} cores{freq}", snap.logical_cpus));
                    *device.series.borrow_mut() = hist.cpu.to_vec();
                    device.button.queue_draw();
                }
                "mem" => {
                    device.value.set_label(&bytes(snap.mem_used));
                    let pct = if snap.mem_total == 0 { 0.0 } else { snap.mem_used as f64 / snap.mem_total as f64 * 100.0 };
                    device.sub.set_label(&format!("{pct:.0}% of {}", bytes(snap.mem_total)));
                    *device.series.borrow_mut() = hist.mem.to_vec();
                    device.button.queue_draw();
                }
                other if other.starts_with("disk:") => {
                    let name = &other[5..];
                    if let Some(disk_row) = snap.disks.iter().find(|disk| disk.name == name) {
                        device.value.set_label(&rate(disk_row.read_bps + disk_row.write_bps));
                        device.sub.set_label(&format!("R {}  W {}", rate(disk_row.read_bps), rate(disk_row.write_bps)));
                    }
                    *device.series.borrow_mut() = disk.clone();
                    device.button.queue_draw();
                }
                other if other.starts_with("net:") => {
                    let name = &other[4..];
                    if let Some(net_row) = snap.nets.iter().find(|net| net.name == name) {
                        device.value.set_label(&rate(net_row.rx_bps + net_row.tx_bps));
                        let rates = format!("R {}  S {}", rate(net_row.rx_bps), rate(net_row.tx_bps));
                        let sub = if hide || net_row.detail.is_empty() {
                            rates
                        } else {
                            format!("{}   {rates}", net_row.detail)
                        };
                        device.sub.set_label(&sub);
                    }
                    *device.series.borrow_mut() = net.clone();
                    device.button.queue_draw();
                }
                other if other.starts_with("gpu:") => {
                    let name = &other[4..];
                    if let Some(gpu) = snap.gpus.iter().find(|gpu| gpu.name == name) {
                        device.value.set_label(&gpu.busy.map(|busy| format!("{busy:.0}%")).unwrap_or_else(|| "0%".into()));
                        let mut sub = memory_pair(gpu.vram_used, gpu.vram_total);
                        if let Some(mhz) = gpu.clock_mhz.filter(|mhz| *mhz > 0) {
                            sub = format!("{sub}  {mhz} MHz");
                        }
                        device.sub.set_label(&sub);
                    }
                    *device.series.borrow_mut() = hist.gpu.to_vec();
                    device.button.queue_draw();
                }
                other if other.starts_with("npu:") => {
                    let name = &other[4..];
                    if let Some(npu) = snap.npus.iter().find(|n| n.name == name) {
                        device.value.set_label(
                            &npu.busy
                                .map(|b| format!("{b:.0}%"))
                                .unwrap_or_else(|| "Idle".into()),
                        );
                        device.sub.set_label(
                            &npu.freq_mhz
                                .map(|m| format!("{m} MHz"))
                                .unwrap_or_else(|| npu.driver.clone()),
                        );
                    }
                    *device.series.borrow_mut() = Vec::new();
                    device.button.queue_draw();
                }
                other if other.starts_with("bat:") => {
                    if let Some(bat) = &snap.battery {
                        device.value.set_label(&format!("{:.0}%", bat.percent));
                        device.sub.set_label(&bat.status);
                        *device.series.borrow_mut() = hist.bat.to_vec();
                        device.button.queue_draw();
                    }
                }
                "sensors" => {
                    let top = snap.temps.first().map(|t| format!("{:.0} °C", t.celsius)).unwrap_or_else(|| "—".into());
                    let fan = snap.fans.first().map(|f| format!("{} RPM", f.rpm)).unwrap_or_default();
                    device.value.set_label(&top);
                    device.sub.set_label(&fan);
                    *device.series.borrow_mut() = Vec::new();
                    device.button.queue_draw();
                }
                _ => {}
            }
        }

        let index = self.selected.get().min(self.devices.borrow().len().saturating_sub(1));
        let Some(device) = self.devices.borrow().get(index).map(|device| {
            (device.key.clone(), device.color, device.ceiling, device.series.borrow().clone())
        }) else {
            return;
        };
        self.plot_color.set(device.1);
        self.plot_ceiling.set(device.2.map(|value| value as i32).unwrap_or(-1));
        *self.plot_series.borrow_mut() = device.3;
        self.plot.set_visible(device.0 != "sensors" && !device.0.starts_with("npu:"));
        self.plot.queue_draw();

        let mut extra_lines: Vec<String> = Vec::new();
        let (title, aside, pairs) = match device.0.as_str() {
            "cpu" => {
                let mut pairs = vec![
                    ("Utilization", percent(snap.cpu_total)),
                    ("Cores", format!("{} / {} threads", snap.cpu_info.physical_cores, snap.logical_cpus)),
                    ("Processes", snap.processes.iter().filter(|row| row.userspace).count().to_string()),
                    ("Threads", threads.to_string()),
                    ("Up time", uptime(snap.uptime_secs)),
                    ("Load", format!("{:.2}  {:.2}  {:.2}", snap.load[0], snap.load[1], snap.load[2])),
                ];
                if let Some(cur) = snap.cpu_info.cur_mhz {
                    pairs.push(("Clock", format!("{:.2} GHz", cur / 1000.0)));
                }
                if let Some(max) = snap.cpu_info.max_mhz {
                    pairs.push(("Max clock", format!("{:.2} GHz", max / 1000.0)));
                }
                if let Some(temp) = snap.temps.first() {
                    pairs.push(("Temperature", format!("{:.0} °C", temp.celsius)));
                }
                if !snap.cpu_info.governor.is_empty() {
                    pairs.push(("Governor", snap.cpu_info.governor.clone()));
                }
                if !snap.cpu_info.caches.is_empty() {
                    let cache_line = snap
                        .cpu_info
                        .caches
                        .iter()
                        .map(|(k, v)| format!("{k}: {v}"))
                        .collect::<Vec<_>>()
                        .join("   ");
                    extra_lines.push(format!("Cache   {cache_line}"));
                }
                if let Some(base) = snap.cpu_info.base_mhz {
                    extra_lines.push(format!(
                        "Base clock {:.2} GHz   Driver {}",
                        base / 1000.0,
                        if snap.cpu_info.driver.is_empty() { "—" } else { &snap.cpu_info.driver }
                    ));
                }
                ("CPU".into(), snap.cpu_model.clone(), pairs)
            }
            "mem" => {
                extra_lines.push("Breakdown: Used (violet)  ·  Buffers (green)  ·  Cached (blue)  ·  Slab (amber)".into());
                if !snap.mem.swaps.is_empty() {
                    extra_lines.push(String::new());
                    extra_lines.push("Swap devices".into());
                    for sw in &snap.mem.swaps {
                        let tag = if sw.is_zram { " (zRAM)" } else { "" };
                        extra_lines.push(format!(
                            "{}{tag}   {} / {}",
                            sw.name,
                            bytes(sw.used),
                            bytes(sw.total)
                        ));
                    }
                }
                (
                    "Memory".into(),
                    bytes(snap.mem_total),
                    vec![
                        ("In use", bytes(snap.mem.used)),
                        ("Used", percent(if snap.mem.total == 0 { 0.0 } else { snap.mem.used as f32 / snap.mem.total as f32 * 100.0 })),
                        ("Cached", bytes(snap.mem.cached)),
                        ("Available", bytes(snap.mem.available)),
                        ("Buffers", bytes(snap.mem.buffers)),
                        ("Reclaimable slab", bytes(snap.mem.slab)),
                        ("Shared", bytes(snap.mem.shmem)),
                        ("Swap", format!("{} / {}", bytes(snap.mem.swap_used), bytes(snap.mem.swap_total))),
                    ],
                )
            }
            other if other.starts_with("disk:") => {
                let name = other[5..].to_string();
                let row = snap.disks.iter().find(|disk| disk.name == name);
                let aside = row
                    .map(|r| {
                        let kind = match r.rotational {
                            Some(false) => if r.name.starts_with("nvme") { "NVMe SSD" } else { "SSD" },
                            Some(true) => "HDD",
                            None => "Disk",
                        };
                        if r.model.is_empty() { kind.to_string() } else { format!("{} · {kind}", r.model) }
                    })
                    .unwrap_or_else(|| "Disk".into());
                if !snap.filesystems.is_empty() {
                    extra_lines.push("Mounted filesystems".into());
                    for fs in &snap.filesystems {
                        let pct = if fs.total > 0 { fs.used as f32 / fs.total as f32 * 100.0 } else { 0.0 };
                        extra_lines.push(format!(
                            "{:<14} {:<7} {} / {} ({:.0}%)   free {}",
                            fs.mount,
                            fs.fstype,
                            bytes(fs.used),
                            bytes(fs.total),
                            pct,
                            bytes(fs.available),
                        ));
                    }
                }
                (
                    name.clone(),
                    aside,
                    row.map(|row| {
                        vec![
                            ("Read", rate(row.read_bps)),
                            ("Write", rate(row.write_bps)),
                            ("Total read", bytes(row.read_total)),
                            ("Total written", bytes(row.write_total)),
                            ("Capacity", bytes(row.capacity)),
                        ]
                    })
                    .unwrap_or_default(),
                )
            }
            other if other.starts_with("net:") => {
                let name = &other[4..];
                let row = snap.nets.iter().find(|net| net.name == name);
                let title = row.map(|net| net.label.clone()).unwrap_or_else(|| name.to_string());
                let aside = row
                    .map(|net| {
                        if hide || net.detail.is_empty() {
                            if net.driver.is_empty() { "Network".into() } else { net.driver.clone() }
                        } else {
                            net.detail.clone()
                        }
                    })
                    .unwrap_or_else(|| "Network".into());
                let mut pairs = Vec::new();
                if let Some(net) = row {
                    pairs.push(("Received", rate(net.rx_bps)));
                    pairs.push(("Sent", rate(net.tx_bps)));
                    pairs.push(("Total received", bytes(net.rx_total)));
                    pairs.push(("Total sent", bytes(net.tx_total)));
                    if let Some(mbps) = net.speed_mbps {
                        pairs.push(("Link speed", format!("{mbps} Mb/s")));
                    }
                    if let Some(mtu) = net.mtu {
                        pairs.push(("MTU", mtu.to_string()));
                    }
                    if !hide && !net.addrs.is_empty() {
                        extra_lines.push("Addresses".into());
                        for addr in &net.addrs {
                            extra_lines.push(addr.clone());
                        }
                    } else if hide {
                        extra_lines.push("Addresses hidden (privacy mode)".into());
                    }
                }
                (title, aside, pairs)
            }
            other if other.starts_with("gpu:") => {
                let name = &other[4..];
                let mut engines_list = Vec::new();
                let (aside, pairs) = snap
                    .gpus
                    .iter()
                    .find(|gpu| gpu.name == name)
                    .map(|gpu| {
                        let mut pairs = vec![
                            ("Utilization", gpu.busy.map(percent).unwrap_or_else(|| "0%".into())),
                            ("Memory", memory_pair(gpu.vram_used, gpu.vram_total)),
                        ];
                        if let Some(mhz) = gpu.clock_mhz {
                            pairs.push(("Clock", format!("{mhz} MHz")));
                        }
                        if let Some(w) = gpu.power_watts {
                            pairs.push(("Power", format!("{w:.1} W")));
                        }
                        if !gpu.driver.is_empty() {
                            pairs.push(("Driver", gpu.driver.clone()));
                        }
                        if !gpu.pci_slot.is_empty() {
                            pairs.push(("PCI slot", gpu.pci_slot.clone()));
                        }
                        engines_list = gpu
                            .engines
                            .iter()
                            .map(|(n, v)| ((*n).to_string(), *v))
                            .collect();
                        ("GPU".into(), pairs)
                    })
                    .unwrap_or_else(|| ("GPU".into(), Vec::new()));
                *self.detail_engines.borrow_mut() = engines_list;
                (name.to_string(), aside, pairs)
            }
            other if other.starts_with("npu:") => {
                let name = &other[4..];
                let pairs = snap
                    .npus
                    .iter()
                    .find(|npu| npu.name == name)
                    .map(|npu| {
                        let mut p = vec![
                            ("Utilization", npu.busy.map(percent).unwrap_or_else(|| "Unavailable".into())),
                            ("Driver", npu.driver.clone()),
                        ];
                        if let Some(f) = npu.freq_mhz {
                            p.push(("Clock", format!("{f} MHz")));
                        }
                        if let Some(m) = npu.max_freq_mhz {
                            p.push(("Max clock", format!("{m} MHz")));
                        }
                        if !npu.pci_slot.is_empty() {
                            p.push(("PCI slot", npu.pci_slot.clone()));
                        }
                        p
                    })
                    .unwrap_or_default();
                (name.to_string(), "Neural Processing Unit".into(), pairs)
            }
            other if other.starts_with("bat:") => {
                let bat = snap.battery.as_ref();
                let mut pairs = Vec::new();
                if let Some(bat) = bat {
                    pairs.push(("Charge", format!("{:.0}%", bat.percent)));
                    pairs.push(("Power", bat.watts.map(|w| format!("{w:.1} W")).unwrap_or_else(|| "—".into())));
                    if let Some(h) = bat.health_pct {
                        pairs.push(("Health", format!("{h:.0}%")));
                    }
                    if let Some(c) = bat.cycles {
                        pairs.push(("Cycle count", c.to_string()));
                    }
                    if let Some(v) = bat.voltage_v {
                        pairs.push(("Voltage", format!("{v:.2} V")));
                    }
                    if let Some(eta) = bat.eta_secs {
                        pairs.push(("Time remaining", uptime(eta)));
                    }
                    if let (Some(now), Some(full), Some(design)) =
                        (bat.energy_now_wh, bat.energy_full_wh, bat.energy_design_wh)
                    {
                        extra_lines.push(format!(
                            "Energy   {now:.1} Wh now  ·  {full:.1} Wh full  ·  {design:.1} Wh design"
                        ));
                    }
                }
                let aside = bat
                    .map(|b| {
                        if b.model.is_empty() {
                            b.status.clone()
                        } else {
                            format!("{} · {}", b.model, b.status)
                        }
                    })
                    .unwrap_or_default();
                ("Battery".into(), aside, pairs)
            }
            "sensors" => {
                if !snap.fans.is_empty() {
                    extra_lines.push("Fans".into());
                    for fan in &snap.fans {
                        extra_lines.push(format!("  {:<28} {} RPM", fan.label, fan.rpm));
                    }
                }
                if !snap.temps.is_empty() {
                    if !extra_lines.is_empty() {
                        extra_lines.push(String::new());
                    }
                    extra_lines.push("Temperatures".into());
                    for temp in &snap.temps {
                        extra_lines.push(format!("  {:<28} {:.0} °C", temp.label, temp.celsius));
                    }
                }
                if !snap.voltages.is_empty() {
                    if !extra_lines.is_empty() {
                        extra_lines.push(String::new());
                    }
                    extra_lines.push("Voltages".into());
                    for v in &snap.voltages {
                        extra_lines.push(format!("  {:<28} {:.2} V", v.label, v.volts));
                    }
                }
                if !snap.powers.is_empty() {
                    if !extra_lines.is_empty() {
                        extra_lines.push(String::new());
                    }
                    extra_lines.push("Power".into());
                    for pw in &snap.powers {
                        extra_lines.push(format!("  {:<28} {:.1} W", pw.label, pw.watts));
                    }
                }
                ("Fans & Sensors".into(), "hwmon".into(), Vec::new())
            }
            _ => ("Performance".into(), String::new(), Vec::new()),
        };
        let mut pairs = pairs;
        if device.0 == "cpu" {
            pairs.extend([
                ("CPU pressure", percent(psi_cpu)),
                ("Memory pressure", percent(psi_mem)),
                ("IO pressure", percent(psi_io)),
            ]);
        }
        let detail_kind = if device.0 == "cpu" && !self.detail_cores.borrow().is_empty() {
            1
        } else if device.0 == "mem" {
            2
        } else if device.0.starts_with("gpu:") && !self.detail_engines.borrow().is_empty() {
            3
        } else {
            0
        };
        self.detail_kind.set(detail_kind);
        self.detail_plot.set_visible(detail_kind != 0);
        if detail_kind == 1 {
            let core_rows = self.detail_cores.borrow().len().div_ceil(4).max(1) as i32;
            self.detail_plot.set_content_height((core_rows * 32 + 8).clamp(48, 168));
        } else if detail_kind == 2 {
            self.detail_plot.set_content_height(24);
        } else if detail_kind == 3 {
            let eng_rows = self.detail_engines.borrow().len().div_ceil(3).max(1) as i32;
            self.detail_plot.set_content_height((eng_rows * 36 + 8).clamp(44, 140));
        }
        self.detail_plot.queue_draw();
        self.title.set_label(&title);
        self.aside.set_label(&aside);
        paint_stats(&self.stats, &pairs);
        self.extra.set_label(&extra_lines.join("\n"));
        self.extra.set_visible(!extra_lines.is_empty());
    }
}

fn paint_stats(grid: &gtk4::Grid, pairs: &[(&str, String)]) {
    let mut children = Vec::new();
    let mut child = grid.first_child();
    while let Some(widget) = child {
        children.push(widget.clone());
        child = widget.next_sibling();
    }
    let reusable = children.len() == pairs.len() * 2
        && pairs.iter().enumerate().all(|(index, (key, _))| {
            children[index * 2]
                .downcast_ref::<gtk4::Label>()
                .is_some_and(|label| label.label().as_str() == *key)
                && children[index * 2 + 1].downcast_ref::<gtk4::Label>().is_some()
        });
    if reusable {
        for (index, (_, value)) in pairs.iter().enumerate() {
            let Some(reading) = children[index * 2 + 1].downcast_ref::<gtk4::Label>() else {
                continue;
            };
            if reading.label().as_str() != value.as_str() {
                reading.set_label(value);
            }
        }
        return;
    }
    while let Some(child) = grid.first_child() {
        grid.remove(&child);
    }
    for (index, (key, value)) in pairs.iter().enumerate() {
        let column = (index % 4) as i32;
        let row = ((index / 4) * 2) as i32;
        let name = gtk4::Label::new(Some(key));
        name.add_css_class("ink-3");
        name.set_xalign(0.0);
        let reading = gtk4::Label::new(Some(value));
        reading.add_css_class("stat-value");
        reading.set_xalign(0.0);
        reading.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        grid.attach(&name, column, row, 1, 1);
        grid.attach(&reading, column, row + 1, 1, 1);
    }
}

fn has_sensors(snap: &Snapshot) -> bool {
    !snap.fans.is_empty() || !snap.temps.is_empty() || !snap.voltages.is_empty() || !snap.powers.is_empty()
}

fn device_keys(snap: &Snapshot) -> Vec<String> {
    let mut keys = vec!["cpu".into(), "mem".into()];
    keys.extend(snap.disks.iter().map(|disk| format!("disk:{}", disk.name)));
    keys.extend(snap.nets.iter().map(|net| format!("net:{}", net.name)));
    keys.extend(snap.gpus.iter().map(|gpu| format!("gpu:{}", gpu.name)));
    keys.extend(snap.npus.iter().map(|npu| format!("npu:{}", npu.name)));
    if let Some(bat) = &snap.battery {
        keys.push(format!("bat:{}", bat.name));
    }
    if has_sensors(snap) {
        keys.push("sensors".into());
    }
    keys
}

fn rail_button(name: &str) -> gtk4::ToggleButton {
    let button = gtk4::ToggleButton::new();
    button.add_css_class("rail-item");
    button.set_hexpand(true);
    let box_ = gtk4::Box::new(Orientation::Horizontal, 8);
    let text = gtk4::Box::new(Orientation::Vertical, 0);
    text.set_hexpand(true);
    let title = gtk4::Label::new(Some(name));
    title.set_xalign(0.0);
    title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    let value = gtk4::Label::new(Some("—"));
    value.add_css_class("ink-2");
    value.add_css_class("num");
    value.set_xalign(0.0);
    let sub = gtk4::Label::new(Some(""));
    sub.add_css_class("ink-3");
    sub.add_css_class("num");
    sub.set_xalign(0.0);
    sub.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    text.append(&title);
    text.append(&value);
    text.append(&sub);
    let spark = DrawingArea::new();
    spark.set_content_width(72);
    spark.set_content_height(28);
    spark.set_valign(gtk4::Align::Center);
    box_.append(&text);
    box_.append(&spark);
    button.set_child(Some(&box_));
    button
}

fn labeled(button: &gtk4::ToggleButton, value: bool) -> gtk4::Label {
    let child = button.child().and_downcast::<gtk4::Box>().expect("rail box");
    let text = child.first_child().and_downcast::<gtk4::Box>().expect("text");
    let widget = if value { text.first_child().and_then(|widget| widget.next_sibling()) } else { text.last_child() };
    widget.and_downcast::<gtk4::Label>().expect("label")
}
