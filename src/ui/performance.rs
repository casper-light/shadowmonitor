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
    detail_plot: DrawingArea,
    detail_cores: Rc<RefCell<Vec<(String, f32)>>>,
    detail_swap: Rc<RefCell<Vec<f32>>>,
    detail_kind: Rc<Cell<u8>>,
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
        let plot = DrawingArea::new();
        plot.add_css_class("plot");
        plot.set_content_height(280);
        plot.set_hexpand(true);
        let series = Rc::clone(&plot_series);
        let color = Rc::clone(&plot_color);
        let ceiling = Rc::clone(&plot_ceiling);
        plot.set_draw_func(move |_, cr, width, height| {
            let max = if ceiling.get() < 0 { None } else { Some(ceiling.get() as f32) };
            spark::plot(cr, width, height, &series.borrow(), max, color.get(), true);
        });

        let detail_kind = Rc::new(Cell::new(0u8));
        let detail_cores = Rc::new(RefCell::new(Vec::new()));
        let detail_swap = Rc::new(RefCell::new(Vec::new()));
        let detail_plot = DrawingArea::new();
        detail_plot.add_css_class("plot");
        detail_plot.set_hexpand(true);
        detail_plot.set_visible(false);
        detail_plot.set_content_height(120);
        let kind = Rc::clone(&detail_kind);
        let cores = Rc::clone(&detail_cores);
        let swap = Rc::clone(&detail_swap);
        detail_plot.set_draw_func(move |_, cr, width, height| match kind.get() {
            1 => spark::cores(cr, width, height, &cores.borrow()),
            2 => spark::plot(cr, width, height, &swap.borrow(), Some(100.0), MEM, true),
            _ => {}
        });

        let stats = gtk4::Grid::new();
        stats.set_column_spacing(22);
        stats.set_row_spacing(2);
        stats.set_margin_top(8);
        stats.set_column_homogeneous(true);

        let main = gtk4::Box::new(Orientation::Vertical, 8);
        main.add_css_class("panel");
        main.set_hexpand(true);
        main.set_vexpand(true);
        main.append(&head);
        main.append(&plot);
        main.append(&detail_plot);
        main.append(&stats);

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
            detail_plot,
            detail_cores,
            detail_swap,
            detail_kind,
        }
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
        if let Some(bat) = &snap.battery {
            push(&mut devices, format!("bat:{}", bat.name), "Battery", BAT, Some(100.0));
        }
        *self.devices.borrow_mut() = devices;
        if self.selected.get() >= self.devices.borrow().len() {
            self.selected.set(0);
        }
    }

    fn fill(&self, snap: &Snapshot, hist: &HistSnapshot) {
        let psi_cpu = snap.psi_cpu;
        let psi_mem = snap.psi_mem;
        let psi_io = snap.psi_io;
        *self.detail_swap.borrow_mut() = hist.swap.iter().copied().collect();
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
                    device.sub.set_label(&format!("{} cores", snap.logical_cpus));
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
                        let sub = if net_row.detail.is_empty() {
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
                other if other.starts_with("bat:") => {
                    if let Some(bat) = &snap.battery {
                        device.value.set_label(&format!("{:.0}%", bat.percent));
                        device.sub.set_label(&bat.status);
                        *device.series.borrow_mut() = hist.bat.to_vec();
                        device.button.queue_draw();
                    }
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
        self.plot.queue_draw();

        let (title, aside, pairs) = match device.0.as_str() {
            "cpu" => (
                "CPU".into(),
                snap.cpu_model.clone(),
                vec![
                    ("Utilization", percent(snap.cpu_total)),
                    ("Logical processors", snap.logical_cpus.to_string()),
                    ("Processes", snap.processes.iter().filter(|row| row.userspace).count().to_string()),
                    ("Threads", threads.to_string()),
                    ("Up time", uptime(snap.uptime_secs)),
                    ("Load", format!("{:.2}  {:.2}  {:.2}", snap.load[0], snap.load[1], snap.load[2])),
                ],
            ),
            "mem" => (
                "Memory".into(),
                bytes(snap.mem_total),
                vec![
                    ("In use", bytes(snap.mem_used)),
                    ("Used", percent(if snap.mem_total == 0 { 0.0 } else { snap.mem_used as f32 / snap.mem_total as f32 * 100.0 })),
                    ("Cached", bytes(snap.mem_cached)),
                    ("Available", bytes(snap.mem_available)),
                    ("Swap", format!("{} / {}", bytes(snap.swap_used), bytes(snap.swap_total))),
                ],
            ),
            other if other.starts_with("disk:") => {
                let name = other[5..].to_string();
                let row = snap.disks.iter().find(|disk| disk.name == name);
                (
                    name.clone(),
                    "Disk".into(),
                    row.map(|row| {
                        vec![
                            ("Read", rate(row.read_bps)),
                            ("Write", rate(row.write_bps)),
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
                        if net.detail.is_empty() {
                            "Network".into()
                        } else {
                            net.detail.clone()
                        }
                    })
                    .unwrap_or_else(|| "Network".into());
                (
                    title,
                    aside,
                    row.map(|net| vec![("Received", rate(net.rx_bps)), ("Sent", rate(net.tx_bps))])
                        .unwrap_or_default(),
                )
            }
            other if other.starts_with("gpu:") => {
                let name = &other[4..];
                let pairs = snap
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
                        pairs
                    })
                    .unwrap_or_default();
                (name.to_string(), "GPU".into(), pairs)
            }
            other if other.starts_with("bat:") => (
                "Battery".into(),
                snap.battery.as_ref().map(|bat| bat.status.clone()).unwrap_or_default(),
                snap.battery
                    .as_ref()
                    .map(|bat| {
                        vec![
                            ("Charge", format!("{:.0}%", bat.percent)),
                            ("Power", bat.watts.map(|w| format!("{w:.1} W")).unwrap_or_else(|| "—".into())),
                        ]
                    })
                    .unwrap_or_default(),
            ),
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
        } else {
            0
        };
        self.detail_kind.set(detail_kind);
        self.detail_plot.set_visible(detail_kind != 0);
        if detail_kind == 1 {
            let rows = self.detail_cores.borrow().len().max(1) as i32;
            self.detail_plot.set_content_height((rows * 36).clamp(72, 280));
        } else if detail_kind == 2 {
            self.detail_plot.set_content_height(120);
        }
        self.detail_plot.queue_draw();
        self.title.set_label(&title);
        self.aside.set_label(&aside);
        paint_stats(&self.stats, &pairs);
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

fn device_keys(snap: &Snapshot) -> Vec<String> {
    let mut keys = vec!["cpu".into(), "mem".into()];
    keys.extend(snap.disks.iter().map(|disk| format!("disk:{}", disk.name)));
    keys.extend(snap.nets.iter().map(|net| format!("net:{}", net.name)));
    keys.extend(snap.gpus.iter().map(|gpu| format!("gpu:{}", gpu.name)));
    if let Some(bat) = &snap.battery {
        keys.push(format!("bat:{}", bat.name));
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
