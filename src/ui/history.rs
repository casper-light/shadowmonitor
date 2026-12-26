//! History page: one chart, metric chips, and the busiest processes.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{DrawingArea, Orientation};
use crate::format::{bytes, percent, rate};
use crate::model::HistSnapshot;
use crate::ui::spark;

const CPU: (f64, f64, f64) = (0.275, 0.812, 0.957);
const MEM: (f64, f64, f64) = (0.608, 0.549, 1.0);
const DISK: (f64, f64, f64) = (0.957, 0.706, 0.275);
const NET: (f64, f64, f64) = (0.310, 0.820, 0.545);
const GPU: (f64, f64, f64) = (1.0, 0.478, 0.659);
const BAT: (f64, f64, f64) = (0.714, 0.863, 0.294);
const SWAP: (f64, f64, f64) = (0.78, 0.55, 0.95);

const RANGES: [usize; 4] = [60, 300, 900, 1800];

pub struct HistoryPage {
    pub root: gtk4::Box,
    range: Rc<Cell<usize>>,
    marker: Rc<Cell<Option<usize>>>,
    dark: Rc<Cell<bool>>,
    hist: Rc<RefCell<HistSnapshot>>,
    plot: DrawingArea,
    chips: Vec<(gtk4::ToggleButton, gtk4::Label)>,
    tops: gtk4::Label,
    detail: gtk4::Label,
}

impl HistoryPage {
    pub fn new() -> Self {
        let range = Rc::new(Cell::new(300usize));
        let metric = Rc::new(Cell::new(0u8));
        let dark = Rc::new(Cell::new(true));
        let hist = Rc::new(RefCell::new(HistSnapshot::empty()));

        let names = ["CPU", "Memory", "Disk", "Network", "GPU", "Battery", "Swap"];
        let mut chips = Vec::new();
        let chip_row = gtk4::Box::new(Orientation::Horizontal, 6);
        chip_row.set_margin_start(8);
        chip_row.set_margin_top(8);
        let group_first = gtk4::ToggleButton::with_label("CPU");
        for (index, name) in names.iter().enumerate() {
            let button = if index == 0 { group_first.clone() } else { gtk4::ToggleButton::with_label(name) };
            if index != 0 {
                button.set_group(Some(&group_first));
            }
            button.add_css_class("chip");
            let value = gtk4::Label::new(Some("—"));
            value.add_css_class("num");
            value.set_margin_start(6);
            chip_row.append(&button);
            chip_row.append(&value);
            if index == 0 {
                button.set_active(true);
            }
            let metric_set = Rc::clone(&metric);
            button.connect_toggled(move |button| {
                if button.is_active() {
                    metric_set.set(index as u8);
                }
            });
            chips.push((button, value));
        }

        let dropdown = gtk4::DropDown::from_strings(&["1 minute", "5 minutes", "15 minutes", "30 minutes"]);
        dropdown.set_selected(1);
        let range_set = Rc::clone(&range);
        dropdown.connect_selected_notify(move |dropdown| {
            range_set.set(RANGES.get(dropdown.selected() as usize).copied().unwrap_or(300));
        });
        chip_row.append(&dropdown);
        let export = gtk4::Button::with_label("Export CSV");
        export.add_css_class("tool");
        export.set_action_name(Some("win.export-csv"));
        chip_row.append(&export);

        let plot = DrawingArea::new();
        plot.add_css_class("plot");
        plot.set_content_height(260);
        plot.set_hexpand(true);
        let hist_draw = Rc::clone(&hist);
        let range_draw = Rc::clone(&range);
        let metric_draw = Rc::clone(&metric);
        let dark_draw = Rc::clone(&dark);
        let marker = Rc::new(Cell::new(None::<usize>));
        let marker_draw = Rc::clone(&marker);
        plot.set_draw_func(move |_, cr, width, height| {
            let hist = hist_draw.borrow();
            let take = range_draw.get().min(hist.len());
            let (series, color, ceiling): (Vec<f32>, _, _) = match metric_draw.get() {
                1 => (tail(&hist.mem, take), MEM, Some(100.0)),
                2 => (tail_sum(&hist.disk_r, &hist.disk_w, take), DISK, None),
                3 => (tail_sum(&hist.net_rx, &hist.net_tx, take), NET, None),
                4 => (tail(&hist.gpu, take), GPU, Some(100.0)),
                5 => (tail(&hist.bat, take), BAT, Some(100.0)),
                6 => (tail(&hist.swap, take), SWAP, Some(100.0)),
                _ => (tail(&hist.cpu, take), CPU, Some(100.0)),
            };
            let is_dark = dark_draw.get();
            spark::plot(cr, width, height, &series, ceiling, color, is_dark);
            if let Some(index) = marker_draw.get() {
                spark::marker(cr, width, height, index, series.len(), is_dark);
            }
        });
        let motion = gtk4::EventControllerMotion::new();
        let detail = gtk4::Label::new(Some("History fills in after the second sample."));
        detail.set_xalign(0.0);
        detail.add_css_class("ink-2");
        detail.set_margin_start(12);

        let tops = gtk4::Label::new(Some(""));
        tops.set_xalign(0.0);
        tops.set_yalign(0.0);
        tops.add_css_class("num");
        tops.set_margin_start(12);
        tops.set_margin_top(8);

        let plot_motion = plot.clone();
        let hist_motion = Rc::clone(&hist);
        let range_motion = Rc::clone(&range);
        let marker_motion = Rc::clone(&marker);
        let tops_motion = tops.clone();
        let detail_motion = detail.clone();
        motion.connect_motion(move |_, x, _| {
            let hist = hist_motion.borrow();
            let range = range_motion.get();
            let len = range.min(hist.len());
            let width = plot_motion.width().max(1);
            let next = if len < 2 {
                None
            } else {
                let span = (width as f64 - 2.0).max(1.0);
                let raw = ((x - 1.0) / span * (len - 1) as f64).round() as isize;
                Some(raw.clamp(0, (len - 1) as isize) as usize)
            };
            marker_motion.set(next);
            paint_tops(&hist, range, next, &tops_motion, &detail_motion);
            plot_motion.queue_draw();
        });
        let plot_leave = plot.clone();
        let hist_leave = Rc::clone(&hist);
        let range_leave = Rc::clone(&range);
        let marker_leave = Rc::clone(&marker);
        let tops_leave = tops.clone();
        let detail_leave = detail.clone();
        motion.connect_leave(move |_| {
            marker_leave.set(None);
            paint_tops(&hist_leave.borrow(), range_leave.get(), None, &tops_leave, &detail_leave);
            plot_leave.queue_draw();
        });
        plot.add_controller(motion);

        let root = gtk4::Box::new(Orientation::Vertical, 8);
        root.set_overflow(gtk4::Overflow::Hidden);
        let plot_wrap = gtk4::Box::new(Orientation::Vertical, 0);
        plot_wrap.add_css_class("panel");
        plot_wrap.append(&plot);
        root.append(&chip_row);
        root.append(&plot_wrap);
        root.append(&detail);
        root.append(&tops);

        // Redraw when the chip or range changes.
        let plot_redraw = plot.clone();
        for (button, _) in &chips {
            let plot_redraw = plot_redraw.clone();
            button.connect_toggled(move |_| plot_redraw.queue_draw());
        }
        let plot_range = plot.clone();
        let marker_range = Rc::clone(&marker);
        let hist_range = Rc::clone(&hist);
        let range_redraw = Rc::clone(&range);
        let tops_range = tops.clone();
        let detail_range = detail.clone();
        dropdown.connect_selected_notify(move |_| {
            marker_range.set(None);
            paint_tops(&hist_range.borrow(), range_redraw.get(), None, &tops_range, &detail_range);
            plot_range.queue_draw();
        });

        Self { root, range, marker, dark, hist, plot, chips, tops, detail }
    }

    pub fn set_dark(&self, dark: bool) {
        self.dark.set(dark);
        self.plot.queue_draw();
    }

    pub fn export_csv(&self) -> String {
        let hist = self.hist.borrow();
        let mut csv = String::from("index,cpu_pct,mem_pct,swap_pct,disk_read_bps,disk_write_bps,net_rx_bps,net_tx_bps,gpu_pct,battery_pct\n");
        for i in 0..hist.len() {
            csv.push_str(&format!(
                "{i},{:.2},{:.2},{:.2},{:.1},{:.1},{:.1},{:.1},{:.2},{:.2}\n",
                hist.cpu.get(i).copied().unwrap_or(0.0),
                hist.mem.get(i).copied().unwrap_or(0.0),
                hist.swap.get(i).copied().unwrap_or(0.0),
                hist.disk_r.get(i).copied().unwrap_or(0.0),
                hist.disk_w.get(i).copied().unwrap_or(0.0),
                hist.net_rx.get(i).copied().unwrap_or(0.0),
                hist.net_tx.get(i).copied().unwrap_or(0.0),
                hist.gpu.get(i).copied().unwrap_or(-1.0),
                hist.bat.get(i).copied().unwrap_or(-1.0),
            ));
        }
        csv
    }

    pub fn update(&self, hist: &HistSnapshot) {
        *self.hist.borrow_mut() = hist.clone();
        let last = |series: &[f32]| series.last().copied().filter(|value| value.is_finite() && *value >= 0.0);
        let readings = [
            last(&hist.cpu).map(|value| format!("{value:.0}%")).unwrap_or_else(|| "—".into()),
            last(&hist.mem).map(|value| format!("{value:.0}%")).unwrap_or_else(|| "—".into()),
            hist.disk_r.last().zip(hist.disk_w.last()).map(|(r, w)| rate((r + w) as f64)).unwrap_or_else(|| "—".into()),
            hist.net_rx.last().zip(hist.net_tx.last()).map(|(r, t)| rate((r + t) as f64)).unwrap_or_else(|| "—".into()),
            last(&hist.gpu).map(|value| format!("{value:.0}%")).unwrap_or_else(|| "—".into()),
            last(&hist.bat).map(|value| format!("{value:.0}%")).unwrap_or_else(|| "—".into()),
            last(&hist.swap).map(|value| format!("{value:.0}%")).unwrap_or_else(|| "—".into()),
        ];
        for ((_, label), reading) in self.chips.iter().zip(readings) {
            label.set_label(&reading);
        }
        paint_tops(hist, self.range.get(), self.marker.get(), &self.tops, &self.detail);
        self.plot.queue_draw();
    }
}

fn paint_tops(
    hist: &HistSnapshot,
    range: usize,
    marker: Option<usize>,
    tops: &gtk4::Label,
    detail: &gtk4::Label,
) {
    let take = range.min(hist.tops.len());
    if take == 0 {
        return;
    }
    let start = hist.tops.len().saturating_sub(take);
    let (heading, slice) = match marker.filter(|&idx| take >= 2 && idx < take) {
        Some(idx) => {
            let ago = take - 1 - idx;
            let heading = if ago == 0 {
                "Busiest processes (latest)".to_string()
            } else {
                format!("Busiest processes ({ago}s ago)")
            };
            (heading, &hist.tops[start + idx])
        }
        None => ("Latest processes".to_string(), &hist.tops[hist.tops.len() - 1]),
    };
    let mut text = format!("{heading}\n");
    for row in slice.iter() {
        text.push_str(&format!(
            "{:>7}   {:>6}   {:>10}   {:>10}   {:>5}   {}\n",
            row.pid,
            percent(row.cpu),
            bytes(row.rss),
            rate(row.net_bps),
            format!("{:.0}%", row.gpu),
            row.name
        ));
    }
    tops.set_label(&text);
    detail.set_label(&format!("{} samples kept in this session.", hist.len()));
}

fn tail(values: &[f32], take: usize) -> Vec<f32> {
    if take == 0 || values.is_empty() {
        return Vec::new();
    }
    let start = values.len().saturating_sub(take);
    values[start..].to_vec()
}

fn tail_sum(left: &[f32], right: &[f32], take: usize) -> Vec<f32> {
    let len = left.len().min(right.len());
    let start = len.saturating_sub(take);
    left[start..len].iter().zip(&right[start..len]).map(|(a, b)| a + b).collect()
}
