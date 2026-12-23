use regex_syntax::hir::{Class, Hir, HirKind, Look};
use regex_syntax::ParserBuilder;

use crate::model::format::format_value;
use crate::model::history::{CellSnapshot, History};
use crate::model::{CellValue, NumberFormat, RangeAddr, Sheet, Workbook};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchScope {
    #[default]
    CurrentSheet,
    AllSheets,
    Selection(RangeAddr),
}

#[derive(Debug, Clone)]
pub struct SearchOptions {
    pub query: String,
    pub match_case: bool,
    pub entire_cell: bool,
    pub use_regex: bool,
    pub search_formulas: bool,
    pub include_filtered: bool,
    pub scope: SearchScope,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            query: String::new(),
            match_case: false,
            entire_cell: false,
            use_regex: false,
            search_formulas: false,
            include_filtered: false,
            scope: SearchScope::CurrentSheet,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchMatch {
    pub sheet_idx: usize,
    pub row: usize,
    pub col: usize,
    pub display_value: String,
    pub formula: Option<String>,
}

/// Compiled matcher supporting plain text AND linear-time Pike VM Unicode regex (ReDoS-proof!).
#[derive(Debug, Clone)]
pub enum CompiledPattern {
    Plain {
        needle: String,
        needle_lower: String,
        match_case: bool,
        entire_cell: bool,
    },
    Regex {
        prog: PikeProgram,
        entire_cell: bool,
    },
}

impl CompiledPattern {
    pub fn compile(query: &str, match_case: bool, entire_cell: bool, use_regex: bool) -> Result<Self, String> {
        if query.is_empty() {
            return Err("Empty search query".into());
        }
        if use_regex {
            let mut pb = ParserBuilder::new();
            pb.case_insensitive(!match_case);
            let hir = pb
                .build()
                .parse(query)
                .map_err(|e| format!("Invalid regular expression: {e}"))?;
            let prog = compile_hir(&hir, entire_cell)?;
            Ok(CompiledPattern::Regex { prog, entire_cell })
        } else {
            Ok(CompiledPattern::Plain {
                needle: query.to_string(),
                needle_lower: query.to_lowercase(),
                match_case,
                entire_cell,
            })
        }
    }

    pub fn is_match(&self, haystack: &str) -> bool {
        match self {
            CompiledPattern::Plain {
                needle,
                needle_lower,
                match_case,
                entire_cell,
            } => {
                if *match_case {
                    if *entire_cell {
                        haystack == needle
                    } else {
                        haystack.contains(needle.as_str())
                    }
                } else if *entire_cell {
                    haystack.to_lowercase() == *needle_lower
                } else if haystack.is_ascii() && needle.is_ascii() {
                    contains_ascii_ci(haystack.as_bytes(), needle_lower.as_bytes())
                } else {
                    haystack.to_lowercase().contains(needle_lower.as_str())
                }
            }
            CompiledPattern::Regex { prog, entire_cell } => {
                prog.find(haystack, *entire_cell).is_some()
            }
        }
    }

    /// Replace matches inside `haystack` with `replacement` (supports `$0`..`$9` for regex!).
    /// Returns `Some(new_string)` if at least one match was replaced, otherwise `None`.
    pub fn replace(&self, haystack: &str, replacement: &str) -> Option<String> {
        match self {
            CompiledPattern::Plain {
                needle,
                needle_lower,
                match_case,
                entire_cell,
            } => {
                if *entire_cell {
                    if self.is_match(haystack) {
                        return Some(replacement.to_string());
                    }
                    return None;
                }
                if *match_case {
                    if !haystack.contains(needle.as_str()) {
                        return None;
                    }
                    return Some(haystack.replace(needle.as_str(), replacement));
                }
                let hay_lower = haystack.to_lowercase();
                if !hay_lower.contains(needle_lower.as_str()) {
                    return None;
                }
                // Unicode-safe case-insensitive span replacement using char-index mapping!
                let mut out = String::with_capacity(haystack.len());
                let hay_chars: Vec<(usize, char)> = haystack.char_indices().collect();
                let needle_chars: Vec<char> = needle_lower.chars().collect();
                if needle_chars.is_empty() {
                    return None;
                }
                let mut ci = 0;
                let mut replaced = false;
                while ci < hay_chars.len() {
                    if ci + needle_chars.len() <= hay_chars.len() {
                        let mut ok = true;
                        for k in 0..needle_chars.len() {
                            let mut lc = hay_chars[ci + k].1.to_lowercase();
                            if lc.next() != Some(needle_chars[k]) || lc.next().is_some() {
                                ok = false;
                                break;
                            }
                        }
                        if ok {
                            out.push_str(replacement);
                            ci += needle_chars.len();
                            replaced = true;
                            continue;
                        }
                    }
                    out.push(hay_chars[ci].1);
                    ci += 1;
                }
                if replaced { Some(out) } else { None }
            }
            CompiledPattern::Regex { prog, entire_cell } => {
                let mut pos = 0usize;
                let mut out = String::with_capacity(haystack.len());
                let mut replaced = false;
                while let Some(caps) = prog.find_from(haystack, pos, *entire_cell) {
                    let (m_start, m_end) = caps[0]?;
                    out.push_str(&haystack[pos..m_start]);
                    expand_replacement(replacement, haystack, &caps, &mut out);
                    replaced = true;
                    if *entire_cell {
                        pos = m_end;
                        break;
                    }
                    if m_end == m_start {
                        // Advance by one char to prevent infinite loop on zero-width match (e.g. `^` or `a*`).
                        if m_end >= haystack.len() {
                            pos = haystack.len();
                            break;
                        }
                        let ch = haystack[m_end..].chars().next().unwrap();
                        out.push(ch);
                        pos = m_end + ch.len_utf8();
                    } else {
                        pos = m_end;
                    }
                }
                if !replaced {
                    return None;
                }
                out.push_str(&haystack[pos..]);
                Some(out)
            }
        }
    }
}

fn contains_ascii_ci(hay: &[u8], needle_lower: &[u8]) -> bool {
    let n = needle_lower.len();
    if n == 0 {
        return true;
    }
    if n > hay.len() {
        return false;
    }
    let first = needle_lower[0];
    let first_upper = first.to_ascii_uppercase();
    let mut i = 0;
    let limit = hay.len() - n;
    while i <= limit {
        let b = hay[i];
        if b == first || b == first_upper {
            let mut ok = true;
            for k in 1..n {
                if hay[i + k].to_ascii_lowercase() != needle_lower[k] {
                    ok = false;
                    break;
                }
            }
            if ok {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn expand_replacement(tpl: &str, hay: &str, caps: &[Option<(usize, usize)>], out: &mut String) {
    let bytes = tpl.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if next == b'$' {
                out.push('$');
                i += 2;
                continue;
            }
            if next.is_ascii_digit() {
                let idx = (next - b'0') as usize;
                if let Some(Some((s, e))) = caps.get(idx) {
                    out.push_str(&hay[*s..*e]);
                }
                i += 2;
                continue;
            }
        }
        let ch = tpl[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
}

/// Search across the workbook according to `opts`. Returns `Err(msg)` only for invalid regex syntax.
pub fn find_all(wb: &Workbook, opts: &SearchOptions) -> Result<Vec<SearchMatch>, String> {
    if opts.query.is_empty() {
        return Ok(Vec::new());
    }
    let pat = CompiledPattern::compile(&opts.query, opts.match_case, opts.entire_cell, opts.use_regex)?;
    let mut matches = Vec::new();

    let sheet_indices: Vec<usize> = match opts.scope {
        SearchScope::CurrentSheet | SearchScope::Selection(_) => vec![wb.active_sheet],
        SearchScope::AllSheets => (0..wb.sheets.len()).collect(),
    };
    let sel_range = match opts.scope {
        SearchScope::Selection(r) => Some(r),
        _ => None,
    };

    for si in sheet_indices {
        let Some(sheet) = wb.sheets.get(si) else {
            continue;
        };
        scan_sheet(sheet, si, &pat, opts, sel_range, wb.date_system, &mut matches);
    }

    Ok(matches)
}

fn scan_sheet(
    sheet: &Sheet,
    sheet_idx: usize,
    pat: &CompiledPattern,
    opts: &SearchOptions,
    sel_range: Option<RangeAddr>,
    date_system: crate::model::DateSystem,
    out: &mut Vec<SearchMatch>,
) {
    let used_rows = sheet.used_bounds().0;
    if used_rows == 0 {
        return;
    }
    let (r_start, r_end, c_start, c_end) = match sel_range {
        Some(rng) => (
            rng.start.row,
            rng.end.row.min(used_rows.saturating_sub(1)),
            rng.start.col,
            rng.end.col + 1,
        ),
        None => (0, used_rows - 1, 0, sheet.max_col),
    };
    if r_start > r_end || c_start >= c_end {
        return;
    }

    for r in r_start..=r_end {
        if !opts.include_filtered && !sheet.is_row_visible(r) {
            continue;
        }
        let Some(row) = sheet.rows.get(r) else {
            continue;
        };
        let row_c_end = c_end.min(row.len().max(c_start));
        for c in c_start..row_c_end {
            let val = &row[c];
            let formula = sheet.get_formula(r, c);
            if val.is_empty() && formula.is_none() {
                continue;
            }
            let style = sheet.get_style(r, c);
            let disp = format_value(val, &style.num_fmt, date_system);

            let mut matched = pat.is_match(&disp);
            if !matched && opts.search_formulas
                && let Some(f) = formula
            {
                matched = pat.is_match(f);
            }
            // Also match unformatted numeric string (e.g. searching "1250" finds "$1,250.00") when substring searching!
            if !matched && !opts.entire_cell
                && let CellValue::Number(_) = val
                && !matches!(style.num_fmt, NumberFormat::General | NumberFormat::Text)
            {
                let raw_n = format_value(val, &NumberFormat::General, date_system);
                if raw_n != disp && pat.is_match(&raw_n) {
                    matched = true;
                }
            }
            if matched {
                out.push(SearchMatch {
                    sheet_idx,
                    row: r,
                    col: c,
                    display_value: disp,
                    formula: formula.map(str::to_string),
                });
            }
        }
        // Check formula-only cells beyond `row.len()`
        if opts.search_formulas && row.len() < c_end {
            for (&(fr, fc), f) in &sheet.formulas {
                if fr == r && fc >= row.len() && fc < c_end && pat.is_match(f) {
                    out.push(SearchMatch {
                        sheet_idx,
                        row: r,
                        col: fc,
                        display_value: String::new(),
                        formula: Some(f.clone()),
                    });
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchKind {
    Exact,
    StartsWith,
    WordMatch,
    Contains,
    RawNumber,
    Formula,
    Fuzzy,
}

impl MatchKind {
    pub fn label(self) -> &'static str {
        match self {
            MatchKind::Exact => "Exact",
            MatchKind::StartsWith => "Starts with",
            MatchKind::WordMatch => "Word match",
            MatchKind::Contains => "Contains",
            MatchKind::RawNumber => "Number",
            MatchKind::Formula => "Formula",
            MatchKind::Fuzzy => "Close match",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RankedMatch {
    pub item: SearchMatch,
    pub score: i32,
    pub kind: MatchKind,
    /// Byte spans within `item.display_value` for visual bold/green highlighting.
    pub highlight_spans: Vec<(usize, usize)>,
}

/// Ranked Google-style search: returns ALL matches sorted from **Best Match → Worst Match**!
pub fn find_all_ranked(wb: &Workbook, opts: &SearchOptions, include_fuzzy: bool) -> Result<Vec<RankedMatch>, String> {
    if opts.query.is_empty() {
        return Ok(Vec::new());
    }
    let pat = CompiledPattern::compile(&opts.query, opts.match_case, opts.entire_cell, opts.use_regex)?;
    let query_lower = opts.query.to_lowercase();
    let q_chars: Vec<char> = query_lower.chars().collect();
    let allow_fuzzy = include_fuzzy && !opts.use_regex && !opts.entire_cell && q_chars.len() >= 3;

    let sheet_indices: Vec<usize> = match opts.scope {
        SearchScope::CurrentSheet | SearchScope::Selection(_) => vec![wb.active_sheet],
        SearchScope::AllSheets => (0..wb.sheets.len()).collect(),
    };
    let sel_range = match opts.scope {
        SearchScope::Selection(r) => Some(r),
        _ => None,
    };

    let mut ranked = Vec::new();
    for si in sheet_indices {
        let Some(sheet) = wb.sheets.get(si) else {
            continue;
        };
        let used_rows = sheet.used_bounds().0;
        if used_rows == 0 {
            continue;
        }
        let (r_start, r_end, c_start, c_end) = match sel_range {
            Some(rng) => (
                rng.start.row,
                rng.end.row.min(used_rows.saturating_sub(1)),
                rng.start.col,
                rng.end.col + 1,
            ),
            None => (0, used_rows - 1, 0, sheet.max_col),
        };
        if r_start > r_end || c_start >= c_end {
            continue;
        }

        for r in r_start..=r_end {
            if !opts.include_filtered && !sheet.is_row_visible(r) {
                continue;
            }
            let Some(row) = sheet.rows.get(r) else {
                continue;
            };
            let row_c_end = c_end.min(row.len().max(c_start));
            for c in c_start..row_c_end {
                let val = &row[c];
                let formula = sheet.get_formula(r, c);
                if val.is_empty() && formula.is_none() {
                    continue;
                }
                let style = sheet.get_style(r, c);
                let disp = format_value(val, &style.num_fmt, wb.date_system);

                let scored = if opts.use_regex {
                    if let CompiledPattern::Regex { prog, entire_cell } = &pat {
                        prog.find(&disp, *entire_cell).map(|caps| {
                            let span = caps.first().copied().flatten();
                            let spans = span.into_iter().collect::<Vec<_>>();
                            let is_exact = span == Some((0, disp.len()));
                            let (kind, score) = if is_exact {
                                (MatchKind::Exact, 950)
                            } else if span.is_some_and(|(s, _)| s == 0) {
                                (MatchKind::StartsWith, 740)
                            } else {
                                (MatchKind::Contains, 500)
                            };
                            (score, kind, spans)
                        })
                    } else {
                        None
                    }
                } else {
                    score_plain_text(&disp, &opts.query, &query_lower, &q_chars, opts.match_case, opts.entire_cell, allow_fuzzy)
                };

                let result = scored.or_else(|| {
                    // Check raw unformatted numeric value behind currency/percent
                    if !opts.entire_cell
                        && let CellValue::Number(_) = val
                        && !matches!(style.num_fmt, NumberFormat::General | NumberFormat::Text)
                    {
                        let raw_n = format_value(val, &NumberFormat::General, wb.date_system);
                        if raw_n != disp && pat.is_match(&raw_n) {
                            return Some((380, MatchKind::RawNumber, Vec::new()));
                        }
                    }
                    // Check formula text
                    if opts.search_formulas
                        && let Some(f) = formula
                        && pat.is_match(f)
                    {
                        return Some((320, MatchKind::Formula, Vec::new()));
                    }
                    None
                });

                if let Some((score, kind, spans)) = result {
                    ranked.push(RankedMatch {
                        item: SearchMatch {
                            sheet_idx: si,
                            row: r,
                            col: c,
                            display_value: disp,
                            formula: formula.map(str::to_string),
                        },
                        score,
                        kind,
                        highlight_spans: spans,
                    });
                }
            }
        }
    }

    // Sort Best Match -> Worst Match deterministically!
    ranked.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.item.sheet_idx.cmp(&b.item.sheet_idx))
            .then_with(|| a.item.row.cmp(&b.item.row))
            .then_with(|| a.item.col.cmp(&b.item.col))
    });
    Ok(ranked)
}

fn score_plain_text(
    disp: &str,
    query: &str,
    query_lower: &str,
    q_chars: &[char],
    match_case: bool,
    entire_cell: bool,
    allow_fuzzy: bool,
) -> Option<(i32, MatchKind, Vec<(usize, usize)>)> {
    if disp.is_empty() {
        return None;
    }
    if disp == query {
        return Some((1000, MatchKind::Exact, vec![(0, disp.len())]));
    }
    let disp_lower = disp.to_lowercase();
    if disp_lower == query_lower {
        if match_case {
            return None;
        }
        return Some((930, MatchKind::Exact, vec![(0, disp.len())]));
    }
    if entire_cell {
        return None;
    }

    // Case-sensitive or case-insensitive exact substring match
    let span = if match_case {
        disp.find(query).map(|pos| (pos, pos + query.len()))
    } else {
        find_ci_byte_span(disp, q_chars)
    };
    if let Some((start, end)) = span {
        let len_bonus = ((120 - (disp.chars().count().saturating_sub(q_chars.len())).min(120)) as i32) * 2 / 3;
        let pos_bonus = (40 - disp[..start].chars().count().min(40) as i32) / 2;
        if start == 0 {
            return Some((750 + len_bonus, MatchKind::StartsWith, vec![(start, end)]));
        }
        let prev = disp[..start].chars().next_back();
        let at_word_boundary = prev.is_some_and(|c| !c.is_alphanumeric());
        if at_word_boundary {
            return Some((580 + pos_bonus + len_bonus, MatchKind::WordMatch, vec![(start, end)]));
        }
        return Some((400 + pos_bonus + len_bonus, MatchKind::Contains, vec![(start, end)]));
    }

    if !allow_fuzzy || match_case {
        return None;
    }

    // Multi-word AND fuzzy (e.g. "acme paid" or "blue cafe")
    let tokens: Vec<&str> = query_lower.split_whitespace().collect();
    if tokens.len() >= 2 && tokens.iter().all(|t| disp_lower.contains(t)) {
        let mut spans = Vec::new();
        for tok in tokens {
            let tc: Vec<char> = tok.chars().collect();
            if let Some(sp) = find_ci_byte_span(disp, &tc) {
                spans.push(sp);
            }
        }
        return Some((260, MatchKind::Fuzzy, spans));
    }

    // Subsequence fuzzy fallback (e.g. "monitr" -> "4K Monitor 27\"") — requires tight character span!
    if q_chars.len() <= 24 {
        let d_chars: Vec<(usize, char)> = disp.char_indices().collect();
        if d_chars.len() >= q_chars.len() && d_chars.len() <= 120 {
            let mut qi = 0usize;
            let mut first_pos = 0usize;
            let mut spans = Vec::new();
            for (di, &(byte_pos, ch)) in d_chars.iter().enumerate() {
                let mut lc = ch.to_lowercase();
                if lc.next() == Some(q_chars[qi]) && lc.next().is_none() {
                    if qi == 0 {
                        first_pos = di;
                    }
                    spans.push((byte_pos, byte_pos + ch.len_utf8()));
                    qi += 1;
                    if qi == q_chars.len() {
                        let span_len = di - first_pos + 1;
                        // Only accept tight subsequence matches (at most ~2x query length) to prevent noisy junk!
                        if span_len <= q_chars.len() * 2 + 2 {
                            let tightness = 100 - ((span_len - q_chars.len()) * 12).min(90) as i32;
                            return Some((120 + tightness, MatchKind::Fuzzy, merge_adjacent_spans(spans)));
                        }
                        break;
                    }
                }
            }
        }
    }

    None
}

fn find_ci_byte_span(disp: &str, needle_lower: &[char]) -> Option<(usize, usize)> {
    if needle_lower.is_empty() {
        return None;
    }
    let chars: Vec<(usize, char)> = disp.char_indices().collect();
    if chars.len() < needle_lower.len() {
        return None;
    }
    for i in 0..=(chars.len() - needle_lower.len()) {
        let mut ok = true;
        for k in 0..needle_lower.len() {
            let mut lc = chars[i + k].1.to_lowercase();
            if lc.next() != Some(needle_lower[k]) || lc.next().is_some() {
                ok = false;
                break;
            }
        }
        if ok {
            let start = chars[i].0;
            let last = chars[i + needle_lower.len() - 1];
            let end = last.0 + last.1.len_utf8();
            return Some((start, end));
        }
    }
    None
}

fn merge_adjacent_spans(spans: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (s, e) in spans {
        if let Some(last) = out.last_mut() && s <= last.1 {
            last.1 = last.1.max(e);
        } else {
            out.push((s, e));
        }
    }
    out
}

/// Replace a single match at `(sheet_idx, row, col)` and return undo patch if modified.
pub fn replace_one(
    wb: &mut Workbook,
    opts: &SearchOptions,
    replacement: &str,
    m: &SearchMatch,
) -> Result<Option<(usize, Vec<CellSnapshot>, Vec<CellSnapshot>)>, String> {
    let pat = CompiledPattern::compile(&opts.query, opts.match_case, opts.entire_cell, opts.use_regex)?;
    let date_sys = wb.date_system;
    let Some(sheet) = wb.sheets.get_mut(m.sheet_idx) else {
        return Ok(None);
    };
    let before = History::snapshot_cell(sheet, m.row, m.col);
    let changed = apply_replace_to_cell(sheet, m.row, m.col, &pat, replacement, opts.search_formulas, date_sys);
    if !changed {
        return Ok(None);
    }
    let after = History::snapshot_cell(sheet, m.row, m.col);
    wb.dirty = true;
    crate::formula::recalculate_workbook(wb);
    crate::filter::recompute_visible_rows(wb.sheets.get_mut(m.sheet_idx).unwrap(), date_sys);
    Ok(Some((m.sheet_idx, vec![before], vec![after])))
}

/// Replace ALL matches in scope atomically. Returns `(cells_changed, patches_for_undo)`.
pub fn replace_all(
    wb: &mut Workbook,
    opts: &SearchOptions,
    replacement: &str,
) -> Result<(usize, Vec<(usize, Vec<CellSnapshot>, Vec<CellSnapshot>)>), String> {
    let matches = find_all(wb, opts)?;
    if matches.is_empty() {
        return Ok((0, Vec::new()));
    }
    let pat = CompiledPattern::compile(&opts.query, opts.match_case, opts.entire_cell, opts.use_regex)?;
    let date_sys = wb.date_system;

    let mut per_sheet: std::collections::BTreeMap<usize, (Vec<CellSnapshot>, Vec<CellSnapshot>)> =
        std::collections::BTreeMap::new();
    let mut changed_count = 0usize;

    for m in &matches {
        let Some(sheet) = wb.sheets.get_mut(m.sheet_idx) else {
            continue;
        };
        let before = History::snapshot_cell(sheet, m.row, m.col);
        if apply_replace_to_cell(sheet, m.row, m.col, &pat, replacement, opts.search_formulas, date_sys) {
            let after = History::snapshot_cell(sheet, m.row, m.col);
            let entry = per_sheet
                .entry(m.sheet_idx)
                .or_insert_with(|| (Vec::new(), Vec::new()));
            entry.0.push(before);
            entry.1.push(after);
            changed_count += 1;
        }
    }

    if changed_count > 0 {
        wb.dirty = true;
        crate::formula::recalculate_workbook(wb);
        for &si in per_sheet.keys() {
            if let Some(s) = wb.sheets.get_mut(si) {
                crate::filter::recompute_visible_rows(s, date_sys);
            }
        }
    }
    let patches = per_sheet
        .into_iter()
        .map(|(si, (b, a))| (si, b, a))
        .collect();
    Ok((changed_count, patches))
}

fn apply_replace_to_cell(
    sheet: &mut Sheet,
    row: usize,
    col: usize,
    pat: &CompiledPattern,
    replacement: &str,
    search_formulas: bool,
    date_sys: crate::model::DateSystem,
) -> bool {
    if search_formulas
        && let Some(f) = sheet.get_formula(row, col).map(str::to_string)
        && let Some(new_f) = pat.replace(&f, replacement)
    {
        if new_f.starts_with('=') {
            sheet.set_formula(row, col, Some(new_f));
        } else {
            let (val, nf, _) = crate::model::format::parse_user_input(&new_f, date_sys);
            sheet.set_formula(row, col, nf);
            if nf_is_none(sheet, row, col) {
                sheet.set_value(row, col, val);
            }
        }
        return true;
    }

    // Do not accidentally clobber a formula cell unless `search_formulas` was requested.
    if sheet.get_formula(row, col).is_some() {
        return false;
    }

    let val = sheet.get_value(row, col);
    let style = sheet.get_style(row, col);
    let disp = format_value(val, &style.num_fmt, date_sys);
    if let Some(new_text) = pat.replace(&disp, replacement) {
        let (new_val, new_formula, inferred_fmt) =
            crate::model::format::parse_user_input(&new_text, date_sys);
        sheet.set_formula(row, col, new_formula);
        if sheet.get_formula(row, col).is_none() {
            sheet.set_value(row, col, new_val);
        }
        if let Some(fmt) = inferred_fmt {
            let mut st = sheet.get_style(row, col).clone();
            if st.num_fmt == NumberFormat::General || fmt == NumberFormat::Text {
                st.num_fmt = fmt;
                sheet.set_style(row, col, st);
            }
        }
        return true;
    }
    false
}

fn nf_is_none(sheet: &Sheet, row: usize, col: usize) -> bool {
    sheet.get_formula(row, col).is_none()
}

// ---------- Compact Linear-Time Pike VM Regex Engine (on top of `regex-syntax`) ----------

#[derive(Debug, Clone)]
enum Inst {
    Char(char),
    Class(Class),
    Look(Look),
    Save(usize),
    Jump(usize),
    Split(usize, usize),
    Match,
}

#[derive(Debug, Clone)]
pub struct PikeProgram {
    insts: Vec<Inst>,
    num_caps: usize,
}

const MAX_INSTS: usize = 8192;
const MAX_CAP_SLOTS: usize = 20; // up to $0..$9

fn compile_hir(hir: &Hir, entire_cell: bool) -> Result<PikeProgram, String> {
    let mut c = Compiler {
        insts: Vec::new(),
        next_slot: 2, // slots 0,1 reserved for full match ($0)
    };
    if entire_cell {
        c.emit(Inst::Look(Look::Start));
    }
    c.emit(Inst::Save(0));
    c.compile(hir)?;
    c.emit(Inst::Save(1));
    if entire_cell {
        c.emit(Inst::Look(Look::End));
    }
    c.emit(Inst::Match);
    Ok(PikeProgram {
        insts: c.insts,
        num_caps: c.next_slot.min(MAX_CAP_SLOTS),
    })
}

struct Compiler {
    insts: Vec<Inst>,
    next_slot: usize,
}

impl Compiler {
    fn emit(&mut self, inst: Inst) -> usize {
        let pc = self.insts.len();
        self.insts.push(inst);
        pc
    }

    fn compile(&mut self, hir: &Hir) -> Result<(), String> {
        if self.insts.len() > MAX_INSTS {
            return Err("Regular expression is too complex".into());
        }
        match hir.kind() {
            HirKind::Empty => {}
            HirKind::Literal(lit) => {
                let s = String::from_utf8_lossy(&lit.0);
                for ch in s.chars() {
                    self.emit(Inst::Char(ch));
                }
            }
            HirKind::Class(cls) => {
                // Optimize `.` if unicode any-char
                self.emit(Inst::Class(cls.clone()));
            }
            HirKind::Look(look) => {
                self.emit(Inst::Look(*look));
            }
            HirKind::Capture(cap) => {
                let slot = self.next_slot;
                if slot + 1 < MAX_CAP_SLOTS {
                    self.next_slot += 2;
                    self.emit(Inst::Save(slot));
                    self.compile(&cap.sub)?;
                    self.emit(Inst::Save(slot + 1));
                } else {
                    self.compile(&cap.sub)?;
                }
            }
            HirKind::Concat(subs) => {
                for sub in subs {
                    self.compile(sub)?;
                }
            }
            HirKind::Alternation(subs) => {
                if subs.is_empty() {
                    return Ok(());
                }
                let mut jumps = Vec::new();
                for (i, sub) in subs.iter().enumerate() {
                    if i + 1 == subs.len() {
                        self.compile(sub)?;
                    } else {
                        let split_pc = self.emit(Inst::Split(0, 0));
                        let branch1 = self.insts.len();
                        self.compile(sub)?;
                        jumps.push(self.emit(Inst::Jump(0)));
                        let branch2 = self.insts.len();
                        self.insts[split_pc] = Inst::Split(branch1, branch2);
                    }
                }
                let end_pc = self.insts.len();
                for jpc in jumps {
                    self.insts[jpc] = Inst::Jump(end_pc);
                }
            }
            HirKind::Repetition(rep) => {
                let max = rep.max.unwrap_or(u32::MAX);
                if max > 100 && rep.max.is_some() {
                    return Err("Quantifier bound too large (max 100)".into());
                }
                if rep.min > 100 {
                    return Err("Quantifier minimum too large (max 100)".into());
                }
                for _ in 0..rep.min {
                    self.compile(&rep.sub)?;
                }
                match rep.max {
                    None => {
                        let split_pc = self.emit(Inst::Split(0, 0));
                        let body = self.insts.len();
                        self.compile(&rep.sub)?;
                        self.emit(Inst::Jump(split_pc));
                        let after = self.insts.len();
                        self.insts[split_pc] = if rep.greedy {
                            Inst::Split(body, after)
                        } else {
                            Inst::Split(after, body)
                        };
                    }
                    Some(m) => {
                        for _ in rep.min..m {
                            let split_pc = self.emit(Inst::Split(0, 0));
                            let body = self.insts.len();
                            self.compile(&rep.sub)?;
                            let after = self.insts.len();
                            self.insts[split_pc] = if rep.greedy {
                                Inst::Split(body, after)
                            } else {
                                Inst::Split(after, body)
                            };
                        }
                    }
                }
            }
        }
        if self.insts.len() > MAX_INSTS {
            return Err("Regular expression is too complex".into());
        }
        Ok(())
    }
}

impl PikeProgram {
    pub fn find(&self, text: &str, anchored_start: bool) -> Option<Vec<Option<(usize, usize)>>> {
        self.find_from(text, 0, anchored_start)
    }

    pub fn find_from(&self, text: &str, start_byte: usize, anchored_start: bool) -> Option<Vec<Option<(usize, usize)>>> {
        if start_byte > text.len() {
            return None;
        }
        let chars: Vec<(usize, char)> = text[start_byte..]
            .char_indices()
            .map(|(i, c)| (start_byte + i, c))
            .collect();
        let num_chars = chars.len();
        let num_caps = self.num_caps;
        let num_insts = self.insts.len();

        #[derive(Clone)]
        struct Thread {
            pc: usize,
            caps: Vec<Option<usize>>,
        }

        let mut clist: Vec<Thread> = Vec::new();
        let mut nlist: Vec<Thread> = Vec::new();
        let mut seen = vec![0u32; num_insts];
        let mut stamp = 0u32;
        let mut best: Option<Vec<Option<usize>>> = None;

        let add_thread = |list: &mut Vec<Thread>,
                              seen: &mut [u32],
                              stamp: u32,
                              pc: usize,
                              caps: Vec<Option<usize>>,
                              pos_byte: usize| {
            let mut stack = vec![(pc, caps)];
            while let Some((cur_pc, mut cur_caps)) = stack.pop() {
                if cur_pc >= self.insts.len() || seen[cur_pc] == stamp {
                    continue;
                }
                seen[cur_pc] = stamp;
                match &self.insts[cur_pc] {
                    Inst::Jump(to) => stack.push((*to, cur_caps)),
                    Inst::Split(a, b) => {
                        // Push second branch first so first branch pops with higher priority!
                        stack.push((*b, cur_caps.clone()));
                        stack.push((*a, cur_caps));
                    }
                    Inst::Save(slot) => {
                        if *slot < cur_caps.len() {
                            cur_caps[*slot] = Some(pos_byte);
                        }
                        stack.push((cur_pc + 1, cur_caps));
                    }
                    Inst::Look(look) => {
                        if check_look(*look, text, pos_byte) {
                            stack.push((cur_pc + 1, cur_caps));
                        }
                    }
                    _ => list.push(Thread {
                        pc: cur_pc,
                        caps: cur_caps,
                    }),
                }
            }
        };

        for idx in 0..=num_chars {
            let pos_byte = chars.get(idx).map(|&(b, _)| b).unwrap_or(text.len());
            stamp = stamp.wrapping_add(1);
            if stamp == 0 {
                seen.fill(0);
                stamp = 1;
            }

            if best.is_none() && (!anchored_start || idx == 0) {
                add_thread(
                    &mut clist,
                    &mut seen,
                    stamp,
                    0,
                    vec![None; num_caps],
                    pos_byte,
                );
            }

            if clist.is_empty() {
                if best.is_some() || anchored_start {
                    break;
                }
                continue;
            }

            let cur_ch = chars.get(idx).map(|&(_, c)| c);
            let next_byte = chars.get(idx + 1).map(|&(b, _)| b).unwrap_or(text.len());

            stamp = stamp.wrapping_add(1);
            if stamp == 0 {
                seen.fill(0);
                stamp = 1;
            }
            nlist.clear();

            for t in clist.drain(..) {
                match &self.insts[t.pc] {
                    Inst::Match => {
                        best = Some(t.caps);
                        break; // Higher priority threads already checked; drop lower-priority starts.
                    }
                    Inst::Char(expected) => {
                        if cur_ch == Some(*expected) {
                            add_thread(&mut nlist, &mut seen, stamp, t.pc + 1, t.caps, next_byte);
                        }
                    }
                    Inst::Class(cls) => {
                        if let Some(ch) = cur_ch
                            && match_class(cls, ch)
                        {
                            add_thread(&mut nlist, &mut seen, stamp, t.pc + 1, t.caps, next_byte);
                        }
                    }
                    _ => {}
                }
            }

            std::mem::swap(&mut clist, &mut nlist);
        }

        let caps = best?;
        let pairs_count = num_caps / 2;
        let mut out = Vec::with_capacity(pairs_count);
        for p in 0..pairs_count {
            match (caps.get(p * 2).copied().flatten(), caps.get(p * 2 + 1).copied().flatten()) {
                (Some(s), Some(e)) => out.push(Some((s, e))),
                _ => out.push(None),
            }
        }
        Some(out)
    }
}

fn match_class(cls: &Class, ch: char) -> bool {
    match cls {
        Class::Unicode(u) => u.ranges().iter().any(|r| ch >= r.start() && ch <= r.end()),
        Class::Bytes(b) => {
            if !ch.is_ascii() {
                return false;
            }
            let byte = ch as u8;
            b.ranges().iter().any(|r| byte >= r.start() && byte <= r.end())
        }
    }
}

fn check_look(look: Look, text: &str, pos: usize) -> bool {
    let prev = text[..pos].chars().next_back();
    let next = text[pos..].chars().next();
    let is_word = |c: Option<char>| c.is_some_and(|x| x.is_alphanumeric() || x == '_');
    match look {
        Look::Start => pos == 0,
        Look::End => pos == text.len(),
        Look::StartLF => pos == 0 || prev == Some('\n'),
        Look::EndLF => pos == text.len() || next == Some('\n'),
        Look::StartCRLF => pos == 0 || prev == Some('\n') || prev == Some('\r'),
        Look::EndCRLF => pos == text.len() || next == Some('\n') || next == Some('\r'),
        Look::WordAscii | Look::WordUnicode => is_word(prev) != is_word(next),
        Look::WordAsciiNegate | Look::WordUnicodeNegate => is_word(prev) == is_word(next),
        Look::WordStartAscii | Look::WordStartUnicode => !is_word(prev) && is_word(next),
        Look::WordEndAscii | Look::WordEndUnicode => is_word(prev) && !is_word(next),
        _ => false,
    }
}
