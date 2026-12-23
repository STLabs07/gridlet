pub mod address;
pub mod format;
pub mod history;
pub mod ops;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

pub use address::{CellAddr, RangeAddr};
pub use format::NumberFormat;
use serde::{Deserialize, Serialize};

use crate::filter::FilterState;

pub const MAX_ROWS: usize = 1_048_576;
pub const MAX_COLS: usize = 16_384;
pub const DEFAULT_COL_WIDTH: f64 = 108.0;
pub const DEFAULT_ROW_HEIGHT: f64 = 24.0;
pub const DEFAULT_FONT_SIZE: u16 = 11;
pub const MIN_DISPLAY_ROWS: usize = 100;
pub const MIN_DISPLAY_COLS: usize = 26;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum DateSystem {
    #[default]
    Date1900,
    Date1904,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CellError {
    Div0,
    Ref,
    Value,
    Name,
    Num,
    Na,
    Cycle,
}

impl CellError {
    pub fn as_str(self) -> &'static str {
        match self {
            CellError::Div0 => "#DIV/0!",
            CellError::Ref => "#REF!",
            CellError::Value => "#VALUE!",
            CellError::Name => "#NAME?",
            CellError::Num => "#NUM!",
            CellError::Na => "#N/A",
            CellError::Cycle => "#CYCLE!",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "#DIV/0!" => Some(CellError::Div0),
            "#REF!" => Some(CellError::Ref),
            "#VALUE!" => Some(CellError::Value),
            "#NAME?" => Some(CellError::Name),
            "#NUM!" => Some(CellError::Num),
            "#N/A" => Some(CellError::Na),
            "#CYCLE!" => Some(CellError::Cycle),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum CellValue {
    #[default]
    Empty,
    Text(Box<str>),
    Number(f64),
    Bool(bool),
    Error(CellError),
}

impl CellValue {
    pub fn is_empty(&self) -> bool {
        matches!(self, CellValue::Empty)
    }

    pub fn as_str_if_text(&self) -> Option<&str> {
        match self {
            CellValue::Text(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_number(&self) -> Option<f64> {
        match self {
            CellValue::Number(n) => Some(*n),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum HAlign {
    #[default]
    Auto,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum VAlign {
    Top,
    #[default]
    Middle,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub struct Borders {
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
    pub left: bool,
}

impl Borders {
    pub fn none() -> Self {
        Self::default()
    }
    pub fn all() -> Self {
        Self {
            top: true,
            right: true,
            bottom: true,
            left: true,
        }
    }
    pub fn any(&self) -> bool {
        self.top || self.right || self.bottom || self.left
    }
}

/// ARGB-free RGB color stored as 0xRRGGBB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rgb(pub u32);

impl Rgb {
    pub const fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self(((r as u32) << 16) | ((g as u32) << 8) | (b as u32))
    }

    pub fn r(self) -> u8 {
        ((self.0 >> 16) & 0xff) as u8
    }
    pub fn g(self) -> u8 {
        ((self.0 >> 8) & 0xff) as u8
    }
    pub fn b(self) -> u8 {
        (self.0 & 0xff) as u8
    }

    pub fn to_hex(self) -> String {
        format!("#{:06x}", self.0 & 0x00ff_ffff)
    }

    pub fn to_argb_hex(self) -> String {
        format!("FF{:06X}", self.0 & 0x00ff_ffff)
    }

    pub fn parse_hex(s: &str) -> Option<Self> {
        let hex = s.trim().trim_start_matches('#');
        match hex.len() {
            6 => u32::from_str_radix(hex, 16).ok().map(Rgb),
            8 => u32::from_str_radix(&hex[2..], 16).ok().map(Rgb),
            _ => None,
        }
    }

    pub fn f64_tuple(self) -> (f64, f64, f64) {
        (self.r() as f64 / 255.0, self.g() as f64 / 255.0, self.b() as f64 / 255.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CellStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub font_size: u16, // 0 means default (DEFAULT_FONT_SIZE = 11pt)
    pub fg_color: Option<Rgb>,
    pub bg_color: Option<Rgb>,
    pub h_align: HAlign,
    pub v_align: VAlign,
    pub wrap: bool,
    pub borders: Borders,
    pub num_fmt: NumberFormat,
}

impl Default for CellStyle {
    fn default() -> Self {
        Self {
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
            font_size: DEFAULT_FONT_SIZE,
            fg_color: None,
            bg_color: None,
            h_align: HAlign::Auto,
            v_align: VAlign::Middle,
            wrap: false,
            borders: Borders::none(),
            num_fmt: NumberFormat::General,
        }
    }
}

impl CellStyle {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone)]
pub struct Sheet {
    pub name: String,
    pub rows: Vec<Vec<CellValue>>,
    pub max_col: usize,
    pub formulas: HashMap<(usize, usize), String>,
    pub styles: HashMap<(usize, usize), u32>,
    pub style_table: Vec<CellStyle>,
    style_lookup: HashMap<CellStyle, u32>,
    pub col_widths: HashMap<usize, f64>,
    pub row_heights: HashMap<usize, f64>,
    pub hidden_rows: HashSet<usize>,
    pub hidden_cols: HashSet<usize>,
    pub merges: Vec<RangeAddr>,
    pub frozen_rows: usize,
    pub frozen_cols: usize,
    pub filter: Option<FilterState>,
    pub quick_filter: String,
    pub quick_filter_col: Option<usize>,
    pub visible_rows: Option<Vec<usize>>,
    /// Tracks each row's original index prior to sorting so "Reset filter" restores original order cleanly.
    pub row_origin: Option<Vec<usize>>,
}

impl Sheet {
    pub fn new(name: impl Into<String>) -> Self {
        let mut style_lookup = HashMap::new();
        let default_style = CellStyle::default();
        style_lookup.insert(default_style.clone(), 0);
        Self {
            name: name.into(),
            rows: Vec::new(),
            max_col: 0,
            formulas: HashMap::new(),
            styles: HashMap::new(),
            style_table: vec![default_style],
            style_lookup,
            col_widths: HashMap::new(),
            row_heights: HashMap::new(),
            hidden_rows: HashSet::new(),
            hidden_cols: HashSet::new(),
            merges: Vec::new(),
            frozen_rows: 0,
            frozen_cols: 0,
            filter: None,
            quick_filter: String::new(),
            quick_filter_col: None,
            visible_rows: None,
            row_origin: None,
        }
    }

    /// Number of populated rows (may include trailing empty rows pushed during editing).
    pub fn data_row_count(&self) -> usize {
        self.rows.len()
    }

    /// Number of populated columns across rows, formulas, styles, widths.
    pub fn data_col_count(&self) -> usize {
        self.max_col
    }

    /// Recompute `max_col` accurately after deletions.
    pub fn recompute_max_col(&mut self) {
        let mut mc = 0usize;
        for row in &self.rows {
            if let Some(last) = row.iter().rposition(|v| !v.is_empty()) {
                mc = mc.max(last + 1);
            }
        }
        for &(_, c) in self.formulas.keys() {
            mc = mc.max(c + 1);
        }
        for &(_, c) in self.styles.keys() {
            mc = mc.max(c + 1);
        }
        self.max_col = mc;
    }

    /// Trim completely empty trailing rows (keeps row count accurate for filtering/export).
    pub fn trim_trailing_empty_rows(&mut self) {
        while let Some(last) = self.rows.last() {
            let row_idx = self.rows.len() - 1;
            let has_val = last.iter().any(|v| !v.is_empty());
            let has_formula = self.formulas.keys().any(|&(r, _)| r == row_idx);
            let has_style = self.styles.keys().any(|&(r, _)| r == row_idx);
            if has_val || has_formula || has_style {
                break;
            }
            self.rows.pop();
        }
    }

    /// Actual used bounds `(row_count, col_count)` excluding empty margins.
    pub fn used_bounds(&self) -> (usize, usize) {
        let mut max_r = 0usize;
        let mut max_c = 0usize;
        for (r, row) in self.rows.iter().enumerate() {
            if let Some(last) = row.iter().rposition(|v| !v.is_empty()) {
                max_r = max_r.max(r + 1);
                max_c = max_c.max(last + 1);
            }
        }
        for &(r, c) in self.formulas.keys() {
            max_r = max_r.max(r + 1);
            max_c = max_c.max(c + 1);
        }
        (max_r, max_c)
    }

    pub fn display_row_count(&self) -> usize {
        self.rows.len().max(MIN_DISPLAY_ROWS)
    }

    pub fn display_col_count(&self) -> usize {
        self.max_col.max(MIN_DISPLAY_COLS)
    }

    pub fn col_width(&self, col: usize) -> f64 {
        if self.hidden_cols.contains(&col) {
            return 0.0;
        }
        self.col_widths.get(&col).copied().unwrap_or(DEFAULT_COL_WIDTH)
    }

    pub fn row_height(&self, row: usize) -> f64 {
        if self.hidden_rows.contains(&row) {
            return 0.0;
        }
        self.row_heights.get(&row).copied().unwrap_or(DEFAULT_ROW_HEIGHT)
    }

    pub fn get_value(&self, row: usize, col: usize) -> &CellValue {
        static EMPTY: CellValue = CellValue::Empty;
        self.rows
            .get(row)
            .and_then(|r| r.get(col))
            .unwrap_or(&EMPTY)
    }

    pub fn get_formula(&self, row: usize, col: usize) -> Option<&str> {
        self.formulas.get(&(row, col)).map(|s| s.as_str())
    }

    pub fn intern_style(&mut self, style: CellStyle) -> u32 {
        if let Some(&id) = self.style_lookup.get(&style) {
            return id;
        }
        let id = self.style_table.len() as u32;
        self.style_lookup.insert(style.clone(), id);
        self.style_table.push(style);
        id
    }

    pub fn get_style(&self, row: usize, col: usize) -> &CellStyle {
        let id = self.styles.get(&(row, col)).copied().unwrap_or(0) as usize;
        self.style_table.get(id).unwrap_or(&self.style_table[0])
    }

    pub fn set_style(&mut self, row: usize, col: usize, style: CellStyle) {
        if style.is_default() {
            self.styles.remove(&(row, col));
        } else {
            let id = self.intern_style(style);
            self.styles.insert((row, col), id);
            if col + 1 > self.max_col {
                self.max_col = col + 1;
            }
        }
    }

    pub fn set_style_id(&mut self, row: usize, col: usize, id: u32) {
        if id == 0 {
            self.styles.remove(&(row, col));
        } else if (id as usize) < self.style_table.len() {
            self.styles.insert((row, col), id);
            if col + 1 > self.max_col {
                self.max_col = col + 1;
            }
        }
    }

    pub fn set_value(&mut self, row: usize, col: usize, value: CellValue) {
        if row >= MAX_ROWS || col >= MAX_COLS {
            return;
        }
        if value.is_empty() {
            if let Some(r) = self.rows.get_mut(row) {
                if let Some(cell) = r.get_mut(col) {
                    *cell = CellValue::Empty;
                }
            }
            return;
        }
        if row >= self.rows.len() {
            self.rows.resize_with(row + 1, Vec::new);
        }
        let r = &mut self.rows[row];
        if col >= r.len() {
            r.resize(col + 1, CellValue::Empty);
        }
        r[col] = value;
        if col + 1 > self.max_col {
            self.max_col = col + 1;
        }
    }

    pub fn set_formula(&mut self, row: usize, col: usize, formula: Option<String>) {
        if row >= MAX_ROWS || col >= MAX_COLS {
            return;
        }
        match formula {
            Some(f) if !f.is_empty() => {
                let normalized = if f.starts_with('=') { f } else { format!("={f}") };
                self.formulas.insert((row, col), normalized);
                if row >= self.rows.len() {
                    self.rows.resize_with(row + 1, Vec::new);
                }
                if col + 1 > self.max_col {
                    self.max_col = col + 1;
                }
            }
            _ => {
                self.formulas.remove(&(row, col));
            }
        }
    }

    pub fn display_text(&self, row: usize, col: usize, date_system: DateSystem) -> String {
        let val = self.get_value(row, col);
        let style = self.get_style(row, col);
        format::format_value(val, &style.num_fmt, date_system)
    }

    /// Returns whether a filter (column auto-filter or quick filter) is currently narrowing rows.
    pub fn has_active_filter(&self) -> bool {
        let col_active = self
            .filter
            .as_ref()
            .is_some_and(|f| !f.columns.is_empty());
        let quick_active = !self.quick_filter.trim().is_empty();
        col_active || quick_active
    }

    /// Returns whether rows have been sorted away from their original loaded order.
    pub fn is_sorted(&self) -> bool {
        self.row_origin.is_some()
    }

    /// Returns whether the filter UI icons on the header row are enabled.
    pub fn is_filter_enabled(&self) -> bool {
        self.filter.is_some()
    }

    /// Total visible rows when mapped against the display grid.
    /// If `visible_rows` is `Some(v)`, those are the filtered data rows (including header row if filter active);
    /// otherwise all `0..display_row_count()` rows are visible.
    pub fn is_row_visible(&self, row: usize) -> bool {
        if self.hidden_rows.contains(&row) {
            return false;
        }
        match &self.visible_rows {
            Some(vis) => vis.binary_search(&row).is_ok(),
            None => true,
        }
    }

    /// Number of data rows matching active filters (excluding header row when filter is enabled).
    pub fn filtered_counts(&self) -> (usize, usize) {
        let total = self.used_bounds().0;
        if let Some(f) = &self.filter {
            let data_start = (f.header_row + 1).min(total);
            let total_data = total.saturating_sub(data_start);
            let shown_data = match &self.visible_rows {
                Some(vis) => vis.iter().filter(|&&r| r >= data_start && r < total).count(),
                None => total_data,
            };
            (shown_data, total_data)
        } else if !self.quick_filter.trim().is_empty() {
            let shown = match &self.visible_rows {
                Some(vis) => vis.iter().filter(|&&r| r < total).count(),
                None => total,
            };
            (shown, total)
        } else {
            (total, total)
        }
    }

    /// Returns the merge range containing `(row, col)` if any.
    pub fn find_merge(&self, row: usize, col: usize) -> Option<RangeAddr> {
        let addr = CellAddr::new(row, col);
        self.merges.iter().copied().find(|m| m.contains(addr))
    }

    /// Build a compact list of row indices currently visible (for view mapping, clipboard, search, export).
    /// When `include_blank_tail` is true, appends empty display rows after the data range up to `display_row_count()`.
    pub fn build_view_rows(&self, include_blank_tail: bool) -> Vec<usize> {
        let total_disp = self.display_row_count();
        match &self.visible_rows {
            Some(vis) => {
                if include_blank_tail {
                    vis.iter().copied().filter(|&r| !self.hidden_rows.contains(&r)).collect()
                } else {
                    let used = self.used_bounds().0;
                    vis.iter()
                        .copied()
                        .filter(|&r| r < used && !self.hidden_rows.contains(&r))
                        .collect()
                }
            }
            None => (0..total_disp)
                .filter(|r| !self.hidden_rows.contains(r))
                .collect(),
        }
    }

    /// Rebuild `style_lookup` after cloning or modifying `style_table`.
    pub fn rebuild_style_lookup(&mut self) {
        self.style_lookup.clear();
        for (i, st) in self.style_table.iter().enumerate() {
            self.style_lookup.entry(st.clone()).or_insert(i as u32);
        }
    }
}

#[derive(Debug, Clone)]
pub struct Workbook {
    pub sheets: Vec<Sheet>,
    pub active_sheet: usize,
    pub path: Option<PathBuf>,
    pub title: String,
    pub date_system: DateSystem,
    pub dirty: bool,
    pub csv_delimiter: u8,
}

impl Workbook {
    pub fn new_blank() -> Self {
        Self {
            sheets: vec![Sheet::new("Sheet1")],
            active_sheet: 0,
            path: None,
            title: "Untitled spreadsheet".to_string(),
            date_system: DateSystem::Date1900,
            dirty: false,
            csv_delimiter: b',',
        }
    }

    pub fn active(&self) -> &Sheet {
        &self.sheets[self.active_sheet.min(self.sheets.len() - 1)]
    }

    pub fn active_mut(&mut self) -> &mut Sheet {
        let idx = self.active_sheet.min(self.sheets.len() - 1);
        self.active_sheet = idx;
        &mut self.sheets[idx]
    }

    pub fn sheet_index_by_name(&self, name: &str) -> Option<usize> {
        self.sheets
            .iter()
            .position(|s| s.name.eq_ignore_ascii_case(name))
    }

    pub fn unique_sheet_name(&self, base: &str) -> String {
        if self.sheet_index_by_name(base).is_none() {
            return base.to_string();
        }
        let mut n = 2;
        loop {
            let cand = format!("{base} {n}");
            if self.sheet_index_by_name(&cand).is_none() {
                return cand;
            }
            n += 1;
        }
    }

    /// Set a cell from raw user text, updating style format if inferred, and recalculating formulas.
    pub fn set_cell_input(&mut self, sheet_idx: usize, row: usize, col: usize, raw: &str) {
        let date_sys = self.date_system;
        let (val, formula, inferred_fmt) = format::parse_user_input(raw, date_sys);
        let sheet = &mut self.sheets[sheet_idx];
        sheet.set_formula(row, col, formula);
        if sheet.get_formula(row, col).is_none() {
            sheet.set_value(row, col, val);
        }
        if let Some(fmt) = inferred_fmt {
            let mut st = sheet.get_style(row, col).clone();
            if st.num_fmt == NumberFormat::General || fmt == NumberFormat::Text {
                st.num_fmt = fmt;
                sheet.set_style(row, col, st);
            }
        }
        self.dirty = true;
        crate::formula::recalculate_workbook(self);
    }
}
