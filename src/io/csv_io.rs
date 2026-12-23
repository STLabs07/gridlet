use std::path::Path;

use crate::model::format::{format_value, parse_csv_field};
use crate::model::{CellValue, Sheet, Workbook};

use super::IoError;

/// Decode raw file bytes as UTF-8 (stripping BOM), falling back gracefully to Windows-1252 / Latin-1.
pub fn decode_text_lossless(bytes: &[u8]) -> String {
    let stripped = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if let Ok(s) = std::str::from_utf8(stripped) {
        return s.to_string();
    }
    // Windows-1252 decoding for legacy Excel/WPS CSV files
    let mut out = String::with_capacity(stripped.len());
    for &b in stripped {
        let ch = match b {
            0x80 => '\u{20AC}', // €
            0x82 => '\u{201A}',
            0x83 => '\u{0192}',
            0x84 => '\u{201E}',
            0x85 => '\u{2026}',
            0x86 => '\u{2020}',
            0x87 => '\u{2021}',
            0x88 => '\u{02C6}',
            0x89 => '\u{2030}',
            0x8A => '\u{0160}',
            0x8B => '\u{2039}',
            0x8C => '\u{0152}',
            0x8E => '\u{017D}',
            0x91 => '\u{2018}',
            0x92 => '\u{2019}',
            0x93 => '\u{201C}',
            0x94 => '\u{201D}',
            0x95 => '\u{2022}',
            0x96 => '\u{2013}',
            0x97 => '\u{2014}',
            0x98 => '\u{02DC}',
            0x99 => '\u{2122}',
            0x9A => '\u{0161}',
            0x9B => '\u{203A}',
            0x9C => '\u{0153}',
            0x9E => '\u{017E}',
            0x9F => '\u{0178}',
            _ => b as char,
        };
        out.push(ch);
    }
    out
}

/// Detect the most likely CSV delimiter among `,`, `\t`, `;`, `|` from the first 30 lines.
pub fn detect_delimiter(text: &str, hint_ext: Option<&str>) -> u8 {
    match hint_ext {
        Some("tsv") | Some("tab") => return b'\t',
        Some("psv") => return b'|',
        _ => {}
    }
    let candidates = [b',', b'\t', b';', b'|'];
    let mut best_delim = b',';
    let mut best_score = 0i64;

    for &delim in &candidates {
        let mut counts = Vec::new();
        let mut in_quotes = false;
        let mut count = 0usize;
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() && counts.len() < 30 {
            let b = bytes[i];
            if b == b'"' {
                if in_quotes && i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                    i += 2;
                    continue;
                }
                in_quotes = !in_quotes;
            } else if !in_quotes && b == delim {
                count += 1;
            } else if !in_quotes && (b == b'\n' || b == b'\r') {
                if b == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    i += 1;
                }
                counts.push(count);
                count = 0;
            }
            i += 1;
        }
        if count > 0 || (counts.is_empty() && !text.is_empty()) {
            counts.push(count);
        }
        let non_zero: Vec<usize> = counts.into_iter().filter(|&c| c > 0).collect();
        if non_zero.is_empty() {
            continue;
        }
        let first = non_zero[0];
        let consistent = non_zero.iter().filter(|&&c| c == first).count() as i64;
        // Favor consistent column count across lines, with a slight tie-breaker toward comma/tab.
        let bonus = match delim {
            b',' => 3,
            b'\t' => 2,
            b';' => 1,
            _ => 0,
        };
        let score = consistent * 100 + (first as i64).min(50) * 5 + bonus;
        if score > best_score {
            best_score = score;
            best_delim = delim;
        }
    }
    best_delim
}

/// Parse RFC 4180 CSV/TSV/PSV bytes into a `Workbook`.
pub fn read_csv_bytes(bytes: &[u8], path: Option<&Path>, sheet_name: &str, forced_delim: Option<u8>) -> Workbook {
    let text = decode_text_lossless(bytes);
    let ext = path
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    let delim = forced_delim.unwrap_or_else(|| detect_delimiter(&text, ext.as_deref()));

    let mut wb = Workbook::new_blank();
    wb.csv_delimiter = delim;
    if let Some(p) = path {
        wb.path = Some(p.to_path_buf());
        if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
            wb.title = stem.to_string();
        }
    }

    let mut sheet = Sheet::new(sheet_name);
    let date_sys = wb.date_system;
    let records = parse_delimited(&text, delim);

    let mut max_col = 0usize;
    sheet.rows.reserve(records.len());
    for (r, fields) in records.into_iter().enumerate() {
        let mut row = Vec::with_capacity(fields.len());
        for (c, raw_field) in fields.into_iter().enumerate() {
            let (val, _formula, inferred_fmt) = parse_csv_field(&raw_field, date_sys);
            if let Some(fmt) = inferred_fmt {
                let mut st = sheet.get_style(r, c).clone();
                st.num_fmt = fmt;
                sheet.set_style(r, c, st);
            }
            if !val.is_empty() && c + 1 > max_col {
                max_col = c + 1;
            }
            row.push(val);
        }
        if row.len() > max_col && row.iter().any(|v| !v.is_empty()) {
            max_col = row.iter().rposition(|v| !v.is_empty()).map_or(max_col, |i| (i + 1).max(max_col));
        }
        sheet.rows.push(row);
    }
    // Trim trailing completely blank row if created by final empty newline
    while let Some(last) = sheet.rows.last() {
        if last.iter().all(CellValue::is_empty) {
            sheet.rows.pop();
        } else {
            break;
        }
    }
    sheet.max_col = max_col;
    wb.sheets = vec![sheet];
    wb
}

/// Fast RFC 4180 record parser supporting quoted fields, escaped `""`, multiline fields, CRLF/LF/CR.
pub fn parse_delimited(text: &str, delim: u8) -> Vec<Vec<String>> {
    if text.is_empty() {
        return Vec::new();
    }
    let bytes = text.as_bytes();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut at_field_start = true;
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if in_quotes {
            if b == b'"' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                    field.push('"');
                    i += 2;
                } else {
                    in_quotes = false;
                    i += 1;
                }
            } else {
                // Fast bulk copy up to next quote byte
                let next_q = memchr::memchr(b'"', &bytes[i..]).unwrap_or(bytes.len() - i);
                field.push_str(&text[i..i + next_q]);
                i += next_q;
            }
        } else if b == b'"' && at_field_start {
            in_quotes = true;
            at_field_start = false;
            i += 1;
        } else if b == delim {
            row.push(std::mem::take(&mut field));
            at_field_start = true;
            i += 1;
        } else if b == b'\n' || b == b'\r' {
            if b == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                i += 1;
            }
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
            at_field_start = true;
            i += 1;
        } else {
            // Bulk copy regular text up to next delimiter/newline/quote
            let start = i;
            i += 1;
            while i < bytes.len() {
                let c = bytes[i];
                if c == delim || c == b'\n' || c == b'\r' {
                    break;
                }
                i += 1;
            }
            field.push_str(&text[start..i]);
            at_field_start = false;
        }
    }

    if !field.is_empty() || !row.is_empty() || !at_field_start {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// Write a sheet to CSV/TSV/PSV bytes. When `visible_only` is true, skips filtered-out and hidden rows!
pub fn write_csv_bytes(wb: &Workbook, sheet_idx: usize, delim: u8, visible_only: bool) -> Result<Vec<u8>, IoError> {
    let sheet = wb
        .sheets
        .get(sheet_idx)
        .ok_or_else(|| IoError::Corrupt("Sheet index out of bounds".into()))?;
    let (used_rows, used_cols) = sheet.used_bounds();
    let mut out = String::new();
    let d_char = delim as char;

    for r in 0..used_rows {
        if visible_only && !sheet.is_row_visible(r) {
            continue;
        }
        for c in 0..used_cols {
            if c > 0 {
                out.push(d_char);
            }
            let val = sheet.get_value(r, c);
            let style = sheet.get_style(r, c);
            let text = format_value(val, &style.num_fmt, wb.date_system);
            let needs_quote = text.contains(d_char)
                || text.contains('"')
                || text.contains('\n')
                || text.contains('\r');
            if needs_quote {
                out.push('"');
                for ch in text.chars() {
                    if ch == '"' {
                        out.push('"');
                    }
                    out.push(ch);
                }
                out.push('"');
            } else {
                out.push_str(&text);
            }
        }
        out.push('\n');
    }
    Ok(out.into_bytes())
}
