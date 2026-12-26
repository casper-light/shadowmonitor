//! Components, settings, and about, in the same chrome as the other pages.

use std::cell::Cell;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::Orientation;

use crate::config::{Config, ThemeMode, INTERVAL_OPTIONS_MS};
use crate::format::{bytes, percent};
use crate::model::Snapshot;
use crate::ui::processes::ProcessPage;

pub struct ComponentPage {
    pub root: gtk4::ScrolledWindow,
    body: gtk4::Label,
    privacy: Cell<bool>,
}

impl ComponentPage {
    pub fn new(privacy: bool) -> Self {
        let body = gtk4::Label::new(Some("Reading hardware…"));
        body.set_xalign(0.0);
        body.set_yalign(0.0);
        body.set_wrap(true);
        body.set_selectable(true);
        body.add_css_class("num");
        let page = gtk4::Box::new(Orientation::Vertical, 8);
        page.add_css_class("panel");
        let title = gtk4::Label::new(Some("Components & Users"));
        title.add_css_class("page-title");
        title.set_xalign(0.0);
        page.append(&title);
        page.append(&body);
        let root = gtk4::ScrolledWindow::new();
        root.set_child(Some(&page));
        Self {
            root,
            body,
            privacy: Cell::new(privacy),
        }
    }

    pub fn set_privacy(&self, privacy: bool) {
        self.privacy.set(privacy);
    }

    pub fn update(&self, snap: &Snapshot) {
        let hide = self.privacy.get();
        let host = if hide { "Hidden (privacy mode)" } else { &snap.hostname };
        let mut lines = vec![
            host.to_string(),
            format!("{}   {}", snap.kernel, snap.arch),
            String::new(),
            "Processor".into(),
            snap.cpu_model.clone(),
            format!(
                "{} physical cores, {} logical processors{}",
                snap.cpu_info.physical_cores,
                snap.logical_cpus,
                if snap.cpu_info.governor.is_empty() {
                    String::new()
                } else {
                    format!("   governor: {}", snap.cpu_info.governor)
                }
            ),
        ];
        if !snap.cpu_info.caches.is_empty() {
            let cache_str = snap
                .cpu_info
                .caches
                .iter()
                .map(|(k, v)| format!("{k} {v}"))
                .collect::<Vec<_>>()
                .join("  ·  ");
            lines.push(format!("Cache: {cache_str}"));
        }
        lines.push(String::new());
        lines.push("Memory".into());
        lines.push(format!(
            "{} total, {} used, {} buffers, {} cached, {} slab",
            bytes(snap.mem.total),
            bytes(snap.mem.used),
            bytes(snap.mem.buffers),
            bytes(snap.mem.cached),
            bytes(snap.mem.slab),
        ));
        if !snap.mem.swaps.is_empty() {
            for sw in &snap.mem.swaps {
                let tag = if sw.is_zram { " (zRAM)" } else { "" };
                lines.push(format!("Swap {}{tag}: {} / {}", sw.name, bytes(sw.used), bytes(sw.total)));
            }
        }
        if !snap.disks.is_empty() {
            lines.push(String::new());
            lines.push("Storage".into());
            for disk in &snap.disks {
                let kind = match disk.rotational {
                    Some(false) => if disk.name.starts_with("nvme") { "NVMe" } else { "SSD" },
                    Some(true) => "HDD",
                    None => "Disk",
                };
                let model = if disk.model.is_empty() { String::new() } else { format!("   {}", disk.model) };
                lines.push(format!("{}   {kind}   {}{model}", disk.name, bytes(disk.capacity)));
            }
        }
        if !snap.filesystems.is_empty() {
            lines.push(String::new());
            lines.push("Filesystems".into());
            for fs in &snap.filesystems {
                let pct = if fs.total > 0 { fs.used as f32 / fs.total as f32 * 100.0 } else { 0.0 };
                lines.push(format!(
                    "{:<16} {:<8} {} / {} ({:.0}%)",
                    fs.mount,
                    fs.fstype,
                    bytes(fs.used),
                    bytes(fs.total),
                    pct,
                ));
            }
        }
        if !snap.nets.is_empty() {
            lines.push(String::new());
            lines.push("Network".into());
            for net in &snap.nets {
                let mut meta = vec![net.label.clone()];
                if !hide && !net.detail.is_empty() {
                    meta.push(net.detail.clone());
                }
                if let Some(mbps) = net.speed_mbps {
                    meta.push(format!("{mbps} Mb/s"));
                }
                if !net.driver.is_empty() {
                    meta.push(net.driver.clone());
                }
                lines.push(meta.join("   "));
                if !hide && !net.addrs.is_empty() {
                    lines.push(format!("  {}", net.addrs.join("  ·  ")));
                }
            }
        }
        for gpu in &snap.gpus {
            lines.push(String::new());
            lines.push("GPU".into());
            let busy = gpu.busy.map(|value| format!("{value:.0}%")).unwrap_or_else(|| "0%".into());
            let clock = gpu.clock_mhz.map(|mhz| format!("   {mhz} MHz")).unwrap_or_default();
            let power = gpu.power_watts.map(|w| format!("   {w:.1} W")).unwrap_or_default();
            lines.push(format!(
                "{} ({})   {}   {}{clock}{power}",
                gpu.name,
                gpu.driver,
                busy,
                crate::format::memory_pair(gpu.vram_used, gpu.vram_total)
            ));
        }
        for npu in &snap.npus {
            lines.push(String::new());
            lines.push("NPU".into());
            let busy = npu.busy.map(|value| format!("{value:.0}%")).unwrap_or_else(|| "n/a".into());
            let freq = npu.freq_mhz.map(|m| format!("   {m} MHz")).unwrap_or_default();
            lines.push(format!("{} ({})   {busy}{freq}", npu.name, npu.driver));
        }
        if let Some(bat) = &snap.battery {
            lines.push(String::new());
            lines.push("Battery".into());
            let health = bat.health_pct.map(|h| format!("   health {h:.0}%")).unwrap_or_default();
            let cycles = bat.cycles.map(|c| format!("   {c} cycles")).unwrap_or_default();
            lines.push(format!("{}  {:.0}%  {}{health}{cycles}", bat.name, bat.percent, bat.status));
        }
        if !snap.users.is_empty() {
            lines.push(String::new());
            lines.push("Users".into());
            for u in &snap.users {
                let state = if u.logged_in { "active" } else { "daemon" };
                lines.push(format!(
                    "{:<16} {:<7} {:>3} procs   {:>6} CPU   {}",
                    u.user,
                    state,
                    u.processes,
                    percent(u.cpu),
                    bytes(u.rss)
                ));
            }
        }
        if !snap.fans.is_empty() {
            lines.push(String::new());
            lines.push("Fans".into());
            for fan in &snap.fans {
                lines.push(format!("{}   {} RPM", fan.label, fan.rpm));
            }
        }
        if !snap.temps.is_empty() {
            lines.push(String::new());
            lines.push("Temperatures".into());
            for temp in &snap.temps {
                lines.push(format!("{}   {:.0} °C", temp.label, temp.celsius));
            }
        }
        if !snap.voltages.is_empty() {
            lines.push(String::new());
            lines.push("Voltages".into());
            for v in &snap.voltages {
                lines.push(format!("{}   {:.2} V", v.label, v.volts));
            }
        }
        if !snap.powers.is_empty() {
            lines.push(String::new());
            lines.push("Power".into());
            for pw in &snap.powers {
                lines.push(format!("{}   {:.1} W", pw.label, pw.watts));
            }
        }
        self.body.set_label(&lines.join("\n"));
    }
}

pub struct SettingsCallbacks {
    pub on_theme: Rc<dyn Fn(ThemeMode)>,
    pub on_interval: Rc<dyn Fn(u64)>,
    pub on_pss: Rc<dyn Fn(bool)>,
    pub on_privacy: Rc<dyn Fn(bool)>,
    pub on_kernel: Rc<dyn Fn(bool)>,
}

pub struct SettingsPage {
    pub root: gtk4::ScrolledWindow,
    kernel_switch: gtk4::Switch,
}

impl SettingsPage {
    pub fn new(cfg: &Config, processes: &Rc<ProcessPage>, cb: SettingsCallbacks) -> Self {
        let page = gtk4::Box::new(Orientation::Vertical, 0);
        page.add_css_class("panel");
        let title = gtk4::Label::new(Some("Settings"));
        title.add_css_class("page-title");
        title.set_xalign(0.0);
        title.set_margin_bottom(8);
        page.append(&title);

        let theme = gtk4::DropDown::from_strings(&["Dark", "Light", "Follow system"]);
        theme.set_selected(cfg.theme.index());
        theme.set_valign(gtk4::Align::Center);
        let on_theme = cb.on_theme;
        theme.connect_selected_notify(move |drop| on_theme(ThemeMode::from_index(drop.selected())));
        page.append(&row_widget("Theme", "Switch between dark, light, or your desktop color scheme.", &theme));

        let interval = gtk4::DropDown::from_strings(&["0.5 seconds", "1 second", "2 seconds", "5 seconds"]);
        interval.set_selected(cfg.interval_index());
        interval.set_valign(gtk4::Align::Center);
        let on_interval = cb.on_interval;
        interval.connect_selected_notify(move |drop| {
            let ms = INTERVAL_OPTIONS_MS.get(drop.selected() as usize).copied().unwrap_or(1000);
            on_interval(ms);
        });
        page.append(&row_widget("Refresh interval", "How often live metrics and graphs are sampled.", &interval));

        let kernel = gtk4::Switch::new();
        kernel.set_active(cfg.show_kernel);
        kernel.set_valign(gtk4::Align::Center);
        let processes_k = Rc::clone(processes);
        let on_kernel = cb.on_kernel;
        kernel.connect_active_notify(move |switch| {
            let active = switch.is_active();
            processes_k.set_kernel(active);
            on_kernel(active);
        });
        page.append(&row_widget(
            "Kernel threads",
            "List them with background processes. They stay hidden in the Apps view until this is on.",
            &kernel,
        ));

        let pss = gtk4::Switch::new();
        pss.set_active(cfg.use_pss);
        pss.set_valign(gtk4::Align::Center);
        let on_pss = cb.on_pss;
        pss.connect_active_notify(move |switch| on_pss(switch.is_active()));
        page.append(&row_widget(
            "Accurate memory (PSS)",
            "Read proportional set size from smaps_rollup when permitted so shared libraries are not double-counted.",
            &pss,
        ));

        let privacy = gtk4::Switch::new();
        privacy.set_active(cfg.privacy_mode);
        privacy.set_valign(gtk4::Align::Center);
        let on_privacy = cb.on_privacy;
        privacy.connect_active_notify(move |switch| on_privacy(switch.is_active()));
        page.append(&row_widget(
            "Privacy mode",
            "Hide hostname, Wi-Fi SSID, and IP addresses across the interface for screenshots or screen sharing.",
            &privacy,
        ));

        page.append(&row(
            "File use",
            "Open the menu and choose Find file use… to inspect which processes hold a file open or mapped.",
        ));
        page.append(&row(
            "Config file",
            "Preferences are saved automatically to ~/.config/shadowmonitor/settings.conf.",
        ));

        let root = gtk4::ScrolledWindow::new();
        root.set_child(Some(&page));
        Self {
            root,
            kernel_switch: kernel,
        }
    }

    pub fn set_kernel(&self, active: bool) {
        if self.kernel_switch.is_active() != active {
            self.kernel_switch.set_active(active);
        }
    }
}

pub struct AboutPage {
    pub root: gtk4::Box,
}

impl AboutPage {
    pub fn new() -> Self {
        let page = gtk4::Box::new(Orientation::Vertical, 6);
        page.add_css_class("panel");
        page.set_halign(gtk4::Align::Center);
        page.set_valign(gtk4::Align::Center);
        page.set_size_request(-1, -1);
        let name = gtk4::Label::new(Some("ShadowMonitor"));
        name.add_css_class("page-title");
        let version = gtk4::Label::new(Some(&format!("Version {}", env!("CARGO_PKG_VERSION"))));
        version.add_css_class("ink-2");
        let body = gtk4::Label::new(Some(
            "A system monitor for Arch Linux. Processes, performance, connections, services, startup apps, and a short history are read from /proc and /sys.",
        ));
        body.set_wrap(true);
        body.set_justify(gtk4::Justification::Center);
        body.set_max_width_chars(48);
        let copy = gtk4::Label::new(Some("© 2026 Casper Light"));
        copy.add_css_class("ink-3");
        let license = gtk4::Label::new(Some("GNU AGPL-3.0-or-later"));
        license.add_css_class("ink-3");
        let link = gtk4::Label::new(Some("<a href=\"https://github.com/casper-light/shadowmonitor\">github.com/casper-light/shadowmonitor</a>"));
        link.set_use_markup(true);
        page.append(&name);
        page.append(&version);
        page.append(&body);
        page.append(&copy);
        page.append(&license);
        page.append(&link);
        let root = gtk4::Box::new(Orientation::Vertical, 0);
        root.set_vexpand(true);
        root.set_hexpand(true);
        root.append(&page);
        Self { root }
    }
}

fn row(title: &str, body: &str) -> gtk4::Box {
    let row = gtk4::Box::new(Orientation::Horizontal, 12);
    row.add_css_class("settings-row");
    let text = gtk4::Box::new(Orientation::Vertical, 2);
    text.set_hexpand(true);
    let heading = gtk4::Label::new(Some(title));
    heading.set_xalign(0.0);
    text.append(&heading);
    let detail = gtk4::Label::new(Some(body));
    detail.add_css_class("ink-2");
    detail.set_xalign(0.0);
    detail.set_wrap(true);
    text.append(&detail);
    row.append(&text);
    row
}

fn row_widget(title: &str, body: &str, widget: &impl IsA<gtk4::Widget>) -> gtk4::Box {
    let row = gtk4::Box::new(Orientation::Horizontal, 12);
    row.add_css_class("settings-row");
    let text = gtk4::Box::new(Orientation::Vertical, 2);
    text.set_hexpand(true);
    let heading = gtk4::Label::new(Some(title));
    heading.set_xalign(0.0);
    text.append(&heading);
    if !body.is_empty() {
        let detail = gtk4::Label::new(Some(body));
        detail.add_css_class("ink-2");
        detail.set_xalign(0.0);
        detail.set_wrap(true);
        text.append(&detail);
    }
    row.append(&text);
    row.append(widget);
    row
}
