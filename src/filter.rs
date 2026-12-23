use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use crate::model::format::{format_value, parse_date_string, parse_numeric_loose};
use crate::model::ops::compare_text_natural;
use crate::model::{CellValue, DateSystem, Rgb, Sheet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnKind {
    Numeric,
    Date,
    Text,
}

impl ColumnKind {
    pub fn sort_labels(self) -> (&'static str, &'static str) {
        match self {
            ColumnKind::Numeric => ("Sort Smallest → Largest", "Sort Largest → Smallest"),
            ColumnKind::Date => ("Sort Oldest → Newest", "Sort Newest → Oldest"),
            ColumnKind::Text => ("Sort A → Z", "Sort Z → A"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ValueSortOrder {
    #[default]
    NaturalAsc,
    NaturalDesc,
    CountDesc,
}

/// Detect whether a column is predominantly numeric, date, or text (samples up to 500 rows).
pub fn detect_column_kind(sheet: &Sheet, col: usize, date_system: DateSystem) -> ColumnKind {
    let used_rows = sheet.used_bounds().0;
    let header_row = sheet.filter.as_ref().map(|f| f.header_row).unwrap_or(0);
    let data_start = (header_row + 1).min(used_rows);
    let limit = used_rows.min(data_start + 500);
    let mut num_cnt = 0usize;
    let mut date_cnt = 0usize;
    let mut text_cnt = 0usize;

    for r in data_start..limit {
        let val = sheet.get_value(r, col);
        if val.is_empty() {
            continue;
        }
        let st = sheet.get_style(r, col);
        if st.num_fmt.is_date_like() && matches!(val, CellValue::Number(_)) {
            date_cnt += 1;
        } else if matches!(val, CellValue::Number(_)) {
            num_cnt += 1;
        } else {
            let disp = format_value(val, &st.num_fmt, date_system);
            if disp.trim().is_empty() {
                continue;
            }
            if parse_date_string(&disp, date_system).is_some() {
                date_cnt += 1;
            } else if parse_numeric_loose(&disp).is_some() {
                num_cnt += 1;
            } else {
                text_cnt += 1;
            }
        }
    }
    let total = num_cnt + date_cnt + text_cnt;
    if total == 0 {
        return ColumnKind::Text;
    }
    if date_cnt * 10 >= total * 6 {
        ColumnKind::Date
    } else if num_cnt * 10 >= total * 6 {
        ColumnKind::Numeric
    } else {
        ColumnKind::Text
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConditionOp {
    Contains,
    NotContains,
    StartsWith,
    EndsWith,
    Equals,
    NotEquals,
    IsEmpty,
    IsNotEmpty,
    GreaterThan,
    GreaterOrEqual,
    LessThan,
    LessOrEqual,
    Between,
    TopN,
    BottomN,
    AboveAverage,
    BelowAverage,
    IsDuplicate,
    IsUnique,
    LengthGreaterThan,
    LengthLessThan,
}

impl ConditionOp {
    pub const ALL: &'static [ConditionOp] = &[
        ConditionOp::Contains,
        ConditionOp::NotContains,
        ConditionOp::StartsWith,
        ConditionOp::EndsWith,
        ConditionOp::Equals,
        ConditionOp::NotEquals,
        ConditionOp::IsEmpty,
        ConditionOp::IsNotEmpty,
        ConditionOp::GreaterThan,
        ConditionOp::GreaterOrEqual,
        ConditionOp::LessThan,
        ConditionOp::LessOrEqual,
        ConditionOp::Between,
        ConditionOp::TopN,
        ConditionOp::BottomN,
        ConditionOp::AboveAverage,
        ConditionOp::BelowAverage,
        ConditionOp::IsDuplicate,
        ConditionOp::IsUnique,
        ConditionOp::LengthGreaterThan,
        ConditionOp::LengthLessThan,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            ConditionOp::Contains => "Text contains",
            ConditionOp::NotContains => "Text does not contain",
            ConditionOp::StartsWith => "Text starts with",
            ConditionOp::EndsWith => "Text ends with",
            ConditionOp::Equals => "Is equal to",
            ConditionOp::NotEquals => "Is not equal to",
            ConditionOp::IsEmpty => "Is empty",
            ConditionOp::IsNotEmpty => "Is not empty",
            ConditionOp::GreaterThan => "Greater than (>)",
            ConditionOp::GreaterOrEqual => "Greater or equal (>=)",
            ConditionOp::LessThan => "Less than (<)",
            ConditionOp::LessOrEqual => "Less or equal (<=)",
            ConditionOp::Between => "Is between",
            ConditionOp::TopN => "Top N largest",
            ConditionOp::BottomN => "Bottom N smallest",
            ConditionOp::AboveAverage => "Above average",
            ConditionOp::BelowAverage => "Below average",
            ConditionOp::IsDuplicate => "Is duplicate value",
            ConditionOp::IsUnique => "Is unique value",
            ConditionOp::LengthGreaterThan => "Text length greater than",
            ConditionOp::LengthLessThan => "Text length less than",
        }
    }

    pub fn arg_count(&self) -> usize {
        match self {
            ConditionOp::IsEmpty
            | ConditionOp::IsNotEmpty
            | ConditionOp::AboveAverage
            | ConditionOp::BelowAverage
            | ConditionOp::IsDuplicate
            | ConditionOp::IsUnique => 0,
            ConditionOp::Between => 2,
            _ => 1,
        }
    }

    pub fn supports_case_sensitive(&self) -> bool {
        matches!(
            self,
            ConditionOp::Contains
                | ConditionOp::NotContains
                | ConditionOp::StartsWith
                | ConditionOp::EndsWith
                | ConditionOp::Equals
                | ConditionOp::NotEquals
        )
    }

    pub fn needs_col_stats(&self) -> bool {
        matches!(
            self,
            ConditionOp::TopN
                | ConditionOp::BottomN
                | ConditionOp::AboveAverage
                | ConditionOp::BelowAverage
                | ConditionOp::IsDuplicate
                | ConditionOp::IsUnique
        )
    }
}

/// Precomputed per-column aggregate statistics for fast `TopN`, `BottomN`, `Above/BelowAverage`, `Duplicate/Unique`.
#[derive(Debug, Clone, Default)]
pub struct ColumnFilterCtx {
    pub avg: Option<f64>,
    pub top_threshold: Option<f64>,
    pub bottom_threshold: Option<f64>,
    pub dup_counts: Option<HashMap<String, usize>>,
}

impl ColumnFilterCtx {
    pub fn compute(sheet: &Sheet, col: usize, cond: &FilterCondition, date_system: DateSystem) -> Self {
        let mut ctx = Self::default();
        if !cond.op.needs_col_stats() {
            return ctx;
        }
        let used_rows = sheet.used_bounds().0;
        let header_row = sheet.filter.as_ref().map(|f| f.header_row).unwrap_or(0);
        let data_start = (header_row + 1).min(used_rows);

        match cond.op {
            ConditionOp::IsDuplicate | ConditionOp::IsUnique => {
                let mut counts: HashMap<String, usize> = HashMap::new();
                for r in data_start..used_rows {
                    let v = sheet.get_value(r, col);
                    let st = sheet.get_style(r, col);
                    let disp = format_value(v, &st.num_fmt, date_system);
                    let k = if cond.case_sensitive {
                        value_key(v, &disp)
                    } else {
                        value_key(v, &disp).to_lowercase()
                    };
                    if !k.is_empty() {
                        *counts.entry(k).or_insert(0) += 1;
                    }
                }
                ctx.dup_counts = Some(counts);
            }
            ConditionOp::AboveAverage | ConditionOp::BelowAverage | ConditionOp::TopN | ConditionOp::BottomN => {
                let mut nums = Vec::new();
                for r in data_start..used_rows {
                    let v = sheet.get_value(r, col);
                    if v.is_empty() {
                        continue;
                    }
                    let st = sheet.get_style(r, col);
                    let disp = format_value(v, &st.num_fmt, date_system);
                    if let Some(n) = value_as_comparable_num(v, &disp, date_system)
                        && n.is_finite()
                    {
                        nums.push(n);
                    }
                }
                if !nums.is_empty() {
                    let sum: f64 = nums.iter().sum();
                    ctx.avg = Some(sum / nums.len() as f64);
                    let n_req = cond.value1.trim().parse::<usize>().unwrap_or(10).max(1);
                    nums.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
                    if cond.op == ConditionOp::TopN {
                        let idx = nums.len().saturating_sub(n_req);
                        ctx.top_threshold = Some(nums[idx]);
                    } else if cond.op == ConditionOp::BottomN {
                        let idx = (n_req - 1).min(nums.len() - 1);
                        ctx.bottom_threshold = Some(nums[idx]);
                    }
                }
            }
            _ => {}
        }
        ctx
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterCondition {
    pub op: ConditionOp,
    pub value1: String,
    pub value2: String,
    pub case_sensitive: bool,
}

impl FilterCondition {
    pub fn matches(&self, val: &CellValue, display: &str, date_system: DateSystem) -> bool {
        self.matches_with_ctx(val, display, date_system, None)
    }

    pub fn matches_with_ctx(
        &self,
        val: &CellValue,
        display: &str,
        date_system: DateSystem,
        ctx: Option<&ColumnFilterCtx>,
    ) -> bool {
        let is_blank = val.is_empty() || display.trim().is_empty();
        match self.op {
            ConditionOp::IsEmpty => return is_blank,
            ConditionOp::IsNotEmpty => return !is_blank,
            _ => {}
        }

        let norm = |s: &str| {
            if self.case_sensitive {
                s.to_string()
            } else {
                s.to_lowercase()
            }
        };

        match self.op {
            ConditionOp::Contains => {
                if self.value1.is_empty() {
                    return true;
                }
                norm(display).contains(&norm(&self.value1))
            }
            ConditionOp::NotContains => {
                if self.value1.is_empty() {
                    return true;
                }
                !norm(display).contains(&norm(&self.value1))
            }
            ConditionOp::StartsWith => norm(display).starts_with(&norm(&self.value1)),
            ConditionOp::EndsWith => norm(display).ends_with(&norm(&self.value1)),
            ConditionOp::Equals => {
                if let (Some(a), Some(b)) = (
                    value_as_comparable_num(val, display, date_system),
                    parse_target_num(&self.value1, date_system),
                ) {
                    (a - b).abs() <= 1e-9 * b.abs().max(1.0)
                } else {
                    norm(display.trim()) == norm(self.value1.trim())
                }
            }
            ConditionOp::NotEquals => {
                if let (Some(a), Some(b)) = (
                    value_as_comparable_num(val, display, date_system),
                    parse_target_num(&self.value1, date_system),
                ) {
                    (a - b).abs() > 1e-9 * b.abs().max(1.0)
                } else {
                    norm(display.trim()) != norm(self.value1.trim())
                }
            }
            ConditionOp::GreaterThan => {
                let Some(a) = value_as_comparable_num(val, display, date_system) else {
                    return false;
                };
                let Some(b) = parse_target_num(&self.value1, date_system) else {
                    return false;
                };
                a > b
            }
            ConditionOp::GreaterOrEqual => {
                let Some(a) = value_as_comparable_num(val, display, date_system) else {
                    return false;
                };
                let Some(b) = parse_target_num(&self.value1, date_system) else {
                    return false;
                };
                a >= b - 1e-9 * b.abs().max(1.0)
            }
            ConditionOp::LessThan => {
                let Some(a) = value_as_comparable_num(val, display, date_system) else {
                    return false;
                };
                let Some(b) = parse_target_num(&self.value1, date_system) else {
                    return false;
                };
                a < b
            }
            ConditionOp::LessOrEqual => {
                let Some(a) = value_as_comparable_num(val, display, date_system) else {
                    return false;
                };
                let Some(b) = parse_target_num(&self.value1, date_system) else {
                    return false;
                };
                a <= b + 1e-9 * b.abs().max(1.0)
            }
            ConditionOp::Between => {
                let Some(a) = value_as_comparable_num(val, display, date_system) else {
                    return false;
                };
                let Some(lo_raw) = parse_target_num(&self.value1, date_system) else {
                    return false;
                };
                let Some(hi_raw) = parse_target_num(&self.value2, date_system) else {
                    return false;
                };
                let (lo, hi) = if lo_raw <= hi_raw {
                    (lo_raw, hi_raw)
                } else {
                    (hi_raw, lo_raw)
                };
                let eps = 1e-9 * hi.abs().max(lo.abs()).max(1.0);
                a >= lo - eps && a <= hi + eps
            }
            ConditionOp::TopN => {
                let Some(thresh) = ctx.and_then(|c| c.top_threshold) else {
                    return false;
                };
                let Some(a) = value_as_comparable_num(val, display, date_system) else {
                    return false;
                };
                a >= thresh - 1e-9 * thresh.abs().max(1.0)
            }
            ConditionOp::BottomN => {
                let Some(thresh) = ctx.and_then(|c| c.bottom_threshold) else {
                    return false;
                };
                let Some(a) = value_as_comparable_num(val, display, date_system) else {
                    return false;
                };
                a <= thresh + 1e-9 * thresh.abs().max(1.0)
            }
            ConditionOp::AboveAverage => {
                let Some(avg) = ctx.and_then(|c| c.avg) else {
                    return false;
                };
                let Some(a) = value_as_comparable_num(val, display, date_system) else {
                    return false;
                };
                a > avg
            }
            ConditionOp::BelowAverage => {
                let Some(avg) = ctx.and_then(|c| c.avg) else {
                    return false;
                };
                let Some(a) = value_as_comparable_num(val, display, date_system) else {
                    return false;
                };
                a < avg
            }
            ConditionOp::IsDuplicate => {
                if is_blank {
                    return false;
                }
                let k = if self.case_sensitive {
                    value_key(val, display)
                } else {
                    value_key(val, display).to_lowercase()
                };
                ctx.and_then(|c| c.dup_counts.as_ref())
                    .and_then(|m| m.get(&k))
                    .is_some_and(|&cnt| cnt > 1)
            }
            ConditionOp::IsUnique => {
                if is_blank {
                    return false;
                }
                let k = if self.case_sensitive {
                    value_key(val, display)
                } else {
                    value_key(val, display).to_lowercase()
                };
                ctx.and_then(|c| c.dup_counts.as_ref())
                    .and_then(|m| m.get(&k))
                    .is_some_and(|&cnt| cnt == 1)
            }
            ConditionOp::LengthGreaterThan => {
                let Ok(n) = self.value1.trim().parse::<usize>() else {
                    return false;
                };
                display.chars().count() > n
            }
            ConditionOp::LengthLessThan => {
                let Ok(n) = self.value1.trim().parse::<usize>() else {
                    return false;
                };
                display.chars().count() < n
            }
            ConditionOp::IsEmpty | ConditionOp::IsNotEmpty => unreachable!(),
        }
    }
}

fn value_as_comparable_num(val: &CellValue, display: &str, date_system: DateSystem) -> Option<f64> {
    if let CellValue::Number(n) = val {
        return Some(*n);
    }
    if let Some((serial, _)) = parse_date_string(display, date_system) {
        return Some(serial);
    }
    parse_numeric_loose(display)
}

fn parse_target_num(s: &str, date_system: DateSystem) -> Option<f64> {
    if let Some((serial, _)) = parse_date_string(s, date_system) {
        return Some(serial);
    }
    parse_numeric_loose(s)
}

#[derive(Debug, Clone, Default)]
pub struct ColumnFilter {
    /// `None` = all distinct values allowed. `Some(set)` = only keys in `set` pass ("" represents blanks).
    pub selected_values: Option<HashSet<String>>,
    /// Optional condition rule ANDed with `selected_values`.
    pub condition: Option<FilterCondition>,
    /// Optional cell fill-color filter (`None` inside set = no fill color / white).
    pub selected_colors: Option<HashSet<Option<Rgb>>>,
}

impl ColumnFilter {
    pub fn is_active(&self) -> bool {
        self.selected_values.is_some()
            || self.condition.is_some()
            || self.selected_colors.is_some()
    }

    pub fn matches_full(
        &self,
        val: &CellValue,
        display: &str,
        bg_color: Option<Rgb>,
        date_system: DateSystem,
        ctx: Option<&ColumnFilterCtx>,
    ) -> bool {
        if let Some(allowed) = &self.selected_values {
            let key = value_key(val, display);
            if !allowed.contains(&key) {
                return false;
            }
        }
        if let Some(colors) = &self.selected_colors {
            if !colors.contains(&bg_color) {
                return false;
            }
        }
        if let Some(cond) = &self.condition {
            if !cond.matches_with_ctx(val, display, date_system, ctx) {
                return false;
            }
        }
        true
    }
}

/// Normalize a cell's display text to its filter value key (empty/whitespace-only -> "").
pub fn value_key(val: &CellValue, display: &str) -> String {
    if val.is_empty() || display.trim().is_empty() {
        String::new()
    } else {
        display.to_string()
    }
}

#[derive(Debug, Clone)]
pub struct FilterState {
    pub header_row: usize,
    pub columns: HashMap<usize, ColumnFilter>,
}

impl FilterState {
    pub fn new(header_row: usize) -> Self {
        Self {
            header_row,
            columns: HashMap::new(),
        }
    }

    pub fn set_column_filter(&mut self, col: usize, cf: ColumnFilter) {
        if cf.is_active() {
            self.columns.insert(col, cf);
        } else {
            self.columns.remove(&col);
        }
    }

    pub fn clear_column(&mut self, col: usize) {
        self.columns.remove(&col);
    }

    pub fn clear_all(&mut self) {
        self.columns.clear();
    }

    pub fn is_col_filtered(&self, col: usize) -> bool {
        self.columns.get(&col).is_some_and(ColumnFilter::is_active)
    }

    pub fn active_count(&self) -> usize {
        self.columns.values().filter(|c| c.is_active()).count()
    }
}

/// Detect the header row index (first non-empty row, falling back to 0).
pub fn detect_header_row(sheet: &Sheet) -> usize {
    for (r, row) in sheet.rows.iter().enumerate() {
        if row.iter().any(|v| !v.is_empty()) {
            return r;
        }
    }
    0
}

/// Toggle auto-filter on/off for a sheet.
pub fn toggle_filter(sheet: &mut Sheet, header_hint: Option<usize>, date_system: DateSystem) -> bool {
    if sheet.filter.is_some() {
        sheet.filter = None;
        recompute_visible_rows(sheet, date_system);
        false
    } else {
        let header_row = header_hint.unwrap_or_else(|| detect_header_row(sheet));
        sheet.filter = Some(FilterState::new(header_row));
        recompute_visible_rows(sheet, date_system);
        true
    }
}

/// Split a global quick-filter string into lowercase tokens (supporting `"quoted phrases"`).
pub fn tokenize_quick_filter(query: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in query.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
            }
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current).to_lowercase());
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current.to_lowercase());
    }
    tokens
}

/// Recompute `sheet.visible_rows` cache from column filters and global quick filter.
/// Keeps header rows `0..=header_row` always visible when column filtering is enabled.
pub fn recompute_visible_rows(sheet: &mut Sheet, date_system: DateSystem) {
    let has_col_filters = sheet
        .filter
        .as_ref()
        .is_some_and(|f| f.columns.values().any(ColumnFilter::is_active));
    let quick_tokens = tokenize_quick_filter(&sheet.quick_filter);
    let has_quick = !quick_tokens.is_empty();

    if !has_col_filters && !has_quick {
        sheet.visible_rows = None;
        return;
    }

    let used_rows = sheet.used_bounds().0;
    let max_col = sheet.max_col;
    let header_row = sheet.filter.as_ref().map(|f| f.header_row);
    let quick_col = sheet.quick_filter_col;

    // Precompute aggregate contexts (TopN, BottomN, Average, Duplicates) once per column!
    let active_cols: Vec<(usize, &ColumnFilter, Option<ColumnFilterCtx>)> = sheet
        .filter
        .as_ref()
        .map(|f| {
            f.columns
                .iter()
                .filter(|&(_, cf)| cf.is_active())
                .map(|(&c, cf)| {
                    let ctx = cf
                        .condition
                        .as_ref()
                        .filter(|cond| cond.op.needs_col_stats())
                        .map(|cond| ColumnFilterCtx::compute(sheet, c, cond, date_system));
                    (c, cf, ctx)
                })
                .collect()
        })
        .unwrap_or_default();

    let mut visible = Vec::with_capacity(used_rows);

    for r in 0..used_rows {
        if let Some(hr) = header_row
            && r <= hr
        {
            visible.push(r);
            continue;
        }
        let mut ok = true;
        for (c, cf, ctx) in &active_cols {
            let val = sheet.get_value(r, *c);
            let style = sheet.get_style(r, *c);
            let disp = format_value(val, &style.num_fmt, date_system);
            if !cf.matches_full(val, &disp, style.bg_color, date_system, ctx.as_ref()) {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        if has_quick
            && !row_matches_quick_tokens(sheet, r, max_col, quick_col, &quick_tokens, date_system)
        {
            continue;
        }
        visible.push(r);
    }

    sheet.visible_rows = Some(visible);
}

fn row_matches_quick_tokens(
    sheet: &Sheet,
    row: usize,
    max_col: usize,
    quick_col: Option<usize>,
    tokens: &[String],
    date_system: DateSystem,
) -> bool {
    let mut matched = vec![false; tokens.len()];
    let mut remaining = tokens.len();

    let c_start = quick_col.unwrap_or(0);
    let c_end = quick_col.map(|c| c + 1).unwrap_or(max_col);
    for c in c_start..c_end {
        let val = sheet.get_value(row, c);
        if val.is_empty() {
            continue;
        }
        let style = sheet.get_style(row, c);
        let disp_lower = format_value(val, &style.num_fmt, date_system).to_lowercase();
        for (i, tok) in tokens.iter().enumerate() {
            if !matched[i] && disp_lower.contains(tok.as_str()) {
                matched[i] = true;
                remaining -= 1;
                if remaining == 0 {
                    return true;
                }
            }
        }
    }
    remaining == 0
}

#[derive(Debug, Clone)]
pub struct ValueCount {
    pub key: String,
    pub display: String,
    pub count: usize,
    pub is_blank: bool,
    pub selected: bool,
    pub sort_num: Option<f64>,
}

/// Sort a `ValueCount` slice cleanly by natural ascending, natural descending, or frequency descending (blanks always last).
pub fn sort_value_counts(items: &mut [ValueCount], order: ValueSortOrder) {
    items.sort_by(|a, b| match (a.is_blank, b.is_blank) {
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (true, true) => Ordering::Equal,
        (false, false) => match order {
            ValueSortOrder::CountDesc => b
                .count
                .cmp(&a.count)
                .then_with(|| compare_val_asc(a, b)),
            ValueSortOrder::NaturalAsc => compare_val_asc(a, b),
            ValueSortOrder::NaturalDesc => compare_val_asc(b, a),
        },
    });
}

fn compare_val_asc(a: &ValueCount, b: &ValueCount) -> Ordering {
    match (a.sort_num, b.sort_num) {
        (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => compare_text_natural(&a.display, &b.display),
    }
}

/// Collect distinct cell fill colors present in `col` (only returns non-empty list if at least one colored cell exists).
pub fn collect_column_colors(sheet: &Sheet, col: usize) -> Vec<(Option<Rgb>, usize)> {
    let used_rows = sheet.used_bounds().0;
    let header_row = sheet.filter.as_ref().map(|f| f.header_row).unwrap_or(0);
    let data_start = (header_row + 1).min(used_rows);

    let mut counts: HashMap<Option<Rgb>, usize> = HashMap::new();
    let mut has_any_color = false;
    for r in data_start..used_rows {
        let bg = sheet.get_style(r, col).bg_color;
        if bg.is_some() {
            has_any_color = true;
        }
        *counts.entry(bg).or_insert(0) += 1;
    }
    if !has_any_color {
        return Vec::new();
    }
    let mut list: Vec<(Option<Rgb>, usize)> = counts.into_iter().collect();
    list.sort_by(|a, b| match (a.0.is_some(), b.0.is_some()) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => b.1.cmp(&a.1),
    });
    list
}

/// Collect distinct values and cascading counts for `col`'s filter dropdown.
/// Evaluates rows that pass all *other* active column filters AND the global quick filter,
/// matching Excel & Google Sheets behavior so combinations never hide valid options!
pub fn collect_column_values(sheet: &Sheet, col: usize, date_system: DateSystem) -> Vec<ValueCount> {
    let used_rows = sheet.used_bounds().0;
    let header_row = sheet.filter.as_ref().map(|f| f.header_row).unwrap_or(0);
    let data_start = (header_row + 1).min(used_rows);

    let other_filters: Vec<(usize, &ColumnFilter, Option<ColumnFilterCtx>)> = sheet
        .filter
        .as_ref()
        .map(|f| {
            f.columns
                .iter()
                .filter(|&(&c, cf)| c != col && cf.is_active())
                .map(|(&c, cf)| {
                    let ctx = cf
                        .condition
                        .as_ref()
                        .filter(|cond| cond.op.needs_col_stats())
                        .map(|cond| ColumnFilterCtx::compute(sheet, c, cond, date_system));
                    (c, cf, ctx)
                })
                .collect()
        })
        .unwrap_or_default();

    let cur_selected = sheet
        .filter
        .as_ref()
        .and_then(|f| f.columns.get(&col))
        .and_then(|cf| cf.selected_values.as_ref());

    let quick_tokens = tokenize_quick_filter(&sheet.quick_filter);
    let has_quick = !quick_tokens.is_empty();
    let max_col = sheet.max_col;
    let quick_col = sheet.quick_filter_col;

    let mut counts: HashMap<String, (usize, Option<f64>)> = HashMap::new();
    for r in data_start..used_rows {
        let mut ok = true;
        for (oc, ocf, octx) in &other_filters {
            let ov = sheet.get_value(r, *oc);
            let os = sheet.get_style(r, *oc);
            let od = format_value(ov, &os.num_fmt, date_system);
            if !ocf.matches_full(ov, &od, os.bg_color, date_system, octx.as_ref()) {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        if has_quick
            && !row_matches_quick_tokens(sheet, r, max_col, quick_col, &quick_tokens, date_system)
        {
            continue;
        }

        let val = sheet.get_value(r, col);
        let style = sheet.get_style(r, col);
        let disp = format_value(val, &style.num_fmt, date_system);
        let key = value_key(val, &disp);
        let num_hint = val.as_number().or_else(|| {
            if key.is_empty() {
                None
            } else {
                parse_target_num(&disp, date_system)
            }
        });
        let entry = counts.entry(key).or_insert((0, num_hint));
        entry.0 += 1;
        if entry.1.is_none() {
            entry.1 = num_hint;
        }
    }

    let mut items: Vec<ValueCount> = counts
        .into_iter()
        .map(|(key, (count, sort_num))| {
            let is_blank = key.is_empty();
            let display = if is_blank {
                "(Blanks)".to_string()
            } else {
                key.clone()
            };
            let selected = cur_selected.map_or(true, |set| set.contains(&key));
            ValueCount {
                key,
                display,
                count,
                is_blank,
                selected,
                sort_num,
            }
        })
        .collect();

    sort_value_counts(&mut items, ValueSortOrder::NaturalAsc);
    items
}

/// One-click filter: enable filter if off, then restrict `col` to ONLY the given cell value!
pub fn filter_by_cell_value(
    sheet: &mut Sheet,
    header_row: usize,
    col: usize,
    val: &CellValue,
    display: &str,
    date_system: DateSystem,
) {
    let f = sheet
        .filter
        .get_or_insert_with(|| FilterState::new(header_row));
    let mut set = HashSet::new();
    set.insert(value_key(val, display));
    f.set_column_filter(
        col,
        ColumnFilter {
            selected_values: Some(set),
            condition: None,
            selected_colors: None,
        },
    );
    recompute_visible_rows(sheet, date_system);
}

/// One-click filter by cell fill color!
pub fn filter_by_cell_color(
    sheet: &mut Sheet,
    header_row: usize,
    col: usize,
    color: Option<Rgb>,
    date_system: DateSystem,
) {
    let f = sheet
        .filter
        .get_or_insert_with(|| FilterState::new(header_row));
    let mut set = HashSet::new();
    set.insert(color);
    f.set_column_filter(
        col,
        ColumnFilter {
            selected_values: None,
            condition: None,
            selected_colors: Some(set),
        },
    );
    recompute_visible_rows(sheet, date_system);
}
