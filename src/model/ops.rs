use std::cmp::Ordering;
use std::collections::HashMap;

use super::address::{CellAddr, RangeAddr, col_to_letters, letters_to_col};
use super::format::{self, NumberFormat};
use super::{CellValue, DateSystem, Sheet, Workbook};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Ascending,
    Descending,
}

#[derive(Debug, Clone, Default)]
pub struct QuickStats {
    pub cell_count: usize,
    pub non_empty_count: usize,
    pub numeric_count: usize,
    pub sum: f64,
    pub avg: f64,
    pub min: f64,
    pub max: f64,
}

/// Compare two cell values naturally for sorting (numbers numerically, text case-insensitively with natural digit hints).
/// Empty cells ALWAYS compare as Greater (so they sink to the bottom regardless of ascending/descending!).
pub fn compare_cells_for_sort(
    a_val: &CellValue,
    a_disp: &str,
    b_val: &CellValue,
    b_disp: &str,
    order: SortOrder,
) -> Ordering {
    let a_empty = a_val.is_empty() || a_disp.trim().is_empty();
    let b_empty = b_val.is_empty() || b_disp.trim().is_empty();
    match (a_empty, b_empty) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }

    let a_num = a_val
        .as_number()
        .or_else(|| format::parse_numeric_loose(a_disp));
    let b_num = b_val
        .as_number()
        .or_else(|| format::parse_numeric_loose(b_disp));

    let base = match (a_num, b_num) {
        (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => compare_text_natural(a_disp, b_disp),
    };

    match order {
        SortOrder::Ascending => base,
        SortOrder::Descending => base.reverse(),
    }
}

/// Case-insensitive natural text comparison (`"Item 2" < "Item 10"`).
pub fn compare_text_natural(a: &str, b: &str) -> Ordering {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let mut ai = 0;
    let mut bi = 0;
    while ai < ab.len() && bi < bb.len() {
        if ab[ai].is_ascii_digit() && bb[bi].is_ascii_digit() {
            let a_start = ai;
            while ai < ab.len() && ab[ai].is_ascii_digit() {
                ai += 1;
            }
            let b_start = bi;
            while bi < bb.len() && bb[bi].is_ascii_digit() {
                bi += 1;
            }
            let a_trim = trim_leading_zeros(&ab[a_start..ai]);
            let b_trim = trim_leading_zeros(&bb[b_start..bi]);
            match a_trim.len().cmp(&b_trim.len()) {
                Ordering::Equal => match a_trim.cmp(b_trim) {
                    Ordering::Equal => {
                        // Prefer shorter zero prefix deterministically
                        match (ai - a_start).cmp(&(bi - b_start)) {
                            Ordering::Equal => continue,
                            other => return other,
                        }
                    }
                    other => return other,
                },
                other => return other,
            }
        }
        let ac = a[ai..].chars().next().unwrap();
        let bc = b[bi..].chars().next().unwrap();
        ai += ac.len_utf8();
        bi += bc.len_utf8();
        let al = ac.to_lowercase();
        let bl = bc.to_lowercase();
        let cmp = al.cmp(bl);
        if cmp != Ordering::Equal {
            return cmp;
        }
    }
    ab.len().cmp(&bb.len())
}

fn trim_leading_zeros(digits: &[u8]) -> &[u8] {
    let first_nz = digits.iter().position(|&b| b != b'0').unwrap_or(digits.len());
    if first_nz == digits.len() { b"0" } else { &digits[first_nz..] }
}

/// Sort data rows by `col`. Respects active filter header row (keeps rows `<= header_row` fixed).
/// If `visible_only` is true and a filter is active, only visible data rows participate and exchange slots
/// while hidden/filtered-out rows remain untouched in their original slots!
pub fn sort_sheet_by_col(
    sheet: &mut Sheet,
    col: usize,
    order: SortOrder,
    date_system: DateSystem,
    has_header: bool,
) {
    let used_rows = sheet.used_bounds().0;
    let start_row = if let Some(f) = &sheet.filter {
        f.header_row + 1
    } else if has_header && used_rows > 1 {
        1
    } else {
        0
    };
    if used_rows <= start_row + 1 {
        return;
    }

    // Determine target row indices to permute.
    let target_rows: Vec<usize> = match &sheet.visible_rows {
        Some(vis) => vis
            .iter()
            .copied()
            .filter(|&r| r >= start_row && r < used_rows && !sheet.hidden_rows.contains(&r))
            .collect(),
        None => (start_row..used_rows)
            .filter(|r| !sheet.hidden_rows.contains(r))
            .collect(),
    };
    if target_rows.len() < 2 {
        return;
    }

    // Precompute sort keys once (fast O(n log n)).
    let mut keys: Vec<(usize, CellValue, String)> = target_rows
        .iter()
        .map(|&r| {
            let v = sheet.get_value(r, col).clone();
            let d = sheet.display_text(r, col, date_system);
            (r, v, d)
        })
        .collect();

    // Stable sort preserves relative order of ties!
    keys.sort_by(|a, b| compare_cells_for_sort(&a.1, &a.2, &b.1, &b.2, order));

    // Track original row order prior to first sort so Reset Filter restores exact original order!
    if sheet.row_origin.is_none() {
        sheet.row_origin = Some((0..sheet.rows.len()).collect());
    }
    if let Some(orig) = sheet.row_origin.as_mut()
        && orig.len() < sheet.rows.len()
    {
        for i in orig.len()..sheet.rows.len() {
            orig.push(i);
        }
    }

    // Extract rows, formulas, styles, row heights, and origin indices for target_rows.
    let mut row_vals: HashMap<usize, Vec<CellValue>> = HashMap::with_capacity(target_rows.len());
    let mut row_origins: HashMap<usize, usize> = HashMap::with_capacity(target_rows.len());
    let mut row_formulas: HashMap<usize, Vec<(usize, String)>> = HashMap::new();
    let mut row_styles: HashMap<usize, Vec<(usize, u32)>> = HashMap::new();
    let mut row_heights: HashMap<usize, f64> = HashMap::new();

    for &r in &target_rows {
        let rv = sheet.rows.get(r).cloned().unwrap_or_default();
        row_vals.insert(r, rv);
        let oid = sheet
            .row_origin
            .as_ref()
            .and_then(|o| o.get(r).copied())
            .unwrap_or(r);
        row_origins.insert(r, oid);
        if let Some(&h) = sheet.row_heights.get(&r) {
            row_heights.insert(r, h);
        }
    }
    let old_formulas: Vec<((usize, usize), String)> = sheet.formulas.drain().collect();
    for ((r, c), f) in old_formulas {
        if row_vals.contains_key(&r) {
            row_formulas.entry(r).or_default().push((c, f));
        } else {
            sheet.formulas.insert((r, c), f);
        }
    }
    let old_styles: Vec<((usize, usize), u32)> = sheet.styles.drain().collect();
    for ((r, c), s) in old_styles {
        if row_vals.contains_key(&r) {
            row_styles.entry(r).or_default().push((c, s));
        } else {
            sheet.styles.insert((r, c), s);
        }
    }
    for &r in &target_rows {
        sheet.row_heights.remove(&r);
    }

    // Write sorted rows back into `target_rows` slots.
    for (slot_idx, (src_row, _, _)) in keys.into_iter().enumerate() {
        let dst_row = target_rows[slot_idx];
        if dst_row >= sheet.rows.len() {
            sheet.rows.resize_with(dst_row + 1, Vec::new);
        }
        sheet.rows[dst_row] = row_vals.remove(&src_row).unwrap_or_default();
        if let Some(orig) = sheet.row_origin.as_mut() {
            if dst_row >= orig.len() {
                let start = orig.len();
                for i in start..=dst_row {
                    orig.push(i);
                }
            }
            orig[dst_row] = row_origins.remove(&src_row).unwrap_or(src_row);
        }
        let d_row = dst_row as isize - src_row as isize;
        if let Some(fs) = row_formulas.remove(&src_row) {
            for (c, f) in fs {
                let shifted = if d_row != 0 {
                    shift_formula_refs(&f, d_row, 0)
                } else {
                    f
                };
                sheet.formulas.insert((dst_row, c), shifted);
            }
        }
        if let Some(ss) = row_styles.remove(&src_row) {
            for (c, s) in ss {
                sheet.styles.insert((dst_row, c), s);
            }
        }
        if let Some(h) = row_heights.remove(&src_row) {
            sheet.row_heights.insert(dst_row, h);
        }
    }

    crate::filter::recompute_visible_rows(sheet, date_system);
}

/// Reset ALL column filters, quick filter, AND restore original pre-sort row order (preserving any cell edits!).
pub fn reset_filters_and_order(sheet: &mut Sheet, date_system: DateSystem) -> bool {
    let mut changed = false;
    if let Some(f) = &mut sheet.filter
        && !f.columns.is_empty()
    {
        f.clear_all();
        changed = true;
    }
    if !sheet.quick_filter.is_empty() {
        sheet.quick_filter.clear();
        changed = true;
    }
    if let Some(orig) = sheet.row_origin.take() {
        // Permute rows back to their exact original indices (stable for any extra inserted rows).
        let n = sheet.rows.len();
        let mut perm: Vec<(usize, usize)> = (0..n)
            .map(|r| (orig.get(r).copied().unwrap_or(r), r))
            .collect();
        perm.sort_by_key(|&(origin_id, cur_r)| (origin_id, cur_r));

        let mut new_rows = Vec::with_capacity(n);
        let mut old_to_new: HashMap<usize, usize> = HashMap::with_capacity(n);
        let mut old_rows = std::mem::take(&mut sheet.rows);
        for (new_r, (_, old_r)) in perm.into_iter().enumerate() {
            old_to_new.insert(old_r, new_r);
            new_rows.push(std::mem::take(&mut old_rows[old_r]));
        }
        sheet.rows = new_rows;

        let old_f = std::mem::take(&mut sheet.formulas);
        for ((r, c), f) in old_f {
            let nr = old_to_new.get(&r).copied().unwrap_or(r);
            let d_row = nr as isize - r as isize;
            let shifted = if d_row != 0 { shift_formula_refs(&f, d_row, 0) } else { f };
            sheet.formulas.insert((nr, c), shifted);
        }
        let old_s = std::mem::take(&mut sheet.styles);
        for ((r, c), s) in old_s {
            let nr = old_to_new.get(&r).copied().unwrap_or(r);
            sheet.styles.insert((nr, c), s);
        }
        let old_h = std::mem::take(&mut sheet.row_heights);
        for (r, h) in old_h {
            let nr = old_to_new.get(&r).copied().unwrap_or(r);
            sheet.row_heights.insert(nr, h);
        }
        changed = true;
    }
    crate::filter::recompute_visible_rows(sheet, date_system);
    changed
}

pub fn insert_row(sheet: &mut Sheet, at: usize) {
    if at <= sheet.rows.len() {
        sheet.rows.insert(at, Vec::new());
    }
    if let Some(orig) = sheet.row_origin.as_mut() {
        for v in orig.iter_mut() {
            if *v >= at {
                *v += 1;
            }
        }
        if at <= orig.len() {
            orig.insert(at, at);
        }
    }
    let old_f = std::mem::take(&mut sheet.formulas);
    for ((r, c), f) in old_f {
        let nr = if r >= at { r + 1 } else { r };
        sheet.formulas.insert((nr, c), f);
    }
    let old_s = std::mem::take(&mut sheet.styles);
    for ((r, c), s) in old_s {
        let nr = if r >= at { r + 1 } else { r };
        sheet.styles.insert((nr, c), s);
    }
    let old_h = std::mem::take(&mut sheet.row_heights);
    for (r, h) in old_h {
        let nr = if r >= at { r + 1 } else { r };
        sheet.row_heights.insert(nr, h);
    }
    let old_hid = std::mem::take(&mut sheet.hidden_rows);
    for r in old_hid {
        sheet.hidden_rows.insert(if r >= at { r + 1 } else { r });
    }
    for m in &mut sheet.merges {
        if m.start.row >= at {
            m.start.row += 1;
        }
        if m.end.row >= at {
            m.end.row += 1;
        }
    }
    if let Some(f) = &mut sheet.filter {
        if at <= f.header_row {
            f.header_row += 1;
        }
    }
}

pub fn delete_row(sheet: &mut Sheet, at: usize) {
    if at < sheet.rows.len() {
        sheet.rows.remove(at);
    }
    if let Some(orig) = sheet.row_origin.as_mut() {
        if at < orig.len() {
            orig.remove(at);
        }
        for v in orig.iter_mut() {
            if *v > at {
                *v -= 1;
            }
        }
    }
    let old_f = std::mem::take(&mut sheet.formulas);
    for ((r, c), f) in old_f {
        if r == at {
            continue;
        }
        let nr = if r > at { r - 1 } else { r };
        sheet.formulas.insert((nr, c), f);
    }
    let old_s = std::mem::take(&mut sheet.styles);
    for ((r, c), s) in old_s {
        if r == at {
            continue;
        }
        let nr = if r > at { r - 1 } else { r };
        sheet.styles.insert((nr, c), s);
    }
    let old_h = std::mem::take(&mut sheet.row_heights);
    for (r, h) in old_h {
        if r == at {
            continue;
        }
        let nr = if r > at { r - 1 } else { r };
        sheet.row_heights.insert(nr, h);
    }
    let old_hid = std::mem::take(&mut sheet.hidden_rows);
    for r in old_hid {
        if r == at {
            continue;
        }
        sheet.hidden_rows.insert(if r > at { r - 1 } else { r });
    }
    sheet.merges.retain_mut(|m| {
        if m.start.row == at && m.end.row == at {
            return false;
        }
        if m.start.row > at {
            m.start.row -= 1;
        }
        if m.end.row >= at && m.end.row > m.start.row {
            m.end.row -= 1;
        }
        !(m.start == m.end)
    });
    if let Some(f) = &mut sheet.filter {
        if at < f.header_row {
            f.header_row -= 1;
        } else if at == f.header_row {
            sheet.filter = None;
        }
    }
    sheet.recompute_max_col();
}

pub fn insert_col(sheet: &mut Sheet, at: usize) {
    for row in &mut sheet.rows {
        if at < row.len() {
            row.insert(at, CellValue::Empty);
        }
    }
    let old_f = std::mem::take(&mut sheet.formulas);
    for ((r, c), f) in old_f {
        let nc = if c >= at { c + 1 } else { c };
        sheet.formulas.insert((r, nc), f);
    }
    let old_s = std::mem::take(&mut sheet.styles);
    for ((r, c), s) in old_s {
        let nc = if c >= at { c + 1 } else { c };
        sheet.styles.insert((r, nc), s);
    }
    let old_w = std::mem::take(&mut sheet.col_widths);
    for (c, w) in old_w {
        let nc = if c >= at { c + 1 } else { c };
        sheet.col_widths.insert(nc, w);
    }
    let old_hid = std::mem::take(&mut sheet.hidden_cols);
    for c in old_hid {
        sheet.hidden_cols.insert(if c >= at { c + 1 } else { c });
    }
    for m in &mut sheet.merges {
        if m.start.col >= at {
            m.start.col += 1;
        }
        if m.end.col >= at {
            m.end.col += 1;
        }
    }
    if let Some(f) = &mut sheet.filter {
        let old_cols = std::mem::take(&mut f.columns);
        for (c, cf) in old_cols {
            f.columns.insert(if c >= at { c + 1 } else { c }, cf);
        }
    }
    sheet.recompute_max_col();
}

pub fn delete_col(sheet: &mut Sheet, at: usize) {
    for row in &mut sheet.rows {
        if at < row.len() {
            row.remove(at);
        }
    }
    let old_f = std::mem::take(&mut sheet.formulas);
    for ((r, c), f) in old_f {
        if c == at {
            continue;
        }
        let nc = if c > at { c - 1 } else { c };
        sheet.formulas.insert((r, nc), f);
    }
    let old_s = std::mem::take(&mut sheet.styles);
    for ((r, c), s) in old_s {
        if c == at {
            continue;
        }
        let nc = if c > at { c - 1 } else { c };
        sheet.styles.insert((r, nc), s);
    }
    let old_w = std::mem::take(&mut sheet.col_widths);
    for (c, w) in old_w {
        if c == at {
            continue;
        }
        let nc = if c > at { c - 1 } else { c };
        sheet.col_widths.insert(nc, w);
    }
    let old_hid = std::mem::take(&mut sheet.hidden_cols);
    for c in old_hid {
        if c == at {
            continue;
        }
        sheet.hidden_cols.insert(if c > at { c - 1 } else { c });
    }
    sheet.merges.retain_mut(|m| {
        if m.start.col == at && m.end.col == at {
            return false;
        }
        if m.start.col > at {
            m.start.col -= 1;
        }
        if m.end.col >= at && m.end.col > m.start.col {
            m.end.col -= 1;
        }
        !(m.start == m.end)
    });
    if let Some(f) = &mut sheet.filter {
        let old_cols = std::mem::take(&mut f.columns);
        for (c, cf) in old_cols {
            if c == at {
                continue;
            }
            f.columns.insert(if c > at { c - 1 } else { c }, cf);
        }
    }
    sheet.recompute_max_col();
}

/// Shift relative A1 cell references in a formula by `(d_row, d_col)`. Respects `$` anchors and string literals!
pub fn shift_formula_refs(formula: &str, d_row: isize, d_col: isize) -> String {
    let bytes = formula.as_bytes();
    let mut out = String::with_capacity(formula.len() + 8);
    let mut i = 0;
    let mut in_str = false;
    let mut in_sheet_quote = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            out.push(b as char);
            if b == b'"' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                    out.push('"');
                    i += 2;
                    continue;
                }
                in_str = false;
            }
            i += 1;
            continue;
        }
        if in_sheet_quote {
            out.push(b as char);
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    out.push('\'');
                    i += 2;
                    continue;
                }
                in_sheet_quote = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_str = true;
            out.push('"');
            i += 1;
            continue;
        }
        if b == b'\'' {
            in_sheet_quote = true;
            out.push('\'');
            i += 1;
            continue;
        }

        // Potential cell reference: avoid matching inside an identifier (like LOG10 or A1_name).
        let prev_is_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if !prev_is_ident && (b == b'$' || b.is_ascii_alphabetic()) {
            let mut j = i;
            let abs_col = if j < bytes.len() && bytes[j] == b'$' {
                j += 1;
                true
            } else {
                false
            };
            let col_start = j;
            while j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                j += 1;
            }
            let col_end = j;
            let abs_row = if j < bytes.len() && bytes[j] == b'$' {
                j += 1;
                true
            } else {
                false
            };
            let row_start = j;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            let row_end = j;
            let next_is_ident = row_end < bytes.len()
                && (bytes[row_end].is_ascii_alphanumeric()
                    || bytes[row_end] == b'_'
                    || bytes[row_end] == b'('
                    || bytes[row_end] == b'!');
            if col_end > col_start
                && col_end - col_start <= 3
                && row_end > row_start
                && !next_is_ident
                && let Some(col) = letters_to_col(&formula[col_start..col_end])
                && let Ok(row_1) = formula[row_start..row_end].parse::<isize>()
                && row_1 >= 1
                && row_1 <= 1_048_576
            {
                let new_col = if abs_col {
                    col as isize
                } else {
                    col as isize + d_col
                };
                let new_row = if abs_row {
                    row_1 - 1
                } else {
                    row_1 - 1 + d_row
                };
                if new_col < 0 || new_row < 0 || new_col >= 16_384 || new_row >= 1_048_576 {
                    out.push_str("#REF!");
                } else {
                    if abs_col {
                        out.push('$');
                    }
                    out.push_str(&col_to_letters(new_col as usize));
                    if abs_row {
                        out.push('$');
                    }
                    out.push_str(&(new_row + 1).to_string());
                }
                i = row_end;
                continue;
            }
        }
        let ch = formula[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Autofill `target` from `source` range (either extending down/up or right/left).
pub fn autofill_range(wb: &mut Workbook, sheet_idx: usize, source: RangeAddr, target: RangeAddr) {
    let date_sys = wb.date_system;
    let sheet = &mut wb.sheets[sheet_idx];
    let src_rows = source.row_count();
    let src_cols = source.col_count();

    if target.end.row > source.end.row || target.start.row < source.start.row {
        // Vertical fill per column
        for c in source.start.col..=source.end.col {
            let series: Vec<(CellValue, Option<String>, u32)> = (source.start.row..=source.end.row)
                .map(|r| {
                    (
                        sheet.get_value(r, c).clone(),
                        sheet.get_formula(r, c).map(str::to_string),
                        sheet.styles.get(&(r, c)).copied().unwrap_or(0),
                    )
                })
                .collect();
            let numeric_step = detect_linear_step(&series);
            for r in target.start.row..=target.end.row {
                if source.contains(CellAddr::new(r, c)) || !sheet.is_row_visible(r) {
                    continue;
                }
                let offset = r as isize - source.start.row as isize;
                let idx = offset.rem_euclid(src_rows as isize) as usize;
                let (val, formula, st_id) = &series[idx];
                if let Some(f) = formula {
                    let d_row = offset - idx as isize;
                    sheet.set_formula(r, c, Some(shift_formula_refs(f, d_row, 0)));
                } else if let Some((start_n, step)) = numeric_step {
                    sheet.set_formula(r, c, None);
                    sheet.set_value(r, c, CellValue::Number(start_n + step * offset as f64));
                } else {
                    sheet.set_formula(r, c, None);
                    sheet.set_value(r, c, val.clone());
                }
                sheet.set_style_id(r, c, *st_id);
            }
        }
    } else if target.end.col > source.end.col || target.start.col < source.start.col {
        // Horizontal fill per row
        for r in source.start.row..=source.end.row {
            let series: Vec<(CellValue, Option<String>, u32)> = (source.start.col..=source.end.col)
                .map(|c| {
                    (
                        sheet.get_value(r, c).clone(),
                        sheet.get_formula(r, c).map(str::to_string),
                        sheet.styles.get(&(r, c)).copied().unwrap_or(0),
                    )
                })
                .collect();
            let numeric_step = detect_linear_step(&series);
            for c in target.start.col..=target.end.col {
                if source.contains(CellAddr::new(r, c)) {
                    continue;
                }
                let offset = c as isize - source.start.col as isize;
                let idx = offset.rem_euclid(src_cols as isize) as usize;
                let (val, formula, st_id) = &series[idx];
                if let Some(f) = formula {
                    let d_col = offset - idx as isize;
                    sheet.set_formula(r, c, Some(shift_formula_refs(f, 0, d_col)));
                } else if let Some((start_n, step)) = numeric_step {
                    sheet.set_formula(r, c, None);
                    sheet.set_value(r, c, CellValue::Number(start_n + step * offset as f64));
                } else {
                    sheet.set_formula(r, c, None);
                    sheet.set_value(r, c, val.clone());
                }
                sheet.set_style_id(r, c, *st_id);
            }
        }
    }

    let _ = date_sys;
    wb.dirty = true;
    crate::formula::recalculate_workbook(wb);
}

fn detect_linear_step(series: &[(CellValue, Option<String>, u32)]) -> Option<(f64, f64)> {
    if series.len() < 2 {
        return None;
    }
    let mut nums = Vec::with_capacity(series.len());
    for (v, f, _) in series {
        if f.is_some() {
            return None;
        }
        nums.push(v.as_number()?);
    }
    let step = nums[1] - nums[0];
    for w in nums.windows(2) {
        if ((w[1] - w[0]) - step).abs() > 1e-9 * step.abs().max(1.0) {
            return None;
        }
    }
    Some((nums[0], step))
}

/// Serialize a range as TSV for system clipboard — copies ONLY visible rows when a filter is active!
pub fn copy_range_tsv(sheet: &Sheet, range: RangeAddr, date_system: DateSystem) -> String {
    let mut lines = Vec::new();
    for r in range.start.row..=range.end.row {
        if !sheet.is_row_visible(r) {
            continue;
        }
        let mut fields = Vec::with_capacity(range.col_count());
        for c in range.start.col..=range.end.col {
            if sheet.hidden_cols.contains(&c) {
                continue;
            }
            let text = sheet.display_text(r, c, date_system);
            if text.contains('\t') || text.contains('\n') || text.contains('"') {
                fields.push(format!("\"{}\"", text.replace('"', "\"\"")));
            } else {
                fields.push(text);
            }
        }
        lines.push(fields.join("\t"));
    }
    lines.join("\n")
}

/// Parse clipboard TSV (supporting quoted multiline cells and CRLF/LF).
pub fn parse_tsv_clipboard(text: &str) -> Vec<Vec<String>> {
    if text.is_empty() {
        return Vec::new();
    }
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed = normalized.strip_suffix('\n').unwrap_or(&normalized);
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = trimmed.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else {
            match ch {
                '"' if field.is_empty() => in_quotes = true,
                '\t' => {
                    row.push(std::mem::take(&mut field));
                }
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                _ => field.push(ch),
            }
        }
    }
    row.push(field);
    rows.push(row);
    rows
}

/// Compute quick summary stats across visible cells in the active selection range (status bar pill).
pub fn compute_quick_stats(sheet: &Sheet, range: RangeAddr) -> QuickStats {
    let mut stats = QuickStats::default();
    let max_r = range.end.row.min(sheet.rows.len().saturating_sub(1));
    if sheet.rows.is_empty() || range.start.row > max_r {
        return stats;
    }
    stats.min = f64::INFINITY;
    stats.max = f64::NEG_INFINITY;

    let mut inspected = 0usize;
    // Cap huge full-column selections cleanly so UI stays instant.
    const MAX_INSPECT: usize = 250_000;
    for r in range.start.row..=max_r {
        if !sheet.is_row_visible(r) {
            continue;
        }
        let Some(row) = sheet.rows.get(r) else {
            continue;
        };
        let end_c = range.end.col.min(row.len().saturating_sub(1));
        if range.start.col > end_c {
            continue;
        }
        for c in range.start.col..=end_c {
            inspected += 1;
            if inspected > MAX_INSPECT {
                break;
            }
            stats.cell_count += 1;
            match &row[c] {
                CellValue::Empty => {}
                CellValue::Number(n) if n.is_finite() => {
                    stats.non_empty_count += 1;
                    stats.numeric_count += 1;
                    stats.sum += *n;
                    if *n < stats.min {
                        stats.min = *n;
                    }
                    if *n > stats.max {
                        stats.max = *n;
                    }
                }
                _ => {
                    stats.non_empty_count += 1;
                }
            }
        }
        if inspected > MAX_INSPECT {
            break;
        }
    }
    if stats.numeric_count > 0 {
        stats.avg = stats.sum / stats.numeric_count as f64;
    } else {
        stats.min = 0.0;
        stats.max = 0.0;
    }
    stats
}

/// Format cell style change helper: adjust decimal places up or down.
pub fn adjust_decimal_places(fmt: &NumberFormat, delta: i8) -> NumberFormat {
    match fmt {
        NumberFormat::Number { decimals, thousands } => {
            let d = (*decimals as i8 + delta).clamp(0, 10) as u8;
            NumberFormat::Number { decimals: d, thousands: *thousands }
        }
        NumberFormat::Currency { symbol, decimals } => {
            let d = (*decimals as i8 + delta).clamp(0, 6) as u8;
            NumberFormat::Currency { symbol: symbol.clone(), decimals: d }
        }
        NumberFormat::Percent { decimals } => {
            let d = (*decimals as i8 + delta).clamp(0, 6) as u8;
            NumberFormat::Percent { decimals: d }
        }
        _ => {
            let d = (2i8 + delta).clamp(0, 10) as u8;
            NumberFormat::Number { decimals: d, thousands: true }
        }
    }
}
