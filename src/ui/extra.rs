//! Components, settings, and about, in the same chrome as the other pages.

use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::Orientation;

use crate::format::bytes;
use crate::model::Snapshot;
use crate::ui::processes::ProcessPage;

pub struct ComponentPage {
    pub root: gtk4::ScrolledWindow,
    body: gtk4::Label,
}

impl ComponentPage {
    pub fn new() -> Self {
        let body = gtk4::Label::new(Some("Reading hardware…"));
        body.set_xalign(0.0);
        body.set_yalign(0.0);
        body.set_wrap(true);
        body.set_selectable(true);
        body.add_css_class("num");
        let page = gtk4::Box::new(Orientation::Vertical, 8);
        page.add_css_class("panel");
        let title = gtk4::Label::new(Some("Components"));
        title.add_css_class("page-title");
        title.set_xalign(0.0);
        page.append(&title);
        page.append(&body);
        let root = gtk4::ScrolledWindow::new();
        root.set_child(Some(&page));
        Self { root, body }
    }

    pub fn update(&self, snap: &Snapshot) {
        let mut lines = vec![
            snap.hostname.clone(),
            format!("{}   {}", snap.kernel, snap.arch),
            String::new(),
            "Processor".into(),
            snap.cpu_model.clone(),
            format!("{} logical processors", snap.logical_cpus),
            String::new(),
            "Memory".into(),
            format!("{} total, {} used, {} cached", bytes(snap.mem_total), bytes(snap.mem_used), bytes(snap.mem_cached)),
        ];
        if !snap.disks.is_empty() {
            lines.push(String::new());
            lines.push("Storage".into());
            for disk in &snap.disks {
                lines.push(disk.name.clone());
            }
        }
        if !snap.nets.is_empty() {
            lines.push(String::new());
            lines.push("Network".into());
            for net in &snap.nets {
                if net.detail.is_empty() {
                    lines.push(net.label.clone());
                } else {
                    lines.push(format!("{}   {}", net.label, net.detail));
                }
            }
        }
        for gpu in &snap.gpus {
            lines.push(String::new());
            lines.push("GPU".into());
            let busy = gpu.busy.map(|value| format!("{value:.0}%")).unwrap_or_else(|| "0%".into());
            let clock = gpu.clock_mhz.map(|mhz| format!("   {mhz} MHz")).unwrap_or_default();
            lines.push(format!(
                "{}   {}   {}{clock}",
                gpu.name,
                busy,
                crate::format::memory_pair(gpu.vram_used, gpu.vram_total)
            ));
        }
        if let Some(bat) = &snap.battery {
            lines.push(String::new());
            lines.push("Battery".into());
            lines.push(format!("{}  {:.0}%  {}", bat.name, bat.percent, bat.status));
        }
        if !snap.temps.is_empty() {
            lines.push(String::new());
            lines.push("Sensors".into());
            for temp in &snap.temps {
                lines.push(format!("{}   {:.0} °C", temp.label, temp.celsius));
            }
        }
        self.body.set_label(&lines.join("\n"));
    }
}

pub struct SettingsPage {
    pub root: gtk4::ScrolledWindow,
}

impl SettingsPage {
    pub fn new(processes: &Rc<ProcessPage>) -> Self {
        let page = gtk4::Box::new(Orientation::Vertical, 0);
        page.add_css_class("panel");
        let title = gtk4::Label::new(Some("Settings"));
        title.add_css_class("page-title");
        title.set_xalign(0.0);
        title.set_margin_bottom(8);
        page.append(&title);
        page.append(&row("Theme", "Dark. ShadowMonitor always uses the dark theme."));
        page.append(&row("Refresh", "Samples about once a second while the window is open."));
        let kernel = gtk4::Switch::new();
        kernel.set_valign(gtk4::Align::Center);
        let processes = Rc::clone(processes);
        kernel.connect_active_notify(move |switch| processes.set_kernel(switch.is_active()));
        page.append(&row_widget("Kernel threads", "List them with background processes. They stay hidden in the Apps view until this is on.", &kernel));
        page.append(&row("File use", "Find file use… in the menu searches open and mapped files."));
        let root = gtk4::ScrolledWindow::new();
        root.set_child(Some(&page));
        Self { root }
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
    let label = gtk4::Label::new(Some(body));
    label.add_css_class("ink-2");
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_hexpand(true);
    row_widget(title, "", &label)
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
