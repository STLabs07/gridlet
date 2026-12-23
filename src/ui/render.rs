use std::collections::HashSet;
use std::ffi::c_void;

use cairo::Context;
use pango::ffi as pango_ffi;
use pango::glib::translate::{FromGlibPtrFull, ToGlibPtr};

use crate::model::address::col_to_letters;
use crate::model::format::format_value;
use crate::model::{CellValue, DateSystem, HAlign, RangeAddr, Sheet, VAlign};

// Tiny direct FFI bindings to libpangocairo-1.0 (already linked via gtk4!)
unsafe extern "C" {
    fn pango_cairo_create_layout(cr: *mut cairo::ffi::cairo_t) -> *mut pango_ffi::PangoLayout;
    fn pango_cairo_update_layout(cr: *mut cairo::ffi::cairo_t, layout: *mut pango_ffi::PangoLayout);
    fn pango_cairo_show_layout(cr: *mut cairo::ffi::cairo_t, layout: *mut pango_ffi::PangoLayout);
}

fn create_pango_layout(cr: &Context) -> pango::Layout {
    unsafe {
        let raw_cr = cr.to_raw_none();
        let raw_layout = pango_cairo_create_layout(raw_cr);
        pango::Layout::from_glib_full(raw_layout)
    }
}

fn show_pango_layout(cr: &Context, layout: &pango::Layout) {
    unsafe {
        let raw_cr = cr.to_raw_none();
        let raw_layout: *mut pango_ffi::PangoLayout = layout.to_glib_none().0;
        pango_cairo_update_layout(raw_cr, raw_layout);
        pango_cairo_show_layout(raw_cr, raw_layout);
    }
}

// Keep unused import guard clean
const _UNUSED: fn(*mut c_void) = |_| {};

pub const BASE_ROW_HEADER_W: f64 = 52.0;
pub const BASE_COL_HEADER_H: f64 = 24.0;
pub const FILTER_ICON_SIZE: f64 = 16.0;

#[derive(Debug, Clone)]
pub struct ViewState {
    pub scroll_x: f64,
    pub scroll_y: f64,
    pub zoom: f64,
    pub active_row: usize,
    pub active_col: usize,
    pub selection: RangeAddr,
    pub search_matches: HashSet<(usize, usize)>,
    pub active_match: Option<(usize, usize)>,
    pub hover_filter_col: Option<usize>,
    pub fill_preview: Option<RangeAddr>,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            scroll_x: 0.0,
            scroll_y: 0.0,
            zoom: 1.0,
            active_row: 0,
            active_col: 0,
            selection: RangeAddr::single(crate::model::CellAddr::new(0, 0)),
            search_matches: HashSet::new(),
            active_match: None,
            hover_filter_col: None,
            fill_preview: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum HitTarget {
    Corner,
    ColHeader { col: usize },
    ColResizeBorder { col: usize },
    RowHeader { row: usize },
    RowResizeBorder { row: usize },
    FilterButton { col: usize, x: f64, y: f64, w: f64, h: f64 },
    FillHandle,
    Cell { row: usize, col: usize },
}

/// Geometry helper for header widths scaled by zoom.
pub fn row_header_width(sheet: &Sheet, zoom: f64) -> f64 {
    let max_row_num = sheet.display_row_count();
    let digits = max_row_num.to_string().len().max(3);
    ((BASE_ROW_HEADER_W - 12.0) + digits as f64 * 7.5) * zoom
}

pub fn col_header_height(zoom: f64) -> f64 {
    BASE_COL_HEADER_H * zoom
}

/// Compute total pixel width of all display columns (unscaled).
pub fn total_content_width(sheet: &Sheet) -> f64 {
    let cols = sheet.display_col_count();
    let mut total = 0.0;
    for c in 0..cols {
        total += sheet.col_width(c);
    }
    total
}

/// Compute total pixel height of visible rows (unscaled).
pub fn total_content_height(sheet: &Sheet, view_rows: &[usize]) -> f64 {
    let mut total = 0.0;
    for &r in view_rows {
        total += sheet.row_height(r);
    }
    total
}

/// Compute unscaled x-offset of `col` relative to cell origin.
pub fn col_offset(sheet: &Sheet, col: usize) -> f64 {
    let mut x = 0.0;
    for c in 0..col {
        x += sheet.col_width(c);
    }
    x
}

/// Compute unscaled y-offset of `row` inside `view_rows`.
pub fn row_offset_in_view(sheet: &Sheet, view_rows: &[usize], target_row: usize) -> Option<f64> {
    let mut y = 0.0;
    for &r in view_rows {
        if r == target_row {
            return Some(y);
        }
        y += sheet.row_height(r);
    }
    None
}

/// Return the pixel rect `(x, y, w, h)` in widget coordinates of a cell `(row, col)` if currently visible.
pub fn cell_rect_on_screen(
    sheet: &Sheet,
    view_rows: &[usize],
    view: &ViewState,
    row: usize,
    col: usize,
) -> Option<(f64, f64, f64, f64)> {
    let z = view.zoom;
    let rh_w = row_header_width(sheet, z);
    let ch_h = col_header_height(z);
    let cx = col_offset(sheet, col);
    let cw = sheet.col_width(col);
    let ry = row_offset_in_view(sheet, view_rows, row)?;
    let rh = sheet.row_height(row);

    let frozen_rows = effective_frozen_rows(sheet);
    let y = if row_in_frozen(view_rows, row, frozen_rows) {
        ch_h + ry * z
    } else {
        ch_h + (ry - view.scroll_y) * z
    };
    let x = if col < sheet.frozen_cols {
        rh_w + cx * z
    } else {
        rh_w + (cx - view.scroll_x) * z
    };
    Some((x, y, cw * z, rh * z))
}

fn effective_frozen_rows(sheet: &Sheet) -> usize {
    if let Some(f) = &sheet.filter {
        sheet.frozen_rows.max(f.header_row + 1)
    } else {
        sheet.frozen_rows
    }
}

fn row_in_frozen(view_rows: &[usize], row: usize, frozen_count: usize) -> bool {
    if frozen_count == 0 {
        return false;
    }
    view_rows.iter().take(frozen_count).any(|&r| r == row)
}

/// Compute screen-space rect of the filter button inside header cell `(header_row, col)`.
pub fn filter_button_rect(
    sheet: &Sheet,
    view_rows: &[usize],
    view: &ViewState,
    col: usize,
) -> Option<(f64, f64, f64, f64)> {
    let f = sheet.filter.as_ref()?;
    if sheet.max_col > 0 && col >= sheet.max_col {
        return None;
    }
    let (x, y, w, h) = cell_rect_on_screen(sheet, view_rows, view, f.header_row, col)?;
    let sz = (FILTER_ICON_SIZE * view.zoom).min(h - 4.0).max(12.0);
    if w < sz + 8.0 {
        return None;
    }
    let bx = x + w - sz - 3.0 * view.zoom;
    let by = y + (h - sz) * 0.5;
    Some((bx, by, sz, sz))
}

/// Hit-test a widget coordinate `(px, py)` against headers, resize handles, filter buttons, fill handle, and cells.
pub fn hit_test(
    sheet: &Sheet,
    view_rows: &[usize],
    view: &ViewState,
    px: f64,
    py: f64,
    width: f64,
    height: f64,
) -> HitTarget {
    let z = view.zoom;
    let rh_w = row_header_width(sheet, z);
    let ch_h = col_header_height(z);
    let frozen_rows = effective_frozen_rows(sheet);
    let frozen_h = frozen_height_px(sheet, view_rows, frozen_rows, z);
    let frozen_w = frozen_width_px(sheet, sheet.frozen_cols, z);

    // Corner select-all button
    if px < rh_w && py < ch_h {
        return HitTarget::Corner;
    }

    // Check fill handle square at bottom-right corner of active selection first!
    if let Some((sx, sy, sw, sh)) = selection_rect_on_screen(sheet, view_rows, view, view.selection) {
        let hx = sx + sw;
        let hy = sy + sh;
        if px >= rh_w && py >= ch_h && (px - hx).abs() <= 6.0 && (py - hy).abs() <= 6.0 {
            return HitTarget::FillHandle;
        }
    }

    // Column header / resize border
    if py < ch_h && px >= rh_w && px <= width {
        let cols = sheet.display_col_count();
        let mut x = rh_w;
        for c in 0..cols {
            let cw = sheet.col_width(c) * z;
            if cw <= 0.0 {
                continue;
            }
            let draw_x = if c < sheet.frozen_cols {
                x
            } else {
                x - view.scroll_x * z
            };
            let right = draw_x + cw;
            if right >= rh_w && (px - right).abs() <= 4.5 {
                return HitTarget::ColResizeBorder { col: c };
            }
            if px >= draw_x && px < right {
                return HitTarget::ColHeader { col: c };
            }
            x += cw;
            if c >= sheet.frozen_cols && draw_x > width {
                break;
            }
        }
    }

    // Row header / resize border
    if px < rh_w && py >= ch_h && py <= height {
        let mut y = ch_h;
        for (vi, &r) in view_rows.iter().enumerate() {
            let rh = sheet.row_height(r) * z;
            if rh <= 0.0 {
                continue;
            }
            let draw_y = if vi < frozen_rows {
                y
            } else {
                y - view.scroll_y * z
            };
            let bottom = draw_y + rh;
            if bottom >= ch_h && (py - bottom).abs() <= 4.0 {
                return HitTarget::RowResizeBorder { row: r };
            }
            if py >= draw_y && py < bottom {
                return HitTarget::RowHeader { row: r };
            }
            y += rh;
            if vi >= frozen_rows && draw_y > height {
                break;
            }
        }
    }

    // Determine cell col
    let col = find_col_at_x(sheet, view, px, rh_w, frozen_w).unwrap_or(0);
    let row = find_row_at_y(sheet, view_rows, view, py, ch_h, frozen_rows, frozen_h).unwrap_or_else(|| {
        view_rows.last().copied().unwrap_or(0)
    });

    // Check filter button inside header cell
    if let Some(f) = &sheet.filter
        && row == f.header_row
        && let Some((bx, by, bw, bh)) = filter_button_rect(sheet, view_rows, view, col)
        && px >= bx - 2.0
        && px <= bx + bw + 2.0
        && py >= by - 2.0
        && py <= by + bh + 2.0
    {
        return HitTarget::FilterButton { col, x: bx, y: by, w: bw, h: bh };
    }

    HitTarget::Cell { row, col }
}

fn frozen_height_px(sheet: &Sheet, view_rows: &[usize], frozen_rows: usize, zoom: f64) -> f64 {
    let mut h = 0.0;
    for &r in view_rows.iter().take(frozen_rows) {
        h += sheet.row_height(r) * zoom;
    }
    h
}

fn frozen_width_px(sheet: &Sheet, frozen_cols: usize, zoom: f64) -> f64 {
    let mut w = 0.0;
    for c in 0..frozen_cols {
        w += sheet.col_width(c) * zoom;
    }
    w
}

fn find_col_at_x(sheet: &Sheet, view: &ViewState, px: f64, rh_w: f64, frozen_w: f64) -> Option<usize> {
    let z = view.zoom;
    let cols = sheet.display_col_count();
    let mut x = 0.0;
    if px < rh_w + frozen_w && sheet.frozen_cols > 0 {
        for c in 0..sheet.frozen_cols {
            let cw = sheet.col_width(c) * z;
            if px < rh_w + x + cw {
                return Some(c);
            }
            x += cw;
        }
    }
    let content_x = ((px - rh_w) / z + view.scroll_x).max(0.0);
    let mut acc = 0.0;
    for c in 0..cols {
        let cw = sheet.col_width(c);
        if content_x < acc + cw {
            return Some(c);
        }
        acc += cw;
    }
    Some(cols.saturating_sub(1))
}

fn find_row_at_y(
    sheet: &Sheet,
    view_rows: &[usize],
    view: &ViewState,
    py: f64,
    ch_h: f64,
    frozen_rows: usize,
    frozen_h: f64,
) -> Option<usize> {
    let z = view.zoom;
    if py < ch_h + frozen_h && frozen_rows > 0 {
        let mut y = 0.0;
        for &r in view_rows.iter().take(frozen_rows) {
            let rh = sheet.row_height(r) * z;
            if py < ch_h + y + rh {
                return Some(r);
            }
            y += rh;
        }
    }
    let content_y = ((py - ch_h) / z + view.scroll_y).max(0.0);
    let mut acc = 0.0;
    for &r in view_rows {
        let rh = sheet.row_height(r);
        if content_y < acc + rh {
            return Some(r);
        }
        acc += rh;
    }
    view_rows.last().copied()
}

fn selection_rect_on_screen(
    sheet: &Sheet,
    view_rows: &[usize],
    view: &ViewState,
    range: RangeAddr,
) -> Option<(f64, f64, f64, f64)> {
    let (x1, y1, _, _) = cell_rect_on_screen(sheet, view_rows, view, range.start.row, range.start.col)?;
    let (x2, y2, w2, h2) = cell_rect_on_screen(sheet, view_rows, view, range.end.row, range.end.col)?;
    Some((x1, y1, (x2 + w2) - x1, (y2 + h2) - y1))
}

/// Core pure Cairo + PangoCairo spreadsheet renderer!
/// Powers both the live GTK4 DrawingArea AND headless PNG visual snapshot tests.
pub fn render_sheet(
    cr: &Context,
    sheet: &Sheet,
    view_rows: &[usize],
    view: &ViewState,
    date_system: DateSystem,
    width: f64,
    height: f64,
) {
    let z = view.zoom;
    let rh_w = row_header_width(sheet, z);
    let ch_h = col_header_height(z);
    let frozen_rows = effective_frozen_rows(sheet);
    let frozen_h = frozen_height_px(sheet, view_rows, frozen_rows, z);
    let frozen_w = frozen_width_px(sheet, sheet.frozen_cols, z);

    // Clear canvas with crisp white
    cr.set_source_rgb(1.0, 1.0, 1.0);
    let _ = cr.paint();

    // Determine visible column span (scrollable region)
    let total_cols = sheet.display_col_count();
    let mut col_positions: Vec<(usize, f64, f64)> = Vec::new(); // (col_idx, draw_x, width_px)
    let mut cx = 0.0;
    for c in 0..total_cols {
        let cw = sheet.col_width(c) * z;
        if cw <= 0.0 {
            continue;
        }
        let draw_x = rh_w + cx - view.scroll_x * z;
        if draw_x + cw >= rh_w && draw_x <= width {
            if c >= sheet.frozen_cols {
                col_positions.push((c, draw_x, cw));
            }
        }
        if draw_x > width && c >= sheet.frozen_cols {
            break;
        }
        cx += cw;
    }

    // Build visible frozen column positions
    let mut frozen_col_positions: Vec<(usize, f64, f64)> = Vec::new();
    let mut fx = rh_w;
    for c in 0..sheet.frozen_cols.min(total_cols) {
        let cw = sheet.col_width(c) * z;
        if cw > 0.0 {
            frozen_col_positions.push((c, fx, cw));
            fx += cw;
        }
    }

    // Determine visible row spans
    let mut row_positions: Vec<(usize, usize, f64, f64)> = Vec::new(); // (view_idx, row_idx, draw_y, height_px)
    let mut frozen_row_positions: Vec<(usize, usize, f64, f64)> = Vec::new();
    let mut ry = 0.0;
    let mut fry = ch_h;
    for (vi, &r) in view_rows.iter().enumerate() {
        let rh = sheet.row_height(r) * z;
        if rh <= 0.0 {
            continue;
        }
        if vi < frozen_rows {
            frozen_row_positions.push((vi, r, fry, rh));
            fry += rh;
        } else {
            let draw_y = ch_h + ry - view.scroll_y * z;
            if draw_y + rh >= ch_h + frozen_h && draw_y <= height {
                row_positions.push((vi, r, draw_y, rh));
            }
            if draw_y > height {
                break;
            }
        }
        ry += rh;
    }

    let layout = create_pango_layout(cr);

    // 1. Scrollable main body quadrant
    let _ = cr.save();
    cr.rectangle(rh_w + frozen_w, ch_h + frozen_h, (width - rh_w - frozen_w).max(0.0), (height - ch_h - frozen_h).max(0.0));
    cr.clip();
    draw_cells_quadrant(cr, &layout, sheet, &row_positions, &col_positions, view, date_system);
    draw_selection_overlay(cr, sheet, view_rows, view);
    let _ = cr.restore();

    // 2. Frozen rows (top scrollable columns)
    if !frozen_row_positions.is_empty() {
        let _ = cr.save();
        cr.rectangle(rh_w + frozen_w, ch_h, (width - rh_w - frozen_w).max(0.0), frozen_h);
        cr.clip();
        draw_cells_quadrant(cr, &layout, sheet, &frozen_row_positions, &col_positions, view, date_system);
        let _ = cr.restore();
    }

    // 3. Frozen cols (left scrollable rows)
    if !frozen_col_positions.is_empty() {
        let _ = cr.save();
        cr.rectangle(rh_w, ch_h + frozen_h, frozen_w, (height - ch_h - frozen_h).max(0.0));
        cr.clip();
        draw_cells_quadrant(cr, &layout, sheet, &row_positions, &frozen_col_positions, view, date_system);
        let _ = cr.restore();
    }

    // 4. Frozen top-left corner cells
    if !frozen_row_positions.is_empty() && !frozen_col_positions.is_empty() {
        let _ = cr.save();
        cr.rectangle(rh_w, ch_h, frozen_w, frozen_h);
        cr.clip();
        draw_cells_quadrant(cr, &layout, sheet, &frozen_row_positions, &frozen_col_positions, view, date_system);
        let _ = cr.restore();
    }

    // Draw crisp active selection / fill handle over the whole cell area (clipped to cells area)
    let _ = cr.save();
    cr.rectangle(rh_w, ch_h, (width - rh_w).max(0.0), (height - ch_h).max(0.0));
    cr.clip();
    draw_active_outline(cr, sheet, view_rows, view);
    let _ = cr.restore();

    // Frozen pane crisp divider lines
    if frozen_h > 0.0 {
        let fy = (ch_h + frozen_h).floor() + 0.5;
        cr.set_source_rgb(0.50, 0.53, 0.55);
        cr.set_line_width(1.5);
        cr.move_to(rh_w, fy);
        cr.line_to(width, fy);
        let _ = cr.stroke();
    }
    if frozen_w > 0.0 {
        let fx_line = (rh_w + frozen_w).floor() + 0.5;
        cr.set_source_rgb(0.50, 0.53, 0.55);
        cr.set_line_width(1.5);
        cr.move_to(fx_line, ch_h);
        cr.line_to(fx_line, height);
        let _ = cr.stroke();
    }

    // 5. Column headers
    draw_col_headers(cr, &layout, sheet, &frozen_col_positions, &col_positions, view, rh_w, ch_h, width);

    // 6. Row headers (showing original row numbers + green gap marker when filtered!)
    draw_row_headers(cr, &layout, sheet, view_rows, &frozen_row_positions, &row_positions, view, rh_w, ch_h, frozen_h, height);

    // 7. Top-left select-all corner button
    cr.set_source_rgb(0.973, 0.976, 0.980);
    cr.rectangle(0.0, 0.0, rh_w, ch_h);
    let _ = cr.fill();
    cr.set_source_rgb(0.769, 0.780, 0.773);
    cr.set_line_width(1.0);
    cr.move_to(rh_w - 0.5, 0.0);
    cr.line_to(rh_w - 0.5, ch_h);
    cr.move_to(0.0, ch_h - 0.5);
    cr.line_to(rh_w, ch_h - 0.5);
    let _ = cr.stroke();
    // Subtle corner triangle like Sheets
    cr.set_source_rgb(0.75, 0.77, 0.80);
    cr.move_to(rh_w - 5.0, ch_h - 14.0);
    cr.line_to(rh_w - 5.0, ch_h - 5.0);
    cr.line_to(rh_w - 14.0, ch_h - 5.0);
    cr.close_path();
    let _ = cr.fill();
}

fn draw_cells_quadrant(
    cr: &Context,
    layout: &pango::Layout,
    sheet: &Sheet,
    rows: &[(usize, usize, f64, f64)],
    cols: &[(usize, f64, f64)],
    view: &ViewState,
    date_system: DateSystem,
) {
    let z = view.zoom;
    let filter_header_row = sheet.filter.as_ref().map(|f| f.header_row);

    // Background fills + gridlines + cell content
    for &(_vi, r, y, h) in rows {
        let is_filter_hdr = filter_header_row == Some(r);
        for &(c, x, w) in cols {
            // Skip non-origin cells inside a merge range (origin paints the merged box)
            if let Some(m) = sheet.find_merge(r, c)
                && (m.start.row != r || m.start.col != c)
            {
                continue;
            }
            let (cell_w, cell_h) = if let Some(m) = sheet.find_merge(r, c) {
                let mut mw = 0.0;
                for mc in m.start.col..=m.end.col {
                    mw += sheet.col_width(mc) * z;
                }
                let mut mh = 0.0;
                for mr in m.start.row..=m.end.row {
                    mh += sheet.row_height(mr) * z;
                }
                (mw, mh)
            } else {
                (w, h)
            };

            let style = sheet.get_style(r, c);
            let is_col_filtered = is_filter_hdr
                && sheet.filter.as_ref().is_some_and(|f| f.is_col_filtered(c));

            // Cell background color
            if let Some(bg) = style.bg_color {
                let (cr_r, cr_g, cr_b) = bg.f64_tuple();
                cr.set_source_rgb(cr_r, cr_g, cr_b);
                cr.rectangle(x, y, cell_w, cell_h);
                let _ = cr.fill();
            } else if is_col_filtered {
                cr.set_source_rgb(0.902, 0.957, 0.918); // soft Sheets green #e6f4ea
                cr.rectangle(x, y, cell_w, cell_h);
                let _ = cr.fill();
            } else if is_filter_hdr {
                cr.set_source_rgb(0.965, 0.973, 0.980); // subtle header shading
                cr.rectangle(x, y, cell_w, cell_h);
                let _ = cr.fill();
            }

            // Search highlight fill (Google Sheets green highlight!)
            let is_active_match = view.active_match == Some((r, c));
            let is_match = view.search_matches.contains(&(r, c));
            if is_active_match {
                cr.set_source_rgba(0.204, 0.659, 0.325, 0.36);
                cr.rectangle(x, y, cell_w, cell_h);
                let _ = cr.fill();
            } else if is_match {
                cr.set_source_rgba(0.059, 0.616, 0.345, 0.18);
                cr.rectangle(x, y, cell_w, cell_h);
                let _ = cr.fill();
            }

            // Subtle default gridline
            cr.set_source_rgb(0.878, 0.886, 0.898); // #e0e2e5
            cr.set_line_width(1.0);
            let rx = (x + cell_w).floor() + 0.5;
            let by = (y + cell_h).floor() + 0.5;
            cr.move_to(rx, y);
            cr.line_to(rx, y + cell_h);
            cr.move_to(x, by);
            cr.line_to(x + cell_w, by);
            let _ = cr.stroke();

            // Custom cell borders
            if style.borders.any() {
                cr.set_source_rgb(0.37, 0.39, 0.41);
                cr.set_line_width(1.25);
                if style.borders.top {
                    let yy = y.floor() + 0.5;
                    cr.move_to(x, yy);
                    cr.line_to(x + cell_w, yy);
                }
                if style.borders.bottom {
                    let yy = (y + cell_h).floor() + 0.5;
                    cr.move_to(x, yy);
                    cr.line_to(x + cell_w, yy);
                }
                if style.borders.left {
                    let xx = x.floor() + 0.5;
                    cr.move_to(xx, y);
                    cr.line_to(xx, y + cell_h);
                }
                if style.borders.right {
                    let xx = (x + cell_w).floor() + 0.5;
                    cr.move_to(xx, y);
                    cr.line_to(xx, y + cell_h);
                }
                let _ = cr.stroke();
            }

            // Text rendering
            let val = sheet.get_value(r, c);
            if !val.is_empty() {
                let text = format_value(val, &style.num_fmt, date_system);
                if !text.is_empty() {
                    let pad_right = if is_filter_hdr {
                        (FILTER_ICON_SIZE + 8.0) * z
                    } else {
                        5.0 * z
                    };
                    let pad_left = 5.0 * z;
                    let avail_w = (cell_w - pad_left - pad_right).max(1.0);

                    let mut desc = pango::FontDescription::new();
                    desc.set_family("Liberation Sans, Noto Sans, DejaVu Sans");
                    let pt = (if style.font_size == 0 { crate::model::DEFAULT_FONT_SIZE } else { style.font_size }) as f64 * z;
                    desc.set_size((pt * pango::SCALE as f64) as i32);
                    if style.bold || is_filter_hdr {
                        desc.set_weight(pango::Weight::Bold);
                    } else {
                        desc.set_weight(pango::Weight::Normal);
                    }
                    desc.set_style(if style.italic {
                        pango::Style::Italic
                    } else {
                        pango::Style::Normal
                    });
                    layout.set_font_description(Some(&desc));

                    // Single-line display unless wrap enabled (replace newlines with spaces when not wrapping)
                    let display_s = if style.wrap {
                        std::borrow::Cow::Borrowed(text.as_str())
                    } else if text.contains('\n') {
                        std::borrow::Cow::Owned(text.replace('\n', " "))
                    } else {
                        std::borrow::Cow::Borrowed(text.as_str())
                    };
                    layout.set_text(&display_s);
                    layout.set_width((avail_w * pango::SCALE as f64) as i32);
                    layout.set_ellipsize(if style.wrap {
                        pango::EllipsizeMode::None
                    } else {
                        pango::EllipsizeMode::End
                    });
                    if style.wrap {
                        layout.set_wrap(pango::WrapMode::WordChar);
                    }

                    // Underline / strikethrough attributes
                    if style.underline || style.strikethrough {
                        let attrs = pango::AttrList::new();
                        if style.underline {
                            attrs.insert(pango::AttrInt::new_underline(pango::Underline::Single));
                        }
                        if style.strikethrough {
                            attrs.insert(pango::AttrInt::new_strikethrough(true));
                        }
                        layout.set_attributes(Some(&attrs));
                    } else {
                        layout.set_attributes(None);
                    }

                    let align = match style.h_align {
                        HAlign::Auto => match val {
                            CellValue::Number(_) => HAlign::Right,
                            CellValue::Bool(_) | CellValue::Error(_) => HAlign::Center,
                            _ => HAlign::Left,
                        },
                        other => other,
                    };
                    layout.set_alignment(match align {
                        HAlign::Right => pango::Alignment::Right,
                        HAlign::Center => pango::Alignment::Center,
                        _ => pango::Alignment::Left,
                    });

                    let (_lw, lh) = layout.pixel_size();
                    let ty = match style.v_align {
                        VAlign::Top => y + 2.0 * z,
                        VAlign::Bottom => y + cell_h - lh as f64 - 2.0 * z,
                        VAlign::Middle => y + (cell_h - lh as f64) * 0.5,
                    };

                    // Foreground color
                    if matches!(val, CellValue::Error(_)) {
                        cr.set_source_rgb(0.851, 0.188, 0.145); // red #d93025
                    } else if is_col_filtered && style.fg_color.is_none() {
                        cr.set_source_rgb(0.075, 0.451, 0.200); // green #137333
                    } else if let Some(fg) = style.fg_color {
                        let (fr, fg_c, fb) = fg.f64_tuple();
                        cr.set_source_rgb(fr, fg_c, fb);
                    } else {
                        cr.set_source_rgb(0.122, 0.122, 0.122); // #1f1f1f
                    }

                    let _ = cr.save();
                    cr.rectangle(x + 1.0, y + 1.0, (cell_w - 2.0).max(0.0), (cell_h - 2.0).max(0.0));
                    cr.clip();
                    cr.move_to(x + pad_left, ty);
                    show_pango_layout(cr, layout);
                    let _ = cr.restore();
                }
            }

            // Filter dropdown funnel button in header row (only on populated table columns!)
            if is_filter_hdr && (sheet.max_col == 0 || c < sheet.max_col) {
                let sz = (FILTER_ICON_SIZE * z).min(cell_h - 4.0).max(12.0);
                if cell_w >= sz + 8.0 {
                    let bx = x + cell_w - sz - 3.0 * z;
                    let by = y + (cell_h - sz) * 0.5;
                    let hovered = view.hover_filter_col == Some(c);
                    let dark_bg = style.bg_color.is_some_and(|bg| {
                        let (r, g, b) = bg.f64_tuple();
                        0.299 * r + 0.587 * g + 0.114 * b < 0.58
                    });
                    draw_filter_icon(cr, bx, by, sz, is_col_filtered, hovered, dark_bg);
                }
            }

            // Search match crisp border outline
            if is_active_match {
                cr.set_source_rgb(0.059, 0.616, 0.345); // #0f9d58
                cr.set_line_width(2.0);
                cr.rectangle(x + 1.0, y + 1.0, (cell_w - 2.0).max(0.0), (cell_h - 2.0).max(0.0));
                let _ = cr.stroke();
            } else if is_match {
                cr.set_source_rgb(0.204, 0.659, 0.325);
                cr.set_line_width(1.2);
                cr.rectangle(x + 0.6, y + 0.6, (cell_w - 1.2).max(0.0), (cell_h - 1.2).max(0.0));
                let _ = cr.stroke();
            }
        }
    }
}

fn draw_filter_icon(cr: &Context, x: f64, y: f64, sz: f64, active: bool, hovered: bool, dark_bg: bool) {
    // Rounded pill backdrop
    let rad = 3.0;
    cr.new_sub_path();
    cr.arc(x + sz - rad, y + rad, rad, -std::f64::consts::FRAC_PI_2, 0.0);
    cr.arc(x + sz - rad, y + sz - rad, rad, 0.0, std::f64::consts::FRAC_PI_2);
    cr.arc(x + rad, y + sz - rad, rad, std::f64::consts::FRAC_PI_2, std::f64::consts::PI);
    cr.arc(x + rad, y + rad, rad, std::f64::consts::PI, 3.0 * std::f64::consts::FRAC_PI_2);
    cr.close_path();

    if active {
        cr.set_source_rgb(0.094, 0.502, 0.220); // Google Sheets green #188038
        if dark_bg {
            let _ = cr.fill_preserve();
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.85);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
        } else {
            let _ = cr.fill();
        }
        // Crisp funnel glyph in white
        cr.set_source_rgb(1.0, 1.0, 1.0);
        let p = sz * 0.22;
        cr.move_to(x + p, y + p + 1.0);
        cr.line_to(x + sz - p, y + p + 1.0);
        cr.line_to(x + sz * 0.58, y + sz * 0.55);
        cr.line_to(x + sz * 0.58, y + sz - p);
        cr.line_to(x + sz * 0.42, y + sz - p - 1.0);
        cr.line_to(x + sz * 0.42, y + sz * 0.55);
        cr.close_path();
        let _ = cr.fill();
    } else {
        if hovered {
            if dark_bg {
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.25);
            } else {
                cr.set_source_rgb(0.84, 0.87, 0.90);
            }
            let _ = cr.fill();
        } else {
            cr.new_path();
        }
        // Google Sheets classic 3 descending horizontal bars filter icon!
        if dark_bg {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.92);
        } else {
            cr.set_source_rgb(0.37, 0.39, 0.41);
        }
        cr.set_line_width((sz * 0.11).max(1.3));
        cr.set_line_cap(cairo::LineCap::Round);
        let cx = x + sz * 0.5;
        for (i, half_w) in [sz * 0.31, sz * 0.21, sz * 0.10].iter().enumerate() {
            let ly = y + sz * (0.31 + i as f64 * 0.19);
            cr.move_to(cx - half_w, ly);
            cr.line_to(cx + half_w, ly);
        }
        let _ = cr.stroke();
    }
}

fn draw_selection_overlay(cr: &Context, sheet: &Sheet, view_rows: &[usize], view: &ViewState) {
    if view.selection.is_single() {
        return;
    }
    if let Some((sx, sy, sw, sh)) = selection_rect_on_screen(sheet, view_rows, view, view.selection) {
        cr.set_source_rgba(0.102, 0.451, 0.910, 0.10); // #1a73e8 at 10%
        cr.rectangle(sx, sy, sw, sh);
        let _ = cr.fill();
    }
}

fn draw_active_outline(cr: &Context, sheet: &Sheet, view_rows: &[usize], view: &ViewState) {
    // Dashed autofill preview border
    if let Some(fp) = view.fill_preview
        && let Some((px, py, pw, ph)) = selection_rect_on_screen(sheet, view_rows, view, fp)
    {
        cr.set_source_rgb(0.102, 0.451, 0.910);
        cr.set_line_width(1.5);
        cr.set_dash(&[4.0, 3.0], 0.0);
        cr.rectangle(px + 0.5, py + 0.5, pw - 1.0, ph - 1.0);
        let _ = cr.stroke();
        cr.set_dash(&[], 0.0);
    }

    // Outer selection border
    if let Some((sx, sy, sw, sh)) = selection_rect_on_screen(sheet, view_rows, view, view.selection) {
        cr.set_source_rgb(0.102, 0.451, 0.910); // Google Sheets blue #1a73e8
        cr.set_line_width(if view.selection.is_single() { 2.0 } else { 1.5 });
        cr.rectangle(sx + 0.5, sy + 0.5, (sw - 1.0).max(0.0), (sh - 1.0).max(0.0));
        let _ = cr.stroke();

        // Fill handle square at bottom-right corner
        let hx = sx + sw - 3.5;
        let hy = sy + sh - 3.5;
        cr.set_source_rgb(0.102, 0.451, 0.910);
        cr.rectangle(hx, hy, 7.0, 7.0);
        let _ = cr.fill();
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.set_line_width(1.0);
        cr.rectangle(hx, hy, 7.0, 7.0);
        let _ = cr.stroke();
    }

    // Active cell crisp 2px border if inside multi-cell selection
    if !view.selection.is_single()
        && let Some((ax, ay, aw, ah)) = cell_rect_on_screen(sheet, view_rows, view, view.active_row, view.active_col)
    {
        cr.set_source_rgb(0.102, 0.451, 0.910);
        cr.set_line_width(2.0);
        cr.rectangle(ax + 1.0, ay + 1.0, (aw - 2.0).max(0.0), (ah - 2.0).max(0.0));
        let _ = cr.stroke();
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_col_headers(
    cr: &Context,
    layout: &pango::Layout,
    sheet: &Sheet,
    frozen_cols: &[(usize, f64, f64)],
    scroll_cols: &[(usize, f64, f64)],
    view: &ViewState,
    rh_w: f64,
    ch_h: f64,
    width: f64,
) {
    let z = view.zoom;
    cr.set_source_rgb(0.973, 0.976, 0.980); // #f8f9fa
    cr.rectangle(rh_w, 0.0, (width - rh_w).max(0.0), ch_h);
    let _ = cr.fill();

    let mut desc = pango::FontDescription::new();
    desc.set_family("Liberation Sans, Noto Sans, DejaVu Sans");
    desc.set_size(((9.5 * z) * pango::SCALE as f64) as i32);

    let mut draw_one = |c: usize, x: f64, w: f64| {
        let in_sel = c >= view.selection.start.col && c <= view.selection.end.col;
        let filtered = sheet.filter.as_ref().is_some_and(|f| f.is_col_filtered(c));
        if in_sel {
            cr.set_source_rgb(0.827, 0.890, 0.992); // #d3e3fd
            cr.rectangle(x, 0.0, w, ch_h);
            let _ = cr.fill();
        } else if filtered {
            cr.set_source_rgb(0.898, 0.957, 0.914);
            cr.rectangle(x, 0.0, w, ch_h);
            let _ = cr.fill();
        }

        // Right & bottom border
        cr.set_source_rgb(0.769, 0.780, 0.773);
        cr.set_line_width(1.0);
        let rx = (x + w).floor() + 0.5;
        cr.move_to(rx, 0.0);
        cr.line_to(rx, ch_h);
        let _ = cr.stroke();

        // Letter label
        desc.set_weight(if in_sel || filtered {
            pango::Weight::Bold
        } else {
            pango::Weight::Normal
        });
        layout.set_font_description(Some(&desc));
        layout.set_attributes(None);
        layout.set_width((w * pango::SCALE as f64) as i32);
        layout.set_alignment(pango::Alignment::Center);
        layout.set_ellipsize(pango::EllipsizeMode::None);
        layout.set_text(&col_to_letters(c));
        let (_, lh) = layout.pixel_size();
        if filtered {
            cr.set_source_rgb(0.075, 0.451, 0.200);
        } else if in_sel {
            cr.set_source_rgb(0.043, 0.341, 0.816);
        } else {
            cr.set_source_rgb(0.267, 0.278, 0.275);
        }
        cr.move_to(x, (ch_h - lh as f64) * 0.5);
        show_pango_layout(cr, layout);
    };

    let _ = cr.save();
    cr.rectangle(rh_w, 0.0, (width - rh_w).max(0.0), ch_h);
    cr.clip();
    for &(c, x, w) in scroll_cols {
        draw_one(c, x, w);
    }
    for &(c, x, w) in frozen_cols {
        draw_one(c, x, w);
    }
    let _ = cr.restore();

    cr.set_source_rgb(0.769, 0.780, 0.773);
    cr.set_line_width(1.0);
    let by = ch_h.floor() - 0.5;
    cr.move_to(rh_w, by);
    cr.line_to(width, by);
    let _ = cr.stroke();
}

#[allow(clippy::too_many_arguments)]
fn draw_row_headers(
    cr: &Context,
    layout: &pango::Layout,
    sheet: &Sheet,
    view_rows: &[usize],
    frozen_rows: &[(usize, usize, f64, f64)],
    scroll_rows: &[(usize, usize, f64, f64)],
    view: &ViewState,
    rh_w: f64,
    ch_h: f64,
    frozen_h: f64,
    height: f64,
) {
    let z = view.zoom;
    cr.set_source_rgb(0.973, 0.976, 0.980);
    cr.rectangle(0.0, ch_h, rh_w, (height - ch_h).max(0.0));
    let _ = cr.fill();

    let mut desc = pango::FontDescription::new();
    desc.set_family("Liberation Sans, Noto Sans, DejaVu Sans");
    desc.set_size(((9.5 * z) * pango::SCALE as f64) as i32);

    let mut draw_one = |vi: usize, r: usize, y: f64, h: f64| {
        let in_sel = r >= view.selection.start.row && r <= view.selection.end.row;
        let is_filtered = sheet.visible_rows.is_some();
        if in_sel {
            cr.set_source_rgb(0.827, 0.890, 0.992);
            cr.rectangle(0.0, y, rh_w, h);
            let _ = cr.fill();
        } else if is_filtered && sheet.filter.as_ref().is_none_or(|f| r > f.header_row) {
            // Subtle green accent stripe for filtered rows (like Google Sheets!)
            cr.set_source_rgb(0.094, 0.502, 0.220);
            cr.rectangle(0.0, y, 3.0, h);
            let _ = cr.fill();
        }

        // Gap marker if previous visible row wasn't immediately adjacent (filtered out rows!)
        let has_gap_above = vi > 0 && view_rows[vi - 1] + 1 < r;
        if has_gap_above {
            cr.set_source_rgb(0.094, 0.502, 0.220);
            cr.set_line_width(2.0);
            cr.move_to(0.0, y + 0.5);
            cr.line_to(rh_w, y + 0.5);
            let _ = cr.stroke();
        } else {
            cr.set_source_rgb(0.769, 0.780, 0.773);
            cr.set_line_width(1.0);
            let by = (y + h).floor() + 0.5;
            cr.move_to(0.0, by);
            cr.line_to(rh_w, by);
            let _ = cr.stroke();
        }

        desc.set_weight(if in_sel {
            pango::Weight::Bold
        } else {
            pango::Weight::Normal
        });
        layout.set_font_description(Some(&desc));
        layout.set_attributes(None);
        layout.set_width((rh_w * pango::SCALE as f64) as i32);
        layout.set_alignment(pango::Alignment::Center);
        layout.set_ellipsize(pango::EllipsizeMode::None);
        layout.set_text(&(r + 1).to_string());
        let (_, lh) = layout.pixel_size();
        if in_sel {
            cr.set_source_rgb(0.043, 0.341, 0.816);
        } else if is_filtered && sheet.filter.as_ref().is_none_or(|f| r > f.header_row) {
            cr.set_source_rgb(0.075, 0.451, 0.200);
        } else {
            cr.set_source_rgb(0.267, 0.278, 0.275);
        }
        cr.move_to(0.0, y + (h - lh as f64) * 0.5);
        show_pango_layout(cr, layout);
    };

    let _ = cr.save();
    cr.rectangle(0.0, ch_h + frozen_h, rh_w, (height - ch_h - frozen_h).max(0.0));
    cr.clip();
    for &(vi, r, y, h) in scroll_rows {
        draw_one(vi, r, y, h);
    }
    let _ = cr.restore();

    let _ = cr.save();
    cr.rectangle(0.0, ch_h, rh_w, frozen_h);
    cr.clip();
    for &(vi, r, y, h) in frozen_rows {
        draw_one(vi, r, y, h);
    }
    let _ = cr.restore();

    cr.set_source_rgb(0.769, 0.780, 0.773);
    cr.set_line_width(1.0);
    let rx = rh_w.floor() - 0.5;
    cr.move_to(rx, ch_h);
    cr.line_to(rx, height);
    let _ = cr.stroke();
}

/// Render a sheet snapshot directly to a PNG file (used by visual inspection tests!).
pub fn render_sheet_to_png(
    sheet: &Sheet,
    view: &ViewState,
    date_system: DateSystem,
    width: i32,
    height: i32,
    out_path: &std::path::Path,
) -> Result<(), String> {
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height)
        .map_err(|e| e.to_string())?;
    let cr = Context::new(&surface).map_err(|e| e.to_string())?;
    let view_rows = sheet.build_view_rows(true);
    render_sheet(&cr, sheet, &view_rows, view, date_system, width as f64, height as f64);
    let mut file = std::fs::File::create(out_path).map_err(|e| e.to_string())?;
    surface.write_to_png(&mut file).map_err(|e| e.to_string())?;
    Ok(())
}
