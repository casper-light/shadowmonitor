//! Small cairo charts. Values below zero are gaps (used when a GPU reading is missing).

pub fn series(cr: &gtk4::cairo::Context, width: i32, height: i32, values: &[f32], forced_max: Option<f32>, rgb: (f64, f64, f64)) {
    if width < 4 || height < 4 || values.len() < 2 {
        return;
    }
    let usable: Vec<f32> = values.iter().copied().filter(|value| value.is_finite() && *value >= 0.0).collect();
    if usable.len() < 2 {
        return;
    }
    let max = forced_max.unwrap_or_else(|| usable.iter().copied().fold(1.0, f32::max).max(1.0));
    let max = max.max(0.001);
    let width = width as f64;
    let height = height as f64;
    let last = (values.len() - 1) as f64;
    let x_of = |index: usize| 1.0 + index as f64 / last * (width - 2.0);
    let y_of = |value: f32| {
        let clamped = if value < 0.0 { 0.0 } else { value };
        let ratio = (clamped as f64 / max as f64).clamp(0.0, 1.0);
        height - 3.0 - ratio * (height - 8.0)
    };

    cr.new_path();
    cr.move_to(x_of(0), height - 1.0);
    for (index, value) in values.iter().enumerate() {
        cr.line_to(x_of(index), y_of(*value));
    }
    cr.line_to(x_of(values.len() - 1), height - 1.0);
    cr.close_path();
    cr.set_source_rgba(rgb.0, rgb.1, rgb.2, 0.16);
    let _ = cr.fill();

    cr.new_path();
    let mut started = false;
    for (index, value) in values.iter().enumerate() {
        if *value < 0.0 {
            started = false;
            continue;
        }
        if !started {
            cr.move_to(x_of(index), y_of(*value));
            started = true;
        } else {
            cr.line_to(x_of(index), y_of(*value));
        }
    }
    cr.set_source_rgb(rgb.0, rgb.1, rgb.2);
    cr.set_line_width(1.7);
    let _ = cr.stroke();
}

/// Grid, then the series. `dark` picks the grid ink.
pub fn plot(
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
    values: &[f32],
    forced_max: Option<f32>,
    rgb: (f64, f64, f64),
    dark: bool,
) {
    if width < 8 || height < 8 {
        return;
    }
    let (r, g, b, a) = if dark { (1.0, 1.0, 1.0, 0.06) } else { (0.0, 0.0, 0.0, 0.055) };
    cr.set_source_rgba(r, g, b, a);
    cr.set_line_width(1.0);
    for step in 1..4 {
        let y = height as f64 * step as f64 / 4.0;
        cr.move_to(0.0, y);
        cr.line_to(width as f64, y);
    }
    for step in 1..6 {
        let x = width as f64 * step as f64 / 6.0;
        cr.move_to(x, 0.0);
        cr.line_to(x, height as f64);
    }
    let _ = cr.stroke();
    series(cr, width, height, values, forced_max, rgb);
}

pub fn cores(cr: &gtk4::cairo::Context, width: i32, height: i32, cores: &[(String, f32)], dark: bool) {
    if cores.is_empty() || width < 20 || height < 20 {
        return;
    }
    let columns = ((width as f64) / 168.0).floor().max(1.0) as usize;
    let rows = cores.len().div_ceil(columns);
    let cell_w = width as f64 / columns as f64;
    let cell_h = height as f64 / rows as f64;
    for (index, (name, util)) in cores.iter().enumerate() {
        let column = index % columns;
        let row = index / columns;
        let x = column as f64 * cell_w + 8.0;
        let y = row as f64 * cell_h + 4.0;
        let bar_w = (cell_w - 16.0).max(8.0);
        if dark {
            cr.set_source_rgba(0.68, 0.74, 0.90, 0.95);
        } else {
            cr.set_source_rgba(0.22, 0.25, 0.34, 0.95);
        }
        cr.select_font_face("sans-serif", gtk4::cairo::FontSlant::Normal, gtk4::cairo::FontWeight::Normal);
        cr.set_font_size(12.0);
        cr.move_to(x, y + 13.0);
        let _ = cr.show_text(&format!("{name}   {util:.0}%"));
        let bar_y = y + 18.0;
        if dark {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.08);
        } else {
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.08);
        }
        round_rect(cr, x, bar_y, bar_w, 8.0, 4.0);
        let _ = cr.fill();
        let fill = bar_w * ((*util as f64) / 100.0).clamp(0.0, 1.0);
        if dark {
            cr.set_source_rgb(0.36, 0.55, 0.94);
        } else {
            cr.set_source_rgb(0.0, 0.40, 0.75);
        }
        round_rect(cr, x, bar_y, fill.max(if *util > 0.0 { 4.0 } else { 0.0 }), 8.0, 4.0);
        let _ = cr.fill();
    }
}

pub fn labeled_bars(
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
    items: &[(String, f32)],
    rgb: (f64, f64, f64),
    dark: bool,
) {
    if items.is_empty() || width < 20 || height < 20 {
        return;
    }
    let columns = ((width as f64) / 220.0).floor().max(1.0) as usize;
    let rows = items.len().div_ceil(columns);
    let cell_w = width as f64 / columns as f64;
    let cell_h = (height as f64 / rows as f64).min(42.0);
    for (index, (name, pct)) in items.iter().enumerate() {
        let column = index % columns;
        let row = index / columns;
        let x = column as f64 * cell_w + 10.0;
        let y = row as f64 * cell_h + 6.0;
        let bar_w = (cell_w - 20.0).max(8.0);
        if dark {
            cr.set_source_rgba(0.85, 0.87, 0.92, 0.92);
        } else {
            cr.set_source_rgba(0.18, 0.20, 0.26, 0.92);
        }
        cr.select_font_face("sans-serif", gtk4::cairo::FontSlant::Normal, gtk4::cairo::FontWeight::Normal);
        cr.set_font_size(12.0);
        cr.move_to(x, y + 12.0);
        let _ = cr.show_text(&format!("{name}   {pct:.0}%"));
        let bar_y = y + 18.0;
        if dark {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.08);
        } else {
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.08);
        }
        round_rect(cr, x, bar_y, bar_w, 8.0, 4.0);
        let _ = cr.fill();
        let fill = bar_w * ((*pct as f64) / 100.0).clamp(0.0, 1.0);
        cr.set_source_rgb(rgb.0, rgb.1, rgb.2);
        round_rect(cr, x, bar_y, fill.max(if *pct > 0.0 { 4.0 } else { 0.0 }), 8.0, 4.0);
        let _ = cr.fill();
    }
}

pub fn stacked_bar(
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
    segments: &[(f64, (f64, f64, f64))],
    total: f64,
    dark: bool,
) {
    if width < 16 || height < 8 || total <= 0.0 {
        return;
    }
    let w = width as f64;
    let h = height as f64;
    if dark {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.08);
    } else {
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.08);
    }
    round_rect(cr, 0.0, 0.0, w, h, h / 2.0);
    let _ = cr.fill();
    cr.save().ok();
    round_rect(cr, 0.0, 0.0, w, h, h / 2.0);
    cr.clip();
    let mut x = 0.0;
    for &(value, (r, g, b)) in segments {
        if value <= 0.0 {
            continue;
        }
        let seg_w = (value / total * w).max(0.0).min(w - x);
        if seg_w <= 0.0 {
            continue;
        }
        cr.set_source_rgb(r, g, b);
        cr.rectangle(x, 0.0, seg_w, h);
        let _ = cr.fill();
        x += seg_w;
    }
    cr.restore().ok();
}

pub fn marker(cr: &gtk4::cairo::Context, width: i32, height: i32, index: usize, len: usize, dark: bool) {
    if len < 2 || index >= len {
        return;
    }
    let x = 1.0 + index as f64 / (len - 1) as f64 * (width as f64 - 2.0);
    if dark {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.35);
    } else {
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.30);
    }
    cr.set_line_width(1.0);
    cr.move_to(x, 2.0);
    cr.line_to(x, height as f64 - 2.0);
    let _ = cr.stroke();
}

fn round_rect(cr: &gtk4::cairo::Context, x: f64, y: f64, w: f64, h: f64, radius: f64) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let r = radius.min(w / 2.0).min(h / 2.0);
    if r <= 0.0 {
        cr.rectangle(x, y, w, h);
        return;
    }
    let pi = std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -pi / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, pi / 2.0);
    cr.arc(x + r, y + h - r, r, pi / 2.0, pi);
    cr.arc(x + r, y + r, r, pi, 1.5 * pi);
    cr.close_path();
}
