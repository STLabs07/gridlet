use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::model::history::History;
use crate::model::{CellAddr, RangeAddr, Rgb, Workbook};
use crate::search::{SearchMatch, SearchOptions};
use crate::ui::render::{self, ViewState};

/// Cached GTK widget handles needed to keep toolbar, formula bar, canvas, find bar, and status tabs in sync.
#[derive(Clone, Default)]
pub struct UiWidgets {
    pub window: Option<gtk::ApplicationWindow>,
    pub root_overlay: Option<gtk::Overlay>,
    pub title_entry: Option<gtk::Entry>,
    pub dirty_label: Option<gtk::Label>,
    pub format_badge: Option<gtk::Label>,
    pub name_box: Option<gtk::Entry>,
    pub formula_entry: Option<gtk::Entry>,
    pub canvas: Option<gtk::DrawingArea>,
    pub canvas_overlay: Option<gtk::Overlay>,
    pub inline_editor: Option<gtk::Entry>,
    pub hscroll: Option<gtk::Scrollbar>,
    pub vscroll: Option<gtk::Scrollbar>,
    pub h_adj: Option<gtk::Adjustment>,
    pub v_adj: Option<gtk::Adjustment>,
    pub tabs_box: Option<gtk::Box>,
    pub stats_label: Option<gtk::Label>,
    pub filter_status_btn: Option<gtk::Button>,
    pub filter_toggle_btn: Option<gtk::ToggleButton>,
    pub reset_filter_btn: Option<gtk::Button>,
    pub quick_filter_bar: Option<gtk::Box>,
    pub quick_filter_entry: Option<gtk::Entry>,
    pub find_bar_revealer: Option<gtk::Revealer>,
    pub find_entry: Option<gtk::Entry>,
    pub find_count_label: Option<gtk::Label>,
    pub find_case_btn: Option<gtk::ToggleButton>,
    pub find_whole_btn: Option<gtk::ToggleButton>,
    pub find_regex_btn: Option<gtk::ToggleButton>,
    pub zoom_btn: Option<gtk::MenuButton>,
    pub bold_btn: Option<gtk::ToggleButton>,
    pub bold_tint: Option<(Rc<Cell<bool>>, gtk::DrawingArea)>,
    pub italic_btn: Option<gtk::ToggleButton>,
    pub italic_tint: Option<(Rc<Cell<bool>>, gtk::DrawingArea)>,
    pub underline_btn: Option<gtk::ToggleButton>,
    pub underline_tint: Option<(Rc<Cell<bool>>, gtk::DrawingArea)>,
    pub strike_btn: Option<gtk::ToggleButton>,
    pub strike_tint: Option<(Rc<Cell<bool>>, gtk::DrawingArea)>,
    pub wrap_btn: Option<gtk::ToggleButton>,
    pub wrap_tint: Option<(Rc<Cell<bool>>, gtk::DrawingArea)>,
    pub filter_tint: Option<(Rc<Cell<bool>>, gtk::DrawingArea)>,
    pub freeze_btn: Option<gtk::ToggleButton>,
    pub freeze_tint: Option<(Rc<Cell<bool>>, gtk::DrawingArea)>,
    pub align_left_btn: Option<gtk::ToggleButton>,
    pub align_center_btn: Option<gtk::ToggleButton>,
    pub align_right_btn: Option<gtk::ToggleButton>,
    pub font_size_entry: Option<gtk::Entry>,
    pub fg_icon: Option<(Rc<Cell<Option<Rgb>>>, gtk::DrawingArea)>,
    pub bg_icon: Option<(Rc<Cell<Option<Rgb>>>, gtk::DrawingArea)>,
    pub undo_btn: Option<gtk::Button>,
    pub redo_btn: Option<gtk::Button>,
    pub banner_box: Option<gtk::Box>,
    pub banner_label: Option<gtk::Label>,
}

pub struct AppState {
    pub wb: Workbook,
    pub history: History,
    pub view: ViewState,
    /// Per-sheet saved view positions `(scroll_x, scroll_y, active_row, active_col, selection)`
    pub sheet_views: Vec<ViewState>,
    pub view_rows: Vec<usize>,
    pub editing: Option<(usize, usize)>,
    pub syncing_ui: bool,
    pub syncing_scroll: bool,
    pub search_opts: SearchOptions,
    pub search_results: Vec<SearchMatch>,
    pub search_cursor: Option<usize>,
    pub search_error: Option<String>,
    pub widgets: UiWidgets,
    pub find_dialog_refresh: Option<Rc<dyn Fn()>>,
}

impl AppState {
    pub fn new(wb: Workbook) -> Self {
        let view_rows = wb.active().build_view_rows(true);
        let sheet_views = vec![ViewState::default(); wb.sheets.len().max(1)];
        Self {
            wb,
            history: History::new(),
            view: ViewState::default(),
            sheet_views,
            view_rows,
            editing: None,
            syncing_ui: false,
            syncing_scroll: false,
            search_opts: SearchOptions::default(),
            search_results: Vec::new(),
            search_cursor: None,
            search_error: None,
            widgets: UiWidgets::default(),
            find_dialog_refresh: None,
        }
    }

    pub fn refresh_view_rows(&mut self) {
        self.view_rows = self.wb.active().build_view_rows(true);
        // Ensure active row is visible if filtered out; if not, snap to first visible row.
        if !self.view_rows.is_empty() && !self.view_rows.contains(&self.view.active_row) {
            let fallback = self.view_rows.last().copied().unwrap_or(0).min(self.view.active_row);
            let best = self
                .view_rows
                .iter()
                .copied()
                .find(|&r| r >= self.view.active_row)
                .unwrap_or(fallback);
            self.view.active_row = best;
            self.view.selection = RangeAddr::single(CellAddr::new(best, self.view.active_col));
        }
    }

    pub fn refresh_search(&mut self) {
        if self.search_opts.query.is_empty() {
            self.search_results.clear();
            self.search_cursor = None;
            self.search_error = None;
            self.view.search_matches.clear();
            self.view.active_match = None;
            return;
        }
        match crate::search::find_all(&self.wb, &self.search_opts) {
            Ok(results) => {
                self.search_error = None;
                self.search_results = results;
                if self.search_results.is_empty() {
                    self.search_cursor = None;
                } else {
                    let cur = self.search_cursor.unwrap_or(0);
                    self.search_cursor = Some(cur.min(self.search_results.len() - 1));
                }
                self.rebuild_search_highlight_set();
            }
            Err(e) => {
                self.search_error = Some(e);
                self.search_results.clear();
                self.search_cursor = None;
                self.view.search_matches.clear();
                self.view.active_match = None;
            }
        }
    }

    pub fn rebuild_search_highlight_set(&mut self) {
        let active_si = self.wb.active_sheet;
        let mut set = HashSet::new();
        for m in &self.search_results {
            if m.sheet_idx == active_si {
                set.insert((m.row, m.col));
            }
        }
        self.view.search_matches = set;
        self.view.active_match = self
            .search_cursor
            .and_then(|idx| self.search_results.get(idx))
            .filter(|m| m.sheet_idx == active_si)
            .map(|m| (m.row, m.col));
    }

    /// Scroll the viewport just enough so `(row, col)` is comfortably visible!
    pub fn ensure_cell_visible(&mut self, row: usize, col: usize) {
        let Some(canvas) = &self.widgets.canvas else {
            return;
        };
        let w = canvas.width() as f64;
        let h = canvas.height() as f64;
        if w <= 10.0 || h <= 10.0 {
            return;
        }
        let z = self.view.zoom;
        let sheet = self.wb.active();
        let rh_w = render::row_header_width(sheet, z);
        let ch_h = render::col_header_height(z);
        let frozen_rows = if let Some(f) = &sheet.filter {
            sheet.frozen_rows.max(f.header_row + 1)
        } else {
            sheet.frozen_rows
        };
        let frozen_h: f64 = self
            .view_rows
            .iter()
            .take(frozen_rows)
            .map(|&r| sheet.row_height(r) * z)
            .sum();
        let frozen_w: f64 = (0..sheet.frozen_cols).map(|c| sheet.col_width(c) * z).sum();

        let vis_w = (w - rh_w - frozen_w) / z;
        let vis_h = (h - ch_h - frozen_h) / z;

        if col >= sheet.frozen_cols {
            let cx = render::col_offset(sheet, col);
            let cw = sheet.col_width(col);
            let f_unscaled = frozen_w / z;
            let rel_x = cx - f_unscaled;
            if rel_x < self.view.scroll_x {
                self.view.scroll_x = rel_x.max(0.0);
            } else if rel_x + cw > self.view.scroll_x + vis_w {
                self.view.scroll_x = (rel_x + cw - vis_w).max(0.0);
            }
        }
        let is_frozen_row = self.view_rows.iter().take(frozen_rows).any(|&r| r == row);
        if !is_frozen_row
            && let Some(ry) = render::row_offset_in_view(sheet, &self.view_rows, row)
        {
            let rh = sheet.row_height(row);
            let f_unscaled = frozen_h / z;
            let rel_y = ry - f_unscaled;
            if rel_y < self.view.scroll_y {
                self.view.scroll_y = rel_y.max(0.0);
            } else if rel_y + rh > self.view.scroll_y + vis_h {
                self.view.scroll_y = (rel_y + rh - vis_h).max(0.0);
            }
        }
    }
}

pub type SharedState = Rc<RefCell<AppState>>;
