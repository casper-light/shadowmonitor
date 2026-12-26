//! Processes page: vital cards, grouped table, details pane.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{Orientation, pango};

use crate::format::{self, bytes, memory_pair};
use crate::model::{HistSnapshot, ProcessRow, Snapshot};
use crate::ui::spark;

const CPU: (f64, f64, f64) = (0.275, 0.812, 0.957);
const MEM: (f64, f64, f64) = (0.608, 0.549, 1.0);
const DISK: (f64, f64, f64) = (0.957, 0.706, 0.275);
const NET: (f64, f64, f64) = (0.310, 0.820, 0.545);
const GPU: (f64, f64, f64) = (1.0, 0.478, 0.659);

#[derive(Clone)]
pub struct ProcTarget {
    pub pid: i32,
    pub start_ticks: u64,
    pub name: String,
    pub nice: i32,
    pub summary: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Apps = 0,
    List = 1,
    Tree = 2,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortKey {
    Name,
    Pid,
    Cpu,
    Mem,
    Read,
    Write,
    Net,
    Gpu,
}

struct Line {
    key: String,
    pid: i32,
    row: gtk4::ListBoxRow,
    target: Option<ProcTarget>,
    badge: Option<gtk4::Label>,
    cpu: gtk4::Label,
    mem: gtk4::Label,
    read: gtk4::Label,
    write: gtk4::Label,
    net: gtk4::Label,
    gpu: gtk4::Label,
}

type ActivateCallback = Box<dyn Fn(u32)>;
type ModeCallback = Box<dyn Fn(u8)>;
type KernelCallback = Box<dyn Fn(bool)>;

struct Inner {
    list: gtk4::ListBox,
    lines: RefCell<Vec<Line>>,
    /// Set while a row menu is open so a sample cannot destroy its parent.
    open_menu: RefCell<Option<gtk4::Popover>>,
    snap: RefCell<Snapshot>,
    hist: RefCell<HistSnapshot>,
    query: RefCell<String>,
    mode: Cell<Mode>,
    syncing_mode: Cell<bool>,
    sort: Cell<SortKey>,
    descending: Cell<bool>,
    kernel: Cell<bool>,
    use_pss: Cell<bool>,
    privacy: Cell<bool>,
    dark: Rc<Cell<bool>>,
    groups_open: RefCell<HashSet<String>>,
    apps_open: RefCell<HashSet<i32>>,
    on_activate: RefCell<Option<ActivateCallback>>,
    on_mode: RefCell<Option<ModeCallback>>,
    on_kernel: RefCell<Option<KernelCallback>>,
    cpu_value: gtk4::Label,
    cpu_sub: gtk4::Label,
    mem_value: gtk4::Label,
    mem_sub: gtk4::Label,
    disk_value: gtk4::Label,
    disk_sub: gtk4::Label,
    disk_scale: gtk4::Label,
    net_value: gtk4::Label,
    net_sub: gtk4::Label,
    net_scale: gtk4::Label,
    gpu_value: gtk4::Label,
    gpu_sub: gtk4::Label,
    cpu_series: Rc<RefCell<Vec<f32>>>,
    mem_series: Rc<RefCell<Vec<f32>>>,
    disk_series: Rc<RefCell<Vec<f32>>>,
    net_series: Rc<RefCell<Vec<f32>>>,
    gpu_series: Rc<RefCell<Vec<f32>>>,
    count_label: gtk4::Label,
    details_icon: gtk4::Image,
    details_title: gtk4::Label,
    details_host: gtk4::Box,
    details_pane: gtk4::ScrolledWindow,
    scroll: gtk4::ScrolledWindow,
    plots: Vec<gtk4::DrawingArea>,
    paned: gtk4::Paned,
    details_on: Cell<bool>,
    last_width: Cell<i32>,
    /// Identity of the details pane. Readings are rewritten in place while this matches.
    details_id: RefCell<String>,
}

pub struct ProcessPage {
    pub root: gtk4::Box,
    pub search: gtk4::SearchEntry,
    pub toolbar: gtk4::Box,
    mode_buttons: Vec<(gtk4::ToggleButton, Mode)>,
    kernel_button: gtk4::ToggleButton,
    inner: Rc<Inner>,
}

impl ProcessPage {
    pub fn new() -> Self {
        let search = gtk4::SearchEntry::new();
        search.set_placeholder_text(Some("Search name, PID, path or service"));
        let toolbar = gtk4::Box::new(Orientation::Horizontal, 6);
        toolbar.add_css_class("toolbar");
        toolbar.set_margin_start(8);
        toolbar.set_margin_top(6);
        toolbar.set_margin_bottom(2);

        let cpu_series = Rc::new(RefCell::new(Vec::new()));
        let mem_series = Rc::new(RefCell::new(Vec::new()));
        let disk_series = Rc::new(RefCell::new(Vec::new()));
        let net_series = Rc::new(RefCell::new(Vec::new()));
        let gpu_series = Rc::new(RefCell::new(Vec::new()));

        let dark = Rc::new(Cell::new(true));
        let (cpu_card, cpu_value, cpu_sub, _, cpu_draw) = vital("CPU", "cpu", "100%");
        let (mem_card, mem_value, mem_sub, _, mem_draw) = vital("Memory", "mem", "");
        let (disk_card, disk_value, disk_sub, disk_scale, disk_draw) = vital("Disk", "disk", "");
        let (net_card, net_value, net_sub, net_scale, net_draw) = vital("Network", "net", "");
        let (gpu_card, gpu_value, gpu_sub, _, gpu_draw) = vital("GPU", "gpu", "100%");
        wire_spark(&cpu_draw, Rc::clone(&cpu_series), CPU, Some(100.0), Rc::clone(&dark));
        wire_spark(&mem_draw, Rc::clone(&mem_series), MEM, Some(100.0), Rc::clone(&dark));
        wire_spark(&disk_draw, Rc::clone(&disk_series), DISK, None, Rc::clone(&dark));
        wire_spark(&net_draw, Rc::clone(&net_series), NET, None, Rc::clone(&dark));
        wire_spark(&gpu_draw, Rc::clone(&gpu_series), GPU, Some(100.0), Rc::clone(&dark));

        let vitals = gtk4::Box::new(Orientation::Horizontal, 0);
        vitals.set_homogeneous(true);
        vitals.append(&cpu_card);
        vitals.append(&mem_card);
        vitals.append(&disk_card);
        vitals.append(&net_card);
        vitals.append(&gpu_card);

        let count_label = gtk4::Label::new(Some("Processes"));
        count_label.set_xalign(0.0);
        count_label.add_css_class("ink-2");
        count_label.set_margin_start(12);

        let list = gtk4::ListBox::new();
        list.add_css_class("proc-list");
        list.set_selection_mode(gtk4::SelectionMode::Single);
        list.set_activate_on_single_click(false);
        list.set_vexpand(true);
        let rows = gtk4::Box::new(Orientation::Vertical, 0);
        rows.append(&list);
        rows.set_vexpand(true);
        let scroll = gtk4::ScrolledWindow::new();
        scroll.set_child(Some(&rows));
        scroll.set_vexpand(true);
        scroll.set_hexpand(true);
        scroll.set_policy(gtk4::PolicyType::Automatic, gtk4::PolicyType::Automatic);
        scroll.set_propagate_natural_height(false);
        scroll.set_propagate_natural_width(false);
        scroll.set_min_content_height(80);
        scroll.set_min_content_width(0);
        scroll.set_overflow(gtk4::Overflow::Hidden);

        let table = gtk4::Box::new(Orientation::Vertical, 0);
        table.append(&count_label);
        table.append(&scroll);
        table.set_hexpand(true);

        let details_icon = gtk4::Image::from_icon_name("computer-symbolic");
        details_icon.set_pixel_size(26);
        details_icon.set_valign(gtk4::Align::Center);
        let details_title = gtk4::Label::new(Some("This computer"));
        details_title.set_xalign(0.0);
        details_title.set_hexpand(true);
        details_title.set_ellipsize(pango::EllipsizeMode::End);
        details_title.add_css_class("page-title");
        let title_row = gtk4::Box::new(Orientation::Horizontal, 8);
        title_row.set_margin_bottom(8);
        title_row.append(&details_icon);
        title_row.append(&details_title);
        let details_host = gtk4::Box::new(Orientation::Vertical, 8);
        details_host.append(&sampling_note());
        let details_box = gtk4::Box::new(Orientation::Vertical, 0);
        details_box.set_margin_top(8);
        details_box.set_margin_end(4);
        details_box.set_margin_start(4);
        details_box.append(&title_row);
        details_box.append(&details_host);
        let details_pane = gtk4::ScrolledWindow::new();
        details_pane.set_child(Some(&details_box));
        details_pane.add_css_class("details");
        details_pane.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        details_pane.set_propagate_natural_width(false);
        details_pane.set_min_content_width(0);

        let paned = gtk4::Paned::new(Orientation::Horizontal);
        paned.set_vexpand(true);
        paned.set_hexpand(true);
        paned.set_shrink_start_child(true);
        paned.set_shrink_end_child(true);
        paned.set_resize_start_child(true);
        paned.set_resize_end_child(false);
        paned.set_start_child(Some(&table));
        paned.set_end_child(Some(&details_pane));
        paned.set_overflow(gtk4::Overflow::Hidden);

        let root = gtk4::Box::new(Orientation::Vertical, 0);
        root.set_vexpand(true);
        root.set_overflow(gtk4::Overflow::Hidden);
        root.append(&vitals);
        root.append(&paned);

        let mut groups_open = HashSet::new();
        groups_open.insert("apps".to_string());
        groups_open.insert("background".to_string());

        let inner = Rc::new(Inner {
            list: list.clone(),
            lines: RefCell::new(Vec::new()),
            open_menu: RefCell::new(None),
            snap: RefCell::new(Snapshot::empty()),
            hist: RefCell::new(HistSnapshot::empty()),
            query: RefCell::new(String::new()),
            mode: Cell::new(Mode::Apps),
            syncing_mode: Cell::new(false),
            sort: Cell::new(SortKey::Name),
            descending: Cell::new(false),
            kernel: Cell::new(false),
            use_pss: Cell::new(false),
            privacy: Cell::new(false),
            dark,
            groups_open: RefCell::new(groups_open),
            apps_open: RefCell::new(HashSet::new()),
            on_activate: RefCell::new(None),
            on_mode: RefCell::new(None),
            on_kernel: RefCell::new(None),
            cpu_value,
            cpu_sub,
            mem_value,
            mem_sub,
            disk_value,
            disk_sub,
            disk_scale,
            net_value,
            net_sub,
            net_scale,
            gpu_value,
            gpu_sub,
            cpu_series,
            mem_series,
            disk_series,
            net_series,
            gpu_series,
            count_label,
            details_icon,
            details_title,
            details_host,
            details_pane,
            scroll,
            plots: vec![cpu_draw, mem_draw, disk_draw, net_draw, gpu_draw],
            paned,
            details_on: Cell::new(true),
            last_width: Cell::new(0),
            details_id: RefCell::new(String::new()),
        });

        let search_inner = Rc::clone(&inner);
        search.connect_search_changed(move |entry| {
            *search_inner.query.borrow_mut() = entry.text().to_lowercase().to_string();
            redraw(&search_inner);
        });

        let activate_inner = Rc::clone(&inner);
        list.connect_row_activated(move |_, row| {
            let index = row.index();
            if index < 0 {
                return;
            }
            let pid = activate_inner.lines.borrow().get(index as usize).map(|line| line.pid).unwrap_or(0);
            if pid <= 0 {
                toggle_group(&activate_inner, index as usize);
                return;
            }
            if let Some(handler) = activate_inner.on_activate.borrow().as_ref() {
                handler(index as u32);
            }
        });

        let select_inner = Rc::clone(&inner);
        list.connect_row_selected(move |_, _| refresh_details(&select_inner));
        let place_inner = Rc::clone(&inner);
        inner.paned.connect_notify_local(Some("width"), move |_, _| place_details(&place_inner));

        let header = header_buttons(&inner);
        rows.prepend(&header);
        let (mode_buttons, kernel_button) = fill_process_toolbar(&toolbar, &inner);
        root.insert_child_after(&toolbar, Some(&vitals));

        Self { root, search, toolbar, mode_buttons, kernel_button, inner }
    }

    pub fn update(&self, snap: &Snapshot, hist: &HistSnapshot) {
        *self.inner.snap.borrow_mut() = snap.clone();
        *self.inner.hist.borrow_mut() = hist.clone();
        paint_vitals(&self.inner, snap, hist);
        place_details(&self.inner);
        redraw(&self.inner);
    }

    pub fn set_mode(&self, mode: u8) {
        let mode = match mode {
            1 => Mode::List,
            2 => Mode::Tree,
            _ => Mode::Apps,
        };
        if self.inner.mode.get() == mode {
            return;
        }
        self.inner.syncing_mode.set(true);
        self.inner.mode.set(mode);
        for (button, button_mode) in &self.mode_buttons {
            let active = *button_mode == mode;
            if button.is_active() != active {
                button.set_active(active);
            }
        }
        self.inner.syncing_mode.set(false);
        redraw(&self.inner);
    }

    pub fn on_mode_changed(&self, handler: impl Fn(u8) + 'static) {
        *self.inner.on_mode.borrow_mut() = Some(Box::new(handler));
    }

    pub fn set_kernel(&self, show: bool) {
        self.inner.kernel.set(show);
        if self.kernel_button.is_active() != show {
            self.kernel_button.set_active(show);
        }
        redraw(&self.inner);
    }

    pub fn on_kernel_changed(&self, handler: impl Fn(bool) + 'static) {
        *self.inner.on_kernel.borrow_mut() = Some(Box::new(handler));
    }

    pub fn set_dark(&self, dark: bool) {
        self.inner.dark.set(dark);
        for plot in &self.inner.plots {
            plot.queue_draw();
        }
    }

    pub fn set_privacy(&self, privacy: bool) {
        self.inner.privacy.set(privacy);
        self.inner.details_id.borrow_mut().clear();
        refresh_details(&self.inner);
    }

    pub fn set_use_pss(&self, use_pss: bool) {
        self.inner.use_pss.set(use_pss);
        redraw(&self.inner);
    }

    pub fn set_details_visible(&self, visible: bool) {
        self.inner.details_on.set(visible);
        self.inner.last_width.set(0);
        place_details(&self.inner);
    }

    pub fn view_activate(&self, handler: impl Fn(u32) + 'static) {
        *self.inner.on_activate.borrow_mut() = Some(Box::new(handler));
    }

    pub fn at(&self, position: u32) -> Option<ProcTarget> {
        self.inner.lines.borrow().get(position as usize).and_then(|line| line.target.clone())
    }

    pub fn lookup(&self, pid: i32) -> Option<ProcTarget> {
        self.inner.snap.borrow().processes.iter().find(|row| row.pid == pid).map(target_of)
    }

    pub fn selected(&self) -> Vec<ProcTarget> {
        let Some(row) = self.inner.list.selected_row() else {
            return Vec::new();
        };
        let index = row.index();
        if index < 0 {
            return Vec::new();
        }
        self.inner
            .lines
            .borrow()
            .get(index as usize)
            .and_then(|line| line.target.clone())
            .into_iter()
            .collect()
    }
}

fn place_details(inner: &Inner) {
    let width = inner.paned.width();
    if width < 240 || (width - inner.last_width.get()).abs() < 24 {
        return;
    }
    inner.last_width.set(width);
    let show = inner.details_on.get();
    inner.details_pane.set_visible(show);
    if !show {
        return;
    }
    let details = if width > 1100 { 340 } else if width > 900 { 280 } else { 200 };
    inner.paned.set_position((width - details).max(160));
}

fn paint_vitals(inner: &Inner, snap: &Snapshot, hist: &HistSnapshot) {
    inner.cpu_value.set_label(&format!("{:.0} %", snap.cpu_total));
    let mhz = snap.cpu_info.cur_mhz;
    let temp = snap.temps.first().map(|temp| format!("{:.0} °C", temp.celsius));
    let mut sub = Vec::new();
    if let Some(mhz) = mhz {
        sub.push(format!("{:.2} GHz", mhz / 1000.0));
    }
    if let Some(temp) = temp {
        sub.push(temp);
    }
    if sub.is_empty() {
        sub.push(format!("{} logical processors", snap.logical_cpus));
    }
    inner.cpu_sub.set_label(&sub.join("  "));

    let mem_pct = if snap.mem_total == 0 { 0.0 } else { snap.mem_used as f64 / snap.mem_total as f64 * 100.0 };
    inner.mem_value.set_label(&bytes_pair(snap.mem_used, snap.mem_total));
    inner.mem_sub.set_label(&format!("{mem_pct:.0}%"));

    let disk = snap.disk_read_bps + snap.disk_write_bps;
    inner.disk_value.set_label(&format::rate(disk));
    inner.disk_sub.set_label(&format!("Read {}  Write {}", format::rate(snap.disk_read_bps), format::rate(snap.disk_write_bps)));
    let net = snap.net_rx_bps + snap.net_tx_bps;
    inner.net_value.set_label(&format::rate(net));
    inner.net_sub.set_label(&format!("R: {}  S: {}", format::rate(snap.net_rx_bps), format::rate(snap.net_tx_bps)));

    if let Some(gpu) = snap.gpus.first() {
        let busy = gpu.busy.unwrap_or(0.0);
        inner.gpu_value.set_label(&format!("{busy:.0} %"));
        let mut bits = Vec::new();
        if let Some(mhz) = gpu.clock_mhz.filter(|mhz| *mhz > 0) {
            bits.push(format!("{:.2} GHz", mhz as f32 / 1000.0));
        }
        if let Some(temp) = snap.temps.iter().find(|temp| temp.label.to_lowercase().contains("gpu")) {
            bits.push(format!("{:.0} °C", temp.celsius));
        }
        if gpu.vram_used.is_some() || gpu.vram_total.is_some() {
            bits.push(memory_pair(gpu.vram_used, gpu.vram_total));
        }
        inner.gpu_sub.set_label(&if bits.is_empty() { gpu.name.clone() } else { bits.join("  ") });
    } else {
        inner.gpu_value.set_label("—");
        inner.gpu_sub.set_label("No sensor");
    }

    *inner.cpu_series.borrow_mut() = hist.cpu.to_vec();
    *inner.mem_series.borrow_mut() = hist.mem.to_vec();
    *inner.disk_series.borrow_mut() = hist.disk_r.iter().zip(hist.disk_w.iter()).map(|(r, w)| r + w).collect();
    *inner.net_series.borrow_mut() = hist.net_rx.iter().zip(hist.net_tx.iter()).map(|(r, t)| r + t).collect();
    *inner.gpu_series.borrow_mut() = hist.gpu.to_vec();
    inner.disk_scale.set_label(&axis_label(&inner.disk_series.borrow()));
    inner.net_scale.set_label(&axis_label(&inner.net_series.borrow()));
    for plot in &inner.plots {
        plot.queue_draw();
    }
}

fn redraw(inner: &Rc<Inner>) {
    if menu_is_open(inner) {
        return;
    }
    let snap = inner.snap.borrow().clone();
    let query = inner.query.borrow().clone();
    let mode = inner.mode.get();
    let keep = inner.list.selected_row().and_then(|row| {
        let index = row.index();
        if index < 0 {
            None
        } else {
            inner.lines.borrow().get(index as usize).map(|line| line.pid)
        }
    });
    let y = inner.scroll.vadjustment().value();

    let shown = visible_rows(&snap, &query, inner.kernel.get());
    inner.count_label.set_label(&format!("{} processes", shown.iter().filter(|row| row.userspace).count()));

    let items = layout_items(&shown, mode, inner);
    let keys: Vec<String> = items.iter().map(item_key).collect();
    let same = {
        let lines = inner.lines.borrow();
        lines.len() == keys.len() && lines.iter().zip(keys.iter()).all(|(line, key)| line.key == *key)
    };
    if same {
        let use_pss = inner.use_pss.get();
        {
            let mut lines = inner.lines.borrow_mut();
            for (line, item) in lines.iter_mut().zip(items.iter()) {
                apply_line(line, item, use_pss);
            }
        }
        refresh_details(inner);
        return;
    }

    inner.list.remove_all();
    let mut lines = Vec::with_capacity(items.len());
    for item in items {
        let line = build_line(inner, item);
        inner.list.append(&line.row);
        lines.push(line);
    }
    *inner.lines.borrow_mut() = lines;
    if let Some(pid) = keep {
        if let Some(line) = inner.lines.borrow().iter().find(|line| line.pid == pid) {
            inner.list.select_row(Some(&line.row));
        }
    }
    let adj = inner.scroll.vadjustment();
    glib::idle_add_local_once(move || {
        let upper = (adj.upper() - adj.page_size()).max(0.0);
        adj.set_value(y.clamp(0.0, upper));
    });
    refresh_details(inner);
}

fn visible_rows(snap: &Snapshot, query: &str, kernel: bool) -> Vec<ProcessRow> {
    snap.processes
        .iter()
        .filter(|row| {
            if !row.userspace && !kernel {
                return false;
            }
            if query.is_empty() {
                return true;
            }
            let pid = row.pid.to_string();
            row.name.to_lowercase().contains(query)
                || row.user.to_lowercase().contains(query)
                || row.cmdline.to_lowercase().contains(query)
                || row.exe.to_lowercase().contains(query)
                || pid.contains(query)
        })
        .cloned()
        .collect()
}

enum Item {
    Group {
        key: String,
        title: String,
        back: bool,
        count: usize,
        cpu: f32,
        rss: u64,
        read: f64,
        write: f64,
        net: f64,
        gpu: f32,
    },
    Proc { row: Box<ProcessRow>, depth: i32, children: usize },
}

fn layout_items(rows: &[ProcessRow], mode: Mode, inner: &Rc<Inner>) -> Vec<Item> {
    let mut items = Vec::new();
    match mode {
        Mode::List => {
            let mut rows = rows.to_vec();
            sort_rows(&mut rows, inner.sort.get(), inner.descending.get());
            items.extend(rows.into_iter().map(|row| Item::Proc { row: Box::new(row), depth: 0, children: 0 }));
        }
        Mode::Tree => {
            items.extend(tree_items(rows, inner));
        }
        Mode::Apps => {
            let apps: Vec<&ProcessRow> = rows.iter().filter(|row| row.app).collect();
            let back: Vec<&ProcessRow> = rows.iter().filter(|row| !row.app).collect();
            push_group(inner, &mut items, "apps", "Apps", false, &apps);
            push_group(inner, &mut items, "background", "Background processes", true, &back);
        }
    }
    items
}

fn push_group(inner: &Rc<Inner>, items: &mut Vec<Item>, key: &str, title: &str, back: bool, rows: &[&ProcessRow]) {
    let use_pss = inner.use_pss.get();
    let cpu: f32 = rows.iter().map(|row| row.cpu).sum();
    let rss: u64 = rows
        .iter()
        .map(|row| if use_pss { row.pss.unwrap_or(row.rss) } else { row.rss })
        .sum();
    let read: f64 = rows.iter().map(|row| row.read_bps).sum();
    let write: f64 = rows.iter().map(|row| row.write_bps).sum();
    let net: f64 = rows.iter().map(|row| row.net_bps).sum();
    let mut engines = [0.0f32; 8];
    for row in rows {
        for (index, value) in row.gpu_engines.iter().enumerate() {
            engines[index] += *value;
        }
    }
    // One engine cannot be busier than the whole interval. Summing clients can
    // overshoot by a sample or two when the interval is short.
    let gpu = engines.into_iter().fold(0.0, f32::max).clamp(0.0, 100.0);
    items.push(Item::Group {
        key: key.to_string(),
        title: title.to_string(),
        back,
        count: rows.len(),
        cpu,
        rss,
        read,
        write,
        net,
        gpu,
    });
    if !inner.groups_open.borrow().contains(key) {
        return;
    }
    if key == "apps" {
        items.extend(forest(rows, inner));
    } else {
        let mut owned: Vec<ProcessRow> = rows.iter().map(|row| (*row).clone()).collect();
        sort_rows(&mut owned, inner.sort.get(), inner.descending.get());
        items.extend(owned.into_iter().map(|row| Item::Proc { row: Box::new(row), depth: 1, children: 0 }));
    }
}

fn forest(rows: &[&ProcessRow], inner: &Rc<Inner>) -> Vec<Item> {
    let mut by_parent: HashMap<i32, Vec<ProcessRow>> = HashMap::new();
    let ids: HashSet<i32> = rows.iter().map(|row| row.pid).collect();
    let mut roots = Vec::new();
    for row in rows {
        if row.ppid != row.pid && ids.contains(&row.ppid) {
            by_parent.entry(row.ppid).or_default().push((*row).clone());
        } else {
            roots.push((*row).clone());
        }
    }
    sort_rows(&mut roots, inner.sort.get(), inner.descending.get());
    let mut items = Vec::new();
    for root in roots {
        let kids = by_parent.remove(&root.pid).unwrap_or_default();
        let count = kids.len();
        let pid = root.pid;
        items.push(Item::Proc { row: Box::new(root), depth: 1, children: count });
        if count > 0 && inner.apps_open.borrow().contains(&pid) {
            let mut kids = kids;
            sort_rows(&mut kids, inner.sort.get(), inner.descending.get());
            items.extend(kids.into_iter().map(|row| Item::Proc { row: Box::new(row), depth: 2, children: 0 }));
        }
    }
    items
}

fn tree_items(rows: &[ProcessRow], inner: &Rc<Inner>) -> Vec<Item> {
    let mut by_parent: HashMap<i32, Vec<ProcessRow>> = HashMap::new();
    let ids: HashSet<i32> = rows.iter().map(|row| row.pid).collect();
    let mut roots = Vec::new();
    for row in rows {
        if ids.contains(&row.ppid) && row.ppid != row.pid {
            by_parent.entry(row.ppid).or_default().push(row.clone());
        } else {
            roots.push(row.clone());
        }
    }
    sort_rows(&mut roots, inner.sort.get(), inner.descending.get());
    let mut items = Vec::new();
    fn walk(items: &mut Vec<Item>, nodes: &mut Vec<ProcessRow>, by_parent: &mut HashMap<i32, Vec<ProcessRow>>, inner: &Rc<Inner>, depth: i32) {
        sort_rows(nodes, inner.sort.get(), inner.descending.get());
        for node in nodes.drain(..) {
            let mut kids = by_parent.remove(&node.pid).unwrap_or_default();
            let count = kids.len();
            items.push(Item::Proc { row: Box::new(node), depth, children: count });
            if count > 0 && depth < 6 {
                walk(items, &mut kids, by_parent, inner, depth + 1);
            }
        }
    }
    walk(&mut items, &mut roots, &mut by_parent, inner, 0);
    items
}

fn sort_rows(rows: &mut [ProcessRow], key: SortKey, descending: bool) {
    rows.sort_by(|a, b| {
        let order = match key {
            SortKey::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            SortKey::Pid => a.pid.cmp(&b.pid),
            SortKey::Cpu => a.cpu.total_cmp(&b.cpu),
            SortKey::Mem => a.pss.unwrap_or(a.rss).cmp(&b.pss.unwrap_or(b.rss)),
            SortKey::Read => a.read_bps.total_cmp(&b.read_bps),
            SortKey::Write => a.write_bps.total_cmp(&b.write_bps),
            SortKey::Net => a.net_bps.total_cmp(&b.net_bps),
            SortKey::Gpu => a.gpu.total_cmp(&b.gpu),
        };
        if descending { order.reverse() } else { order }
    });
}

fn item_key(item: &Item) -> String {
    match item {
        Item::Group { key, .. } => key.clone(),
        Item::Proc { row, children, .. } => {
            let stopped = row.state == 'T' || row.state == 't';
            format!(
                "p:{}:{}:{}:{}",
                row.pid,
                row.start_ticks,
                usize::from(*children > 0),
                usize::from(stopped)
            )
        }
    }
}

fn apply_line(line: &mut Line, item: &Item, use_pss: bool) {
    match item {
        Item::Group { count, cpu, rss, read, write, net, gpu, .. } => {
            if let Some(badge) = &line.badge {
                let text = count.to_string();
                if badge.label().as_str() != text {
                    badge.set_label(&text);
                }
            }
            paint_metrics(line, *cpu, *rss, *read, *write, *net, *gpu);
            line.target = None;
        }
        Item::Proc { row, children, .. } => {
            if let Some(badge) = &line.badge {
                let text = children.to_string();
                if badge.label().as_str() != text {
                    badge.set_label(&text);
                }
            }
            let mem = if use_pss { row.pss.unwrap_or(row.rss) } else { row.rss };
            paint_metrics(line, row.cpu, mem, row.read_bps, row.write_bps, row.net_bps, row.gpu);
            line.target = Some(target_of(row));
        }
    }
}

fn paint_metrics(line: &Line, cpu: f32, rss: u64, read: f64, write: f64, net: f64, gpu: f32) {
    set_metric(&line.cpu, &cpu_text(cpu), heat_cpu(cpu));
    set_metric(&line.mem, &bytes(rss), heat_mem(rss));
    set_metric(&line.read, &zero_rate(read), "");
    set_metric(&line.write, &zero_rate(write), "");
    set_metric(&line.net, &zero_rate(net), "");
    set_metric(&line.gpu, &cpu_text(gpu), "");
}

fn set_metric(label: &gtk4::Label, text: &str, class: &str) {
    if label.label().as_str() != text {
        label.set_label(text);
    }
    set_heat(label, class);
}

fn set_heat(label: &gtk4::Label, class: &str) {
    for name in ["heat-1", "heat-2", "heat-3"] {
        if name != class {
            label.remove_css_class(name);
        }
    }
    if !class.is_empty() {
        label.add_css_class(class);
    }
}

struct Metrics {
    cpu: gtk4::Label,
    mem: gtk4::Label,
    read: gtk4::Label,
    write: gtk4::Label,
    net: gtk4::Label,
    gpu: gtk4::Label,
}

fn append_metrics(row_box: &gtk4::Box, cpu: f32, rss: u64, read: f64, write: f64, net: f64, gpu: f32) -> Metrics {
    let cpu = heat_label(&cpu_text(cpu), heat_cpu(cpu), W_CPU);
    let mem = heat_label(&bytes(rss), heat_mem(rss), W_MEM);
    let read = num(&zero_rate(read), W_READ);
    let write = num(&zero_rate(write), W_WRITE);
    let net = num(&zero_rate(net), W_NET);
    let gpu = num(&cpu_text(gpu), W_GPU);
    row_box.append(&cpu);
    row_box.append(&mem);
    row_box.append(&read);
    row_box.append(&write);
    row_box.append(&net);
    row_box.append(&gpu);
    Metrics { cpu, mem, read, write, net, gpu }
}

fn finish_line(key: String, pid: i32, row: gtk4::ListBoxRow, target: Option<ProcTarget>, badge: Option<gtk4::Label>, metrics: Metrics) -> Line {
    Line {
        key,
        pid,
        row,
        target,
        badge,
        cpu: metrics.cpu,
        mem: metrics.mem,
        read: metrics.read,
        write: metrics.write,
        net: metrics.net,
        gpu: metrics.gpu,
    }
}

fn build_line(inner: &Rc<Inner>, item: Item) -> Line {
    let key = item_key(&item);
    match item {
        Item::Group { key: group_key, title, back, count, cpu, rss, read, write, net, gpu } => {
            let open = inner.groups_open.borrow().contains(&group_key);
            let row_box = row_box();
            row_box.add_css_class("group-row");
            if back {
                row_box.add_css_class("back");
            }
            let (name_box, badge) = name_cluster(if open { "▾" } else { "▸" }, if back { "back" } else { "apps" }, &title, "", Some(&count.to_string()), 4);
            row_box.append(&name_box);
            row_box.append(&num("", W_PID));
            let metrics = append_metrics(&row_box, cpu, rss, read, write, net, gpu);
            let row = gtk4::ListBoxRow::new();
            row.set_selectable(false);
            row.set_child(Some(&row_box));
            let inner_click = Rc::clone(inner);
            let key_click = key.clone();
            let gesture = gtk4::GestureClick::new();
            gesture.set_button(gdk::BUTTON_PRIMARY);
            gesture.connect_released(move |gesture, _, _, _| {
                let mut open = inner_click.groups_open.borrow_mut();
                if !open.remove(&key_click) {
                    open.insert(key_click.clone());
                }
                drop(open);
                gesture.set_state(gtk4::EventSequenceState::Claimed);
                kick(&inner_click);
            });
            row_box.add_controller(gesture);
            finish_line(key, 0, row, None, badge, metrics)
        }
        Item::Proc { row: proc, depth, children } => {
            let open = inner.apps_open.borrow().contains(&proc.pid);
            let chevron = if children == 0 { "" } else if open { "▾" } else { "▸" };
            let exe = exe_base(&proc.exe);
            let exe = if exe.is_empty() || exe == proc.name { String::new() } else { exe };
            let row_box = row_box();
            let badge_text = if children > 0 { Some(children.to_string()) } else { None };
            let (name_box, badge) = name_cluster(chevron, if proc.app { "apps" } else { "back" }, &proc.name, &exe, badge_text.as_deref(), 8 + depth * 16);
            if proc.state == 'T' || proc.state == 't' {
                let pill = gtk4::Label::new(Some("Stopped"));
                pill.add_css_class("ink-3");
                pill.set_margin_start(6);
                name_box.append(&pill);
            }
            row_box.append(&name_box);
            row_box.append(&num(&proc.pid.to_string(), W_PID));
            let mem = if inner.use_pss.get() { proc.pss.unwrap_or(proc.rss) } else { proc.rss };
            let metrics = append_metrics(&row_box, proc.cpu, mem, proc.read_bps, proc.write_bps, proc.net_bps, proc.gpu);
            let row = gtk4::ListBoxRow::new();
            row.set_child(Some(&row_box));
            if children > 0 {
                let inner_click = Rc::clone(inner);
                let pid = proc.pid;
                let gesture = gtk4::GestureClick::new();
                gesture.set_button(1);
                gesture.connect_released(move |gesture, n, x, _y| {
                    if n != 1 || x > 28.0 {
                        return;
                    }
                    let mut open = inner_click.apps_open.borrow_mut();
                    if !open.remove(&pid) {
                        open.insert(pid);
                    }
                    drop(open);
                    gesture.set_state(gtk4::EventSequenceState::Claimed);
                    kick(&inner_click);
                });
                row_box.add_controller(gesture);
            }
            let menu = row_menu(inner, &row);
            let list = inner.list.clone();
            let row_for_menu = row.clone();
            let inner_menu = Rc::clone(inner);
            let gesture = gtk4::GestureClick::new();
            gesture.set_button(gdk::BUTTON_SECONDARY);
            gesture.set_exclusive(true);
            gesture.set_propagation_phase(gtk4::PropagationPhase::Capture);
            gesture.connect_pressed(|gesture, _, _, _| {
                gesture.set_state(gtk4::EventSequenceState::Claimed);
            });
            gesture.connect_released(move |gesture, presses, x, y| {
                if presses != 1 {
                    return;
                }
                gesture.set_state(gtk4::EventSequenceState::Claimed);
                list.select_row(Some(&row_for_menu));
                *inner_menu.open_menu.borrow_mut() = Some(menu.clone());
                super::menu::popup_at(&menu, x, y);
            });
            row.add_controller(gesture);
            let target = target_of(&proc);
            finish_line(key, proc.pid, row, Some(target), badge, metrics)
        }
    }
}

fn toggle_group(inner: &Rc<Inner>, index: usize) {
    let key = inner.lines.borrow().get(index).map(|line| line.key.clone()).unwrap_or_default();
    if matches!(key.as_str(), "apps" | "background") {
        let mut open = inner.groups_open.borrow_mut();
        if !open.remove(&key) {
            open.insert(key);
        }
        drop(open);
        kick(inner);
    }
}

fn kick(inner: &Rc<Inner>) {
    let inner = Rc::clone(inner);
    glib::idle_add_local_once(move || redraw(&inner));
}

fn refresh_details(inner: &Inner) {
    let snap = inner.snap.borrow().clone();
    let selected = inner.list.selected_row().and_then(|row| {
        let index = row.index();
        if index < 0 {
            None
        } else {
            inner.lines.borrow().get(index as usize).and_then(|line| line.target.clone())
        }
    });
    let hide = inner.privacy.get();
    if let Some(target) = selected {
        let row = snap.processes.iter().find(|row| row.pid == target.pid && row.start_ticks == target.start_ticks).cloned();
        inner.details_icon.set_icon_name(Some("application-x-executable-symbolic"));
        inner.details_title.set_label(&target.name);
        if let Some(row) = row {
            let id = proc_structure_id(&row);
            let readings = proc_readings(&row);
            if inner.details_id.borrow().as_str() == id && apply_readings(&inner.details_host, &readings) {
                return;
            }
            clear_box(&inner.details_host);
            fill_process(&inner.details_host, &row);
            *inner.details_id.borrow_mut() = id;
        } else {
            clear_box(&inner.details_host);
            inner.details_id.borrow_mut().clear();
        }
        return;
    }
    inner.details_icon.set_icon_name(Some("computer-symbolic"));
    inner.details_title.set_label("This computer");
    let id = pc_structure_id(&snap);
    let readings = pc_readings(&snap, hide);
    if inner.details_id.borrow().as_str() == id && apply_readings(&inner.details_host, &readings) {
        return;
    }
    clear_box(&inner.details_host);
    fill_pc(&inner.details_host, &snap, hide);
    *inner.details_id.borrow_mut() = id;
}

fn apply_readings(host: &gtk4::Box, readings: &[String]) -> bool {
    let labels = reading_labels(host.upcast_ref());
    if labels.len() != readings.len() {
        return false;
    }
    for (label, text) in labels.iter().zip(readings) {
        if label.label().as_str() != text.as_str() {
            label.set_label(text);
        }
    }
    true
}

fn reading_labels(widget: &gtk4::Widget) -> Vec<gtk4::Label> {
    let mut out = Vec::new();
    fn walk(widget: &gtk4::Widget, out: &mut Vec<gtk4::Label>) {
        if let Some(label) = widget.downcast_ref::<gtk4::Label>() {
            if label.has_css_class("reading") {
                out.push(label.clone());
            }
        }
        let mut child = widget.first_child();
        while let Some(next) = child {
            walk(&next, out);
            child = next.next_sibling();
        }
    }
    walk(widget, &mut out);
    out
}

struct DetailCard {
    icon: &'static str,
    title: String,
    body: String,
}

fn pc_structure_id(snap: &Snapshot) -> String {
    let disks: Vec<&str> = snap.disks.iter().take(4).map(|disk| disk.name.as_str()).collect();
    let nets: Vec<&str> = snap.nets.iter().take(4).map(|net| net.label.as_str()).collect();
    format!(
        "pc:{}:{}:{}:{}:{}",
        disks.join(","),
        nets.join(","),
        snap.gpus.first().map(|gpu| gpu.name.as_str()).unwrap_or(""),
        snap.battery.as_ref().map(|bat| bat.name.as_str()).unwrap_or(""),
        snap.temps.first().map(|temp| temp.label.as_str()).unwrap_or(""),
    )
}

fn pc_readings(snap: &Snapshot, hide_private: bool) -> Vec<String> {
    pc_cards(snap, hide_private).into_iter().map(|card| card.body).collect()
}

fn pc_cards(snap: &Snapshot, hide_private: bool) -> Vec<DetailCard> {
    let mut cards = Vec::new();
    cards.push(DetailCard {
        icon: "dialog-information-symbolic",
        title: "Tips".into(),
        body: "Select an app or process to see its details. Select it again to clear the selection.".into(),
    });
    let mut cpu = snap.cpu_model.clone();
    if cpu.is_empty() {
        cpu = "Processor".into();
    }
    cards.push(DetailCard {
        icon: "computer-symbolic",
        title: "Processor".into(),
        body: format!("{cpu}\n{} logical processors", snap.logical_cpus),
    });
    let mem_pct = if snap.mem_total == 0 { 0.0 } else { snap.mem_used as f64 / snap.mem_total as f64 * 100.0 };
    cards.push(DetailCard {
        icon: "drive-harddisk-symbolic",
        title: "Memory".into(),
        body: format!(
            "{}\n{:.0}% used · cached {} · available {}",
            bytes(snap.mem_total),
            mem_pct,
            bytes(snap.mem_cached),
            bytes(snap.mem_available)
        ),
    });
    for disk in snap.disks.iter().take(4) {
        cards.push(DetailCard {
            icon: "drive-harddisk-symbolic",
            title: "Storage".into(),
            body: format!("{}\nRead {} · write {}", disk.name, zero_rate(disk.read_bps), zero_rate(disk.write_bps)),
        });
    }
    for net in snap.nets.iter().take(4) {
        let wireless = net.label.starts_with("Wi-Fi");
        let shown = if hide_private || net.detail.is_empty() {
            net.name.as_str()
        } else {
            net.detail.as_str()
        };
        cards.push(DetailCard {
            icon: if wireless { "network-wireless-symbolic" } else { "network-wired-symbolic" },
            title: if net.label.is_empty() { "Network".into() } else { net.label.clone() },
            body: format!("{shown}\nDown {} · up {}", zero_rate(net.rx_bps), zero_rate(net.tx_bps)),
        });
    }
    if let Some(gpu) = snap.gpus.first() {
        let busy = gpu.busy.map(|busy| format!("{busy:.0}%")).unwrap_or_else(|| "0%".into());
        let clock = gpu
            .clock_mhz
            .filter(|mhz| *mhz > 0)
            .map(|mhz| format!(" · {mhz} MHz"))
            .unwrap_or_default();
        cards.push(DetailCard {
            icon: "video-display-symbolic",
            title: "GPU".into(),
            body: format!("{}\n{busy}{clock} · {}", gpu.name, memory_pair(gpu.vram_used, gpu.vram_total)),
        });
    }
    if let Some(bat) = &snap.battery {
        cards.push(DetailCard {
            icon: "battery-symbolic",
            title: "Battery".into(),
            body: format!("{:.0}% · {}", bat.percent, bat.status),
        });
    }
    if let Some(temp) = snap.temps.first() {
        cards.push(DetailCard {
            icon: "temperature-symbolic",
            title: "Temperature".into(),
            body: format!("{}  {:.0} °C", temp.label, temp.celsius),
        });
    }
    cards
}

fn fill_pc(host: &gtk4::Box, snap: &Snapshot, hide_private: bool) {
    for card in pc_cards(snap, hide_private) {
        host.append(&detail_card(card.icon, &card.title, &card.body));
    }
}

fn proc_structure_id(row: &ProcessRow) -> String {
    let cmd = if row.cmdline.is_empty() { row.exe.as_str() } else { row.cmdline.as_str() };
    format!(
        "proc:{}:{}:{}:{}:{}",
        row.pid,
        row.start_ticks,
        usize::from(row.pss.is_some()),
        usize::from(!exe_base(&row.exe).is_empty()),
        usize::from(!cmd.is_empty())
    )
}

fn proc_readings(row: &ProcessRow) -> Vec<String> {
    let mut out = vec![
        cpu_text(row.cpu),
        bytes(row.pss.unwrap_or(row.rss)),
        row.name.clone(),
        row.pid.to_string(),
        row.ppid.to_string(),
        row.user.clone(),
        row.state_label.clone(),
        row.threads.to_string(),
        row.open_fds.to_string(),
        row.nice.to_string(),
        row.cgroup.clone(),
        format::format_unix(row.started_unix),
        zero_rate(row.read_bps),
        zero_rate(row.write_bps),
        zero_rate(row.net_bps),
        cpu_text(row.gpu),
        bytes(row.gpu_mem),
    ];
    if row.pss.is_some() {
        out.push(bytes(row.rss));
    }
    let cmd = if row.cmdline.is_empty() { row.exe.clone() } else { row.cmdline.clone() };
    if !cmd.is_empty() {
        out.push(cmd);
    }
    out
}

fn fill_process(host: &gtk4::Box, row: &ProcessRow) {
    let exe = exe_base(&row.exe);
    if !exe.is_empty() {
        let sub = gtk4::Label::new(Some(&exe));
        sub.add_css_class("ink-2");
        sub.set_xalign(0.0);
        sub.set_ellipsize(pango::EllipsizeMode::End);
        host.append(&sub);
    }
    let metrics = gtk4::Box::new(Orientation::Horizontal, 8);
    metrics.append(&mini_metric("CPU", &cpu_text(row.cpu)));
    let mem_label = if row.pss.is_some() { "Memory (PSS)" } else { "Memory" };
    metrics.append(&mini_metric(mem_label, &bytes(row.pss.unwrap_or(row.rss))));
    host.append(&metrics);
    host.append(&kv("Process", &row.name));
    host.append(&kv("PID", &row.pid.to_string()));
    host.append(&kv("Parent process", &row.ppid.to_string()));
    host.append(&kv("User name", &row.user));
    host.append(&kv("State", &row.state_label));
    host.append(&kv("Threads", &row.threads.to_string()));
    host.append(&kv("Open FDs", &row.open_fds.to_string()));
    host.append(&kv("Nice", &row.nice.to_string()));
    host.append(&kv("Group", &row.cgroup));
    host.append(&kv("Started", &format::format_unix(row.started_unix)));
    host.append(&kv("Disk read", &zero_rate(row.read_bps)));
    host.append(&kv("Disk write", &zero_rate(row.write_bps)));
    host.append(&kv("Network", &zero_rate(row.net_bps)));
    host.append(&kv("GPU", &cpu_text(row.gpu)));
    host.append(&kv("GPU memory", &bytes(row.gpu_mem)));
    if row.pss.is_some() {
        host.append(&kv("RSS", &bytes(row.rss)));
    }
    let cmd = if row.cmdline.is_empty() { row.exe.clone() } else { row.cmdline.clone() };
    if !cmd.is_empty() {
        host.append(&detail_card("text-x-generic-symbolic", "Command", &cmd));
    }
    let actions = gtk4::Box::new(Orientation::Horizontal, 8);
    actions.set_margin_top(6);
    let end = gtk4::Button::with_label("End task");
    end.add_css_class("danger");
    end.set_hexpand(true);
    end.set_action_name(Some("win.end"));
    let kill = gtk4::Button::with_label("Kill");
    kill.add_css_class("tool");
    kill.set_action_name(Some("win.kill"));
    actions.append(&end);
    actions.append(&kill);
    host.append(&actions);
}

fn sampling_note() -> gtk4::Label {
    let label = gtk4::Label::new(Some("Sampling…"));
    label.set_xalign(0.0);
    label.add_css_class("ink-2");
    label
}

fn clear_box(box_: &gtk4::Box) {
    while let Some(child) = box_.first_child() {
        box_.remove(&child);
    }
}

fn detail_card(icon: &str, title: &str, body: &str) -> gtk4::Box {
    let card = gtk4::Box::new(Orientation::Horizontal, 10);
    card.add_css_class("detail-card");
    let image = gtk4::Image::from_icon_name(icon);
    image.set_pixel_size(20);
    image.set_valign(gtk4::Align::Start);
    image.set_margin_top(2);
    let text = gtk4::Box::new(Orientation::Vertical, 2);
    text.set_hexpand(true);
    let heading = gtk4::Label::new(Some(title));
    heading.set_xalign(0.0);
    heading.add_css_class("ink-2");
    let value = gtk4::Label::new(Some(body));
    value.add_css_class("reading");
    value.set_xalign(0.0);
    value.set_wrap(true);
    value.set_wrap_mode(pango::WrapMode::WordChar);
    value.set_width_chars(10);
    value.set_max_width_chars(28);
    value.set_hexpand(true);
    text.append(&heading);
    text.append(&value);
    card.append(&image);
    card.append(&text);
    card
}

fn mini_metric(title: &str, value: &str) -> gtk4::Box {
    let card = gtk4::Box::new(Orientation::Vertical, 2);
    card.add_css_class("detail-card");
    card.set_hexpand(true);
    let heading = gtk4::Label::new(Some(title));
    heading.add_css_class("ink-3");
    heading.set_xalign(0.0);
    let reading = gtk4::Label::new(Some(value));
    reading.add_css_class("stat-value");
    reading.add_css_class("reading");
    reading.set_xalign(0.0);
    card.append(&heading);
    card.append(&reading);
    card
}

fn kv(key: &str, value: &str) -> gtk4::Box {
    let row = gtk4::Box::new(Orientation::Horizontal, 8);
    let name = gtk4::Label::new(Some(key));
    name.add_css_class("kv-key");
    name.set_xalign(0.0);
    let reading = gtk4::Label::new(Some(value));
    reading.add_css_class("reading");
    reading.set_xalign(1.0);
    reading.set_hexpand(true);
    reading.set_ellipsize(pango::EllipsizeMode::End);
    reading.add_css_class("num");
    row.append(&name);
    row.append(&reading);
    row
}

fn target_of(row: &ProcessRow) -> ProcTarget {
    ProcTarget {
        pid: row.pid,
        start_ticks: row.start_ticks,
        name: row.name.clone(),
        nice: row.nice,
        summary: format!(
            "{name}\nPID {pid}  ·  parent {ppid}  ·  {user}\nState {state}  ·  {threads} threads  ·  nice {nice}\nCPU {cpu}  ·  memory {rss}\nRead {read}  ·  write {write}\nNetwork {net}  ·  GPU {gpu}  ·  GPU memory {gpu_mem}\nStarted {started}\nExecutable {exe}\n\n{cmd}",
            name = row.name,
            pid = row.pid,
            ppid = row.ppid,
            user = row.user,
            state = row.state_label,
            threads = row.threads,
            nice = row.nice,
            cpu = cpu_text(row.cpu),
            rss = bytes(row.rss),
            read = zero_rate(row.read_bps),
            write = zero_rate(row.write_bps),
            net = zero_rate(row.net_bps),
            gpu = cpu_text(row.gpu),
            gpu_mem = bytes(row.gpu_mem),
            started = format::format_unix(row.started_unix),
            exe = if row.exe.is_empty() { "—".into() } else { row.exe.clone() },
            cmd = if row.cmdline.is_empty() { "—".into() } else { row.cmdline.clone() },
        ),
    }
}

fn vital(title: &str, dot: &str, scale: &str) -> (gtk4::Box, gtk4::Label, gtk4::Label, gtk4::Label, gtk4::DrawingArea) {
    let card = gtk4::Box::new(Orientation::Vertical, 0);
    card.add_css_class("vital");
    let top = gtk4::Box::new(Orientation::Horizontal, 4);
    let mark = gtk4::Box::new(Orientation::Horizontal, 0);
    mark.add_css_class("dot");
    mark.add_css_class(dot);
    mark.set_valign(gtk4::Align::Center);
    let name = gtk4::Label::new(Some(title));
    name.set_xalign(0.0);
    let scale_label = gtk4::Label::new(Some(scale));
    scale_label.add_css_class("ink-3");
    scale_label.add_css_class("num");
    scale_label.set_hexpand(true);
    scale_label.set_xalign(1.0);
    scale_label.set_ellipsize(pango::EllipsizeMode::Start);
    card.set_hexpand(true);
    top.append(&mark);
    top.append(&name);
    top.append(&scale_label);
    let value = gtk4::Label::new(Some("—"));
    value.add_css_class("vital-value");
    value.set_xalign(0.0);
    value.set_ellipsize(pango::EllipsizeMode::End);
    value.set_hexpand(true);
    let sub = gtk4::Label::new(Some(""));
    sub.add_css_class("ink-2");
    sub.add_css_class("num");
    sub.set_xalign(0.0);
    sub.set_ellipsize(pango::EllipsizeMode::End);
    let plot = gtk4::DrawingArea::new();
    plot.set_content_height(36);
    plot.set_hexpand(true);
    card.append(&top);
    card.append(&value);
    card.append(&sub);
    card.append(&plot);
    (card, value, sub, scale_label, plot)
}

fn wire_spark(
    plot: &gtk4::DrawingArea,
    series: Rc<RefCell<Vec<f32>>>,
    rgb: (f64, f64, f64),
    forced: Option<f32>,
    dark: Rc<Cell<bool>>,
) {
    plot.set_draw_func(move |_, cr, width, height| {
        spark::plot(cr, width, height, &series.borrow(), forced, rgb, dark.get());
    });
}

const W_PID: i32 = 58;
const W_CPU: i32 = 56;
const W_MEM: i32 = 78;
const W_READ: i32 = 74;
const W_WRITE: i32 = 74;
const W_NET: i32 = 78;
const W_GPU: i32 = 56;

fn header_buttons(inner: &Rc<Inner>) -> gtk4::Box {
    let row = gtk4::Box::new(Orientation::Horizontal, 0);
    row.add_css_class("table-head");
    let specs = [
        ("Name", SortKey::Name, true, 0),
        ("PID", SortKey::Pid, false, W_PID),
        ("CPU", SortKey::Cpu, false, W_CPU),
        ("Memory", SortKey::Mem, false, W_MEM),
        ("Disk read", SortKey::Read, false, W_READ),
        ("Disk write", SortKey::Write, false, W_WRITE),
        ("Network", SortKey::Net, false, W_NET),
        ("GPU", SortKey::Gpu, false, W_GPU),
    ];
    let mut buttons = Vec::new();
    for (title, key, expand, width) in specs {
        let button = head_button(title, expand, width);
        row.append(&button);
        buttons.push((button, key, title));
    }
    let buttons = Rc::new(buttons);
    refresh_header(&buttons, inner.sort.get(), inner.descending.get());
    for (button, key, _) in buttons.iter() {
        let inner = Rc::clone(inner);
        let buttons = Rc::clone(&buttons);
        let key = *key;
        button.connect_clicked(move |_| {
            if inner.sort.get() == key {
                inner.descending.set(!inner.descending.get());
            } else {
                inner.sort.set(key);
                inner.descending.set(key != SortKey::Name);
            }
            refresh_header(&buttons, inner.sort.get(), inner.descending.get());
            redraw(&inner);
        });
    }
    row
}

fn refresh_header(buttons: &[(gtk4::Button, SortKey, &str)], sort: SortKey, descending: bool) {
    for (button, key, title) in buttons {
        let arrow = if *key == sort {
            if descending { "  ↓" } else { "  ↑" }
        } else {
            ""
        };
        button.set_label(&format!("{title}{arrow}"));
    }
}

fn head_button(text: &str, expand: bool, width: i32) -> gtk4::Button {
    let button = gtk4::Button::with_label(text);
    button.add_css_class("flat");
    if let Some(label) = button.child().and_downcast::<gtk4::Label>() {
        label.set_xalign(if expand { 0.0 } else { 1.0 });
        label.set_ellipsize(pango::EllipsizeMode::End);
    }
    if expand {
        button.set_hexpand(true);
        button.set_size_request(72, -1);
    } else {
        button.set_hexpand(false);
        button.set_size_request(width, -1);
    }
    button
}

fn fill_process_toolbar(
    toolbar: &gtk4::Box,
    inner: &Rc<Inner>,
) -> (Vec<(gtk4::ToggleButton, Mode)>, gtk4::ToggleButton) {
    let make = |label: &str| {
        let button = gtk4::ToggleButton::with_label(label);
        button.add_css_class("flat");
        button
    };
    let apps = make("Apps");
    let list = make("List");
    let tree = make("Tree");
    list.set_group(Some(&apps));
    tree.set_group(Some(&apps));
    apps.set_active(true);
    let kernel = make("Kernel");
    toolbar.append(&apps);
    toolbar.append(&list);
    toolbar.append(&tree);
    toolbar.append(&kernel);
    for (button, mode) in [(&apps, Mode::Apps), (&list, Mode::List), (&tree, Mode::Tree)] {
        let inner = Rc::clone(inner);
        button.connect_toggled(move |button| {
            if !button.is_active() || inner.syncing_mode.get() {
                return;
            }
            inner.mode.set(mode);
            if let Some(handler) = inner.on_mode.borrow().as_ref() {
                handler(mode as u8);
            }
            redraw(&inner);
        });
    }
    let kernel_inner = Rc::clone(inner);
    kernel.connect_toggled(move |button| {
        let active = button.is_active();
        kernel_inner.kernel.set(active);
        if let Some(handler) = kernel_inner.on_kernel.borrow().as_ref() {
            handler(active);
        }
        redraw(&kernel_inner);
    });
    (vec![(apps, Mode::Apps), (list, Mode::List), (tree, Mode::Tree)], kernel)
}

fn row_box() -> gtk4::Box {
    let row = gtk4::Box::new(Orientation::Horizontal, 0);
    row.set_margin_top(3);
    row.set_margin_bottom(3);
    row.set_margin_start(8);
    row.set_margin_end(8);
    row
}

fn name_cluster(chevron: &str, dot: &str, title: &str, exe: &str, badge: Option<&str>, indent: i32) -> (gtk4::Box, Option<gtk4::Label>) {
    let box_ = gtk4::Box::new(Orientation::Horizontal, 4);
    box_.set_hexpand(true);
    box_.set_size_request(72, -1);
    box_.set_margin_start(indent);
    let chev = gtk4::Label::new(Some(chevron));
    chev.set_width_chars(1);
    chev.add_css_class("ink-3");
    let mark = gtk4::Box::new(Orientation::Horizontal, 0);
    mark.add_css_class("dot");
    mark.add_css_class(dot);
    mark.set_valign(gtk4::Align::Center);
    let name = gtk4::Label::new(Some(title));
    name.set_xalign(0.0);
    name.set_ellipsize(pango::EllipsizeMode::End);
    name.set_hexpand(exe.is_empty() && badge.is_none());
    box_.append(&chev);
    box_.append(&mark);
    box_.append(&name);
    if !exe.is_empty() {
        let extra = gtk4::Label::new(Some(exe));
        extra.add_css_class("ink-3");
        extra.add_css_class("exe-name");
        extra.set_ellipsize(pango::EllipsizeMode::End);
        extra.set_hexpand(true);
        extra.set_xalign(0.0);
        box_.append(&extra);
    }
    let mut badge_label = None;
    if let Some(badge) = badge {
        let pill = gtk4::Label::new(Some(badge));
        pill.add_css_class("badge");
        box_.append(&pill);
        badge_label = Some(pill);
    }
    (box_, badge_label)
}

fn num(text: &str, width: i32) -> gtk4::Label {
    let label = gtk4::Label::new(Some(text));
    label.add_css_class("num");
    label.set_xalign(1.0);
    label.set_halign(gtk4::Align::Fill);
    label.set_hexpand(false);
    label.set_size_request(width, -1);
    label.set_max_width_chars(1);
    label.set_width_chars(1);
    label.set_ellipsize(pango::EllipsizeMode::End);
    label
}

fn heat_label(text: &str, class: &str, width: i32) -> gtk4::Label {
    // The heat color sits on the label itself. A nested box would grow,
    // because a child's hexpand makes its parent column take spare width.
    let label = num(text, width);
    if !class.is_empty() {
        label.add_css_class(class);
    }
    label
}

fn menu_is_open(inner: &Inner) -> bool {
    // Hold the row list until the menu emits closed. is_visible() is still
    // false for a moment after popup(), and rebuilding in that gap destroys
    // the row the menu is parented to.
    inner.open_menu.borrow().is_some()
}

fn row_menu(inner: &Rc<Inner>, row: &gtk4::ListBoxRow) -> gtk4::Popover {
    let menu = super::menu::context_popover(row);
    let list = inner.list.clone();
    let row_for_select = row.clone();
    let prepare = Rc::new(move || {
        if row_for_select.index() < 0 {
            return false;
        }
        list.select_row(Some(&row_for_select));
        true
    });
    super::menu::fill_actions(
        &menu,
        &[
            ("End", "win.end"),
            ("Kill", "win.kill"),
            ("Pause (STOP)", "win.pause-proc"),
            ("Resume (CONT)", "win.resume-proc"),
            ("Nice…", "win.renice"),
            ("CPU affinity…", "win.affinity"),
            ("Open files…", "win.open-files"),
            ("Details", "win.details"),
        ],
        prepare,
    );
    let inner_closed = Rc::clone(inner);
    let menu_closed = menu.clone();
    menu.connect_closed(move |_| {
        let matches = inner_closed.open_menu.borrow().as_ref().is_some_and(|open| open == &menu_closed);
        if matches {
            inner_closed.open_menu.borrow_mut().take();
            kick(&inner_closed);
        }
    });
    menu
}

fn bytes_pair(used: u64, total: u64) -> String {
    let used_text = bytes(used);
    let total_text = bytes(total);
    match (used_text.rsplit_once(' '), total_text.rsplit_once(' ')) {
        (Some((used_n, used_u)), Some((total_n, total_u))) if used_u == total_u => {
            format!("{used_n} / {total_n} {total_u}")
        }
        _ => format!("{used_text} / {total_text}"),
    }
}

fn cpu_text(value: f32) -> String {
    if !value.is_finite() || value < 0.05 {
        "0%".into()
    } else if value < 10.0 {
        format!("{value:.1}%")
    } else {
        format!("{value:.0}%")
    }
}

fn zero_rate(bps: f64) -> String {
    if !bps.is_finite() || bps < 1.0 {
        "0".into()
    } else {
        format::rate(bps)
    }
}

fn heat_cpu(value: f32) -> &'static str {
    let t = ((value - 1.0) / 39.0).clamp(0.0, 1.0);
    if value < 1.0 { "" } else if t < 0.34 { "heat-1" } else if t < 0.67 { "heat-2" } else { "heat-3" }
}

fn heat_mem(bytes: u64) -> &'static str {
    const MIN: f64 = 200.0 * 1024.0 * 1024.0;
    const FULL: f64 = 2.0 * 1024.0 * 1024.0 * 1024.0;
    if (bytes as f64) < MIN {
        ""
    } else {
        let t = ((bytes as f64 - MIN) / (FULL - MIN)).clamp(0.0, 1.0);
        if t < 0.34 { "heat-1" } else if t < 0.67 { "heat-2" } else { "heat-3" }
    }
}

fn axis_label(values: &[f32]) -> String {
    let max = values.iter().copied().filter(|value| value.is_finite() && *value >= 0.0).fold(0.0_f32, f32::max);
    let top = nice_top(max as f64);
    format::rate(top)
}

fn nice_top(max: f64) -> f64 {
    let max = max.max(1024.0);
    let pow = 10_f64.powf(max.log10().floor());
    let n = max / pow;
    let nice = if n <= 1.0 { 1.0 } else if n <= 2.0 { 2.0 } else if n <= 5.0 { 5.0 } else { 10.0 };
    nice * pow
}

fn exe_base(exe: &str) -> String {
    exe.rsplit('/').next().unwrap_or("").to_string()
}
