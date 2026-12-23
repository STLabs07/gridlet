use super::{CellError, CellValue, DateSystem};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum NumberFormat {
    #[default]
    General,
    Text,
    Number {
        decimals: u8,
        thousands: bool,
    },
    Currency {
        symbol: String,
        decimals: u8,
    },
    Percent {
        decimals: u8,
    },
    Date,
    DateTime,
    Time,
    Custom(String),
}

impl NumberFormat {
    pub fn is_date_like(&self) -> bool {
        matches!(self, Self::Date | Self::DateTime | Self::Time)
    }

    pub fn excel_num_fmt_id(&self) -> (u32, Option<String>) {
        match self {
            NumberFormat::General => (0, None),
            NumberFormat::Text => (49, None),
            NumberFormat::Number { decimals: 0, thousands: false } => (1, None),
            NumberFormat::Number { decimals: 2, thousands: false } => (2, None),
            NumberFormat::Number { decimals: 0, thousands: true } => (3, None),
            NumberFormat::Number { decimals: 2, thousands: true } => (4, None),
            NumberFormat::Number { decimals, thousands } => {
                let d = (*decimals).min(10) as usize;
                let base = if *thousands { "#,##0" } else { "0" };
                let code = if d == 0 {
                    base.to_string()
                } else {
                    format!("{base}.{}", "0".repeat(d))
                };
                (164, Some(code))
            }
            NumberFormat::Currency { symbol, decimals } => {
                let d = (*decimals).min(6) as usize;
                let dec = if d == 0 {
                    String::new()
                } else {
                    format!(".{}", "0".repeat(d))
                };
                let esc_sym = if symbol.len() == 1 && "$€£¥".contains(symbol.as_str()) {
                    symbol.clone()
                } else {
                    format!("\"{}\"", symbol.replace('"', ""))
                };
                (165, Some(format!("{esc_sym}#,##0{dec}")))
            }
            NumberFormat::Percent { decimals: 0 } => (9, None),
            NumberFormat::Percent { decimals: 2 } => (10, None),
            NumberFormat::Percent { decimals } => {
                let d = (*decimals).min(6) as usize;
                (166, Some(format!("0.{}%", "0".repeat(d))))
            }
            NumberFormat::Date => (167, Some("yyyy-mm-dd".to_string())),
            NumberFormat::DateTime => (168, Some("yyyy-mm-dd hh:mm".to_string())),
            NumberFormat::Time => (21, None),
            NumberFormat::Custom(code) => (169, Some(code.clone())),
        }
    }
}

/// Convert civil date (year, month 1..=12, day 1..=31) to days since 1970-01-01.
/// Howard Hinnant's exact algorithm.
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Convert days since 1970-01-01 to civil date (year, month 1..=12, day 1..=31).
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    (y, m as u32, d as u32)
}

/// Validate calendar date.
pub fn is_valid_date(y: i64, m: u32, d: u32) -> bool {
    if !(1..=9999).contains(&y) || !(1..=12).contains(&m) || d == 0 {
        return false;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0);
    let max_d = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    d <= max_d
}

/// Convert Excel serial number to (year, month, day, hour, minute, second).
/// Handles both 1900 system (including Lotus 1-2-3 leap-year bug serial 60 = 1900-02-29) and 1904 Mac system.
pub fn serial_to_datetime(serial: f64, system: DateSystem) -> Option<(i64, u32, u32, u32, u32, u32)> {
    if !serial.is_finite() || serial < 0.0 || serial > 2_958_465.99999 {
        return None;
    }
    let whole_days = serial.floor() as i64;
    let frac = serial - serial.floor();
    let total_secs = (frac * 86_400.0).round() as u32;
    let (carry_day, secs_in_day) = if total_secs >= 86_400 {
        (1, total_secs - 86_400)
    } else {
        (0, total_secs)
    };
    let hh = secs_in_day / 3600;
    let mm = (secs_in_day % 3600) / 60;
    let ss = secs_in_day % 60;

    let (y, m, d) = match system {
        DateSystem::Date1900 => {
            if whole_days + carry_day == 60 {
                (1900, 2, 29)
            } else {
                let adj = if whole_days + carry_day > 60 {
                    whole_days + carry_day - 25_569
                } else {
                    whole_days + carry_day - 25_568
                };
                civil_from_days(adj)
            }
        }
        DateSystem::Date1904 => {
            // 1904-01-01 is days_from_civil(1904, 1, 1) = -24107
            let epoch_days = whole_days + carry_day - 24_107;
            civil_from_days(epoch_days)
        }
    };
    Some((y, m, d, hh, mm, ss))
}

/// Convert civil date/time to Excel serial number.
pub fn datetime_to_serial(y: i64, m: u32, d: u32, hh: u32, mm: u32, ss: u32, system: DateSystem) -> f64 {
    let epoch_days = days_from_civil(y, m, d);
    let day_serial = match system {
        DateSystem::Date1900 => {
            let s = epoch_days + 25_569;
            // Dates before 1900-03-01 (epoch_days < -25509) shift by -1 for the 1900 leap bug.
            if s <= 60 {
                s - 1
            } else {
                s
            }
        }
        DateSystem::Date1904 => epoch_days + 24_107,
    };
    let frac = (hh as f64 * 3600.0 + mm as f64 * 60.0 + ss as f64) / 86_400.0;
    day_serial as f64 + frac
}

/// Map an Excel built-in numFmtId + optional custom format code to NumberFormat.
pub fn classify_excel_format(num_fmt_id: u32, code: Option<&str>) -> NumberFormat {
    if let Some(c) = code {
        let trimmed = c.trim();
        if !trimmed.is_empty() && trimmed.to_ascii_lowercase() != "general" {
            return classify_format_code(trimmed);
        }
    }
    match num_fmt_id {
        0 => NumberFormat::General,
        1 => NumberFormat::Number { decimals: 0, thousands: false },
        2 => NumberFormat::Number { decimals: 2, thousands: false },
        3 => NumberFormat::Number { decimals: 0, thousands: true },
        4 => NumberFormat::Number { decimals: 2, thousands: true },
        5 | 6 => NumberFormat::Currency { symbol: "$".into(), decimals: 0 },
        7 | 8 => NumberFormat::Currency { symbol: "$".into(), decimals: 2 },
        9 => NumberFormat::Percent { decimals: 0 },
        10 => NumberFormat::Percent { decimals: 2 },
        14..=17 => NumberFormat::Date,
        18..=21 | 45..=47 => NumberFormat::Time,
        22 => NumberFormat::DateTime,
        37 | 38 => NumberFormat::Number { decimals: 0, thousands: true },
        39 | 40 => NumberFormat::Number { decimals: 2, thousands: true },
        41 | 42 => NumberFormat::Currency { symbol: "$".into(), decimals: 0 },
        43 | 44 => NumberFormat::Currency { symbol: "$".into(), decimals: 2 },
        49 => NumberFormat::Text,
        _ => NumberFormat::General,
    }
}

/// Heuristic classifier for Excel custom format codes (e.g. `"$#,##0.00"`, `"yyyy-mm-dd"`, `"0.0%"`).
pub fn classify_format_code(raw: &str) -> NumberFormat {
    // Look only at the first (positive) section, ignoring quoted literals and bracketed tags.
    let first = raw.split(';').next().unwrap_or(raw);
    let mut cleaned = String::with_capacity(first.len());
    let mut quoted_currency: Option<String> = None;
    let mut in_quotes = false;
    let mut in_bracket = false;
    let mut cur_quote = String::new();
    let mut cur_bracket = String::new();
    let mut chars = first.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                in_quotes = false;
                if !cur_quote.is_empty() && cur_quote.chars().count() <= 4 && !cur_quote.chars().all(|c| c.is_ascii_whitespace()) {
                    if cur_quote.chars().any(|c| "$€£¥฿₹₩".contains(c)) {
                        quoted_currency = Some(cur_quote.trim().to_string());
                    }
                }
                cur_quote.clear();
            } else {
                cur_quote.push(ch);
            }
        } else if in_bracket {
            if ch == ']' {
                in_bracket = false;
                if let Some(rest) = cur_bracket.strip_prefix('$') {
                    let sym = rest.split('-').next().unwrap_or("").trim();
                    if !sym.is_empty() {
                        quoted_currency = Some(sym.to_string());
                    }
                }
                cur_bracket.clear();
            } else {
                cur_bracket.push(ch);
            }
        } else {
            match ch {
                '"' => in_quotes = true,
                '[' => in_bracket = true,
                '\\' | '_' => {
                    chars.next();
                }
                '*' => {
                    chars.next();
                }
                _ => cleaned.push(ch),
            }
        }
    }

    if cleaned.trim() == "@" {
        return NumberFormat::Text;
    }

    let lower = cleaned.to_ascii_lowercase();
    let has_date = lower.contains('y') || lower.contains('d');
    let has_time = lower.contains('h') || lower.contains('s');
    let has_m = lower.contains('m');

    if has_date && has_time {
        return NumberFormat::DateTime;
    }
    if has_date || (has_m && !cleaned.contains('#') && !cleaned.contains('0')) {
        return NumberFormat::Date;
    }
    if has_time {
        return NumberFormat::Time;
    }

    let decimals = cleaned
        .split_once('.')
        .map(|(_, frac)| {
            frac.chars()
                .take_while(|c| *c == '0' || *c == '#' || *c == '?')
                .count() as u8
        })
        .unwrap_or(0);

    if cleaned.contains('%') {
        return NumberFormat::Percent { decimals };
    }

    if let Some(sym) = quoted_currency {
        return NumberFormat::Currency { symbol: sym, decimals };
    }
    for sym in ['$', '€', '£', '¥', '฿', '₹', '₩'] {
        if cleaned.contains(sym) {
            return NumberFormat::Currency {
                symbol: sym.to_string(),
                decimals,
            };
        }
    }

    if cleaned.contains('0') || cleaned.contains('#') {
        let thousands = cleaned.contains(',');
        return NumberFormat::Number { decimals, thousands };
    }

    NumberFormat::Custom(raw.to_string())
}

/// Format a cell value for display in the grid, formula bar preview, search, filter, and CSV export.
pub fn format_value(val: &CellValue, fmt: &NumberFormat, date_system: DateSystem) -> String {
    match val {
        CellValue::Empty => String::new(),
        CellValue::Text(s) => s.to_string(),
        CellValue::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
        CellValue::Error(e) => e.as_str().to_string(),
        CellValue::Number(n) => format_number(*n, fmt, date_system),
    }
}

pub fn format_number(n: f64, fmt: &NumberFormat, date_system: DateSystem) -> String {
    if !n.is_finite() {
        return if n.is_nan() {
            CellError::Num.as_str().to_string()
        } else {
            CellError::Div0.as_str().to_string()
        };
    }
    // Avoid "-0" display artifact
    let n = if n == 0.0 { 0.0 } else { n };

    match fmt {
        NumberFormat::General | NumberFormat::Text | NumberFormat::Custom(_) => format_general_number(n),
        NumberFormat::Number { decimals, thousands } => {
            format_fixed(n, *decimals, *thousands)
        }
        NumberFormat::Currency { symbol, decimals } => {
            let neg = n < 0.0;
            let body = format_fixed(n.abs(), *decimals, true);
            if neg {
                format!("-{symbol}{body}")
            } else {
                format!("{symbol}{body}")
            }
        }
        NumberFormat::Percent { decimals } => {
            format!("{}%", format_fixed(n * 100.0, *decimals, false))
        }
        NumberFormat::Date => {
            if let Some((y, m, d, _, _, _)) = serial_to_datetime(n, date_system) {
                format!("{y:04}-{m:02}-{d:02}")
            } else {
                format_general_number(n)
            }
        }
        NumberFormat::DateTime => {
            if let Some((y, m, d, hh, mm, _)) = serial_to_datetime(n, date_system) {
                format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}")
            } else {
                format_general_number(n)
            }
        }
        NumberFormat::Time => {
            if let Some((_, _, _, hh, mm, ss)) = serial_to_datetime(n, date_system) {
                if ss == 0 {
                    format!("{hh:02}:{mm:02}")
                } else {
                    format!("{hh:02}:{mm:02}:{ss:02}")
                }
            } else {
                format_general_number(n)
            }
        }
    }
}

fn format_general_number(n: f64) -> String {
    let abs = n.abs();
    if abs == 0.0 {
        return "0".to_string();
    }
    if abs >= 1e12 || (abs > 0.0 && abs < 1e-6) {
        let s = format!("{n:.6e}");
        return s;
    }
    // Format with 10 significant decimal precision and trim trailing zeros to kill 0.30000000000000004.
    let s = if abs >= 1e6 {
        format!("{n:.4}")
    } else if abs >= 1e3 {
        format!("{n:.7}")
    } else {
        format!("{n:.10}")
    };
    if let Some((int_part, frac_part)) = s.split_once('.') {
        let trimmed = frac_part.trim_end_matches('0');
        if trimmed.is_empty() {
            int_part.to_string()
        } else {
            format!("{int_part}.{trimmed}")
        }
    } else {
        s
    }
}

fn format_fixed(n: f64, decimals: u8, thousands: bool) -> String {
    let d = (decimals as usize).min(12);
    let rounded = if n.abs() < 1e-13 { 0.0 } else { n };
    let s = format!("{rounded:.prec$}", prec = d);
    let (neg, body) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s.as_str()),
    };
    let (int_part, frac_part) = match body.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (body, None),
    };
    let int_out = if thousands {
        add_thousands_sep(int_part)
    } else {
        int_part.to_string()
    };
    let sign = if neg && !body.chars().all(|c| c == '0' || c == '.') {
        "-"
    } else {
        ""
    };
    match frac_part {
        Some(f) => format!("{sign}{int_out}.{f}"),
        None => format!("{sign}{int_out}"),
    }
}

fn add_thousands_sep(digits: &str) -> String {
    let len = digits.len();
    if len <= 3 {
        return digits.to_string();
    }
    let mut out = String::with_capacity(len + len / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Format raw cell value for editing in the inline editor / formula bar.
pub fn format_for_edit(val: &CellValue, formula: Option<&str>, fmt: &NumberFormat, date_system: DateSystem) -> String {
    if let Some(f) = formula {
        return if f.starts_with('=') {
            f.to_string()
        } else {
            format!("={f}")
        };
    }
    match val {
        CellValue::Empty => String::new(),
        CellValue::Text(s) => s.to_string(),
        CellValue::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
        CellValue::Error(e) => e.as_str().to_string(),
        CellValue::Number(n) => {
            if fmt.is_date_like() {
                format_number(*n, fmt, date_system)
            } else {
                format_general_number(*n)
            }
        }
    }
}

/// Try to parse an ISO date or date-time string into (Excel serial, NumberFormat).
pub fn parse_date_string(s: &str, date_system: DateSystem) -> Option<(f64, NumberFormat)> {
    let trimmed = s.trim();
    // YYYY-MM-DD or YYYY/MM/DD with optional HH:MM[:SS]
    let (date_part, time_part) = match trimmed.split_once(' ').or_else(|| trimmed.split_once('T')) {
        Some((d, t)) => (d, Some(t.trim())),
        None => (trimmed, None),
    };
    let sep = if date_part.contains('-') {
        '-'
    } else if date_part.contains('/') {
        '/'
    } else {
        return None;
    };
    let parts: Vec<&str> = date_part.split(sep).collect();
    if parts.len() != 3 {
        return None;
    }
    if parts[0].len() != 4 || parts[1].len() > 2 || parts[2].len() > 2 {
        return None;
    }
    let y: i64 = parts[0].parse().ok()?;
    let m: u32 = parts[1].parse().ok()?;
    let d: u32 = parts[2].parse().ok()?;
    if !is_valid_date(y, m, d) {
        return None;
    }
    if let Some(tp) = time_part {
        let tp = tp.trim_end_matches('Z');
        let tparts: Vec<&str> = tp.split(':').collect();
        if tparts.len() < 2 || tparts.len() > 3 {
            return None;
        }
        let hh: u32 = tparts[0].parse().ok()?;
        let mm: u32 = tparts[1].parse().ok()?;
        let ss: u32 = if tparts.len() == 3 {
            tparts[2].split('.').next()?.parse().ok()?
        } else {
            0
        };
        if hh > 23 || mm > 59 || ss > 59 {
            return None;
        }
        Some((datetime_to_serial(y, m, d, hh, mm, ss, date_system), NumberFormat::DateTime))
    } else {
        Some((datetime_to_serial(y, m, d, 0, 0, 0, date_system), NumberFormat::Date))
    }
}

/// Loose numeric parsing for filtering/sorting (accepts currency symbols, commas, `%`).
pub fn parse_numeric_loose(s: &str) -> Option<f64> {
    let mut t = s.trim();
    if t.is_empty() {
        return None;
    }
    let mut neg = false;
    // Accounting negative: (1,234.56)
    if let Some(inner) = t.strip_prefix('(').and_then(|x| x.strip_suffix(')')) {
        neg = true;
        t = inner.trim();
    }
    if let Some(rest) = t.strip_prefix('-') {
        neg = !neg;
        t = rest.trim();
    } else if let Some(rest) = t.strip_prefix('+') {
        t = rest.trim();
    }
    // Strip leading currency symbols
    for sym in ["USD", "EUR", "GBP", "THB", "$", "€", "£", "¥", "฿", "₹", "₩"] {
        if let Some(rest) = t.strip_prefix(sym) {
            t = rest.trim();
            break;
        }
    }
    let mut is_pct = false;
    if let Some(rest) = t.strip_suffix('%') {
        is_pct = true;
        t = rest.trim();
    }
    if t.is_empty() {
        return None;
    }
    let cleaned: String = t.chars().filter(|&c| c != ',').collect();
    // Ensure valid float syntax (reject "inf", "nan", etc.)
    if !cleaned.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let lower = cleaned.to_ascii_lowercase();
    if lower.contains("inf") || lower.contains("nan") {
        return None;
    }
    let mut v: f64 = cleaned.parse().ok()?;
    if !v.is_finite() {
        return None;
    }
    if neg {
        v = -v;
    }
    if is_pct {
        v /= 100.0;
    }
    Some(v)
}

/// Parse user-entered text (typed in cell, formula bar, or imported from CSV) into
/// `(CellValue, Option<formula>, Option<inferred_format>)`.
pub fn parse_user_input(raw: &str, date_system: DateSystem) -> (CellValue, Option<String>, Option<NumberFormat>) {
    if raw.is_empty() {
        return (CellValue::Empty, None, None);
    }
    // Explicit text escape with leading apostrophe
    if let Some(text) = raw.strip_prefix('\'') {
        return (CellValue::Text(text.into()), None, Some(NumberFormat::Text));
    }
    // Formula
    if raw.starts_with('=') && raw.len() > 1 {
        return (CellValue::Empty, Some(raw.to_string()), None);
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (CellValue::Text(raw.into()), None, None);
    }
    // Errors
    if let Some(err) = CellError::parse(trimmed) {
        return (CellValue::Error(err), None, None);
    }
    // Booleans
    if trimmed.eq_ignore_ascii_case("true") {
        return (CellValue::Bool(true), None, None);
    }
    if trimmed.eq_ignore_ascii_case("false") {
        return (CellValue::Bool(false), None, None);
    }
    // Preserve leading-zero identifiers like "00123", "0812345678", "01234"
    let digits_only = trimmed.bytes().all(|b| b.is_ascii_digit());
    if digits_only && trimmed.len() > 1 && trimmed.starts_with('0') {
        return (CellValue::Text(trimmed.into()), None, None);
    }
    // ISO date/datetime
    if let Some((serial, fmt)) = parse_date_string(trimmed, date_system) {
        return (CellValue::Number(serial), None, Some(fmt));
    }
    // Currency input like "$1,234.56" or "-€50.00"
    if let Some((num, sym, decimals)) = parse_currency_strict(trimmed) {
        return (
            CellValue::Number(num),
            None,
            Some(NumberFormat::Currency { symbol: sym, decimals }),
        );
    }
    // Percent input like "12.5%"
    if let Some(rest) = trimmed.strip_suffix('%') {
        let cleaned = rest.trim().replace(',', "");
        if let Ok(v) = cleaned.parse::<f64>()
            && v.is_finite()
            && !cleaned.to_ascii_lowercase().contains("inf")
            && !cleaned.to_ascii_lowercase().contains("nan")
        {
            let decimals = cleaned
                .split_once('.')
                .map(|(_, f)| f.len().min(6) as u8)
                .unwrap_or(0);
            return (CellValue::Number(v / 100.0), None, Some(NumberFormat::Percent { decimals }));
        }
    }
    // Plain number (optionally with valid comma thousands separators)
    if let Some(v) = parse_plain_number(trimmed) {
        return (CellValue::Number(v), None, None);
    }
    (CellValue::Text(raw.into()), None, None)
}

fn parse_currency_strict(s: &str) -> Option<(f64, String, u8)> {
    let mut t = s.trim();
    let mut neg = false;
    if let Some(rest) = t.strip_prefix('-') {
        neg = true;
        t = rest.trim();
    }
    let mut matched_sym = None;
    for sym in ["$", "€", "£", "¥", "฿", "₹", "₩"] {
        if let Some(rest) = t.strip_prefix(sym) {
            matched_sym = Some(sym.to_string());
            t = rest.trim();
            break;
        }
    }
    let sym = matched_sym?;
    if let Some(rest) = t.strip_prefix('-') {
        neg = !neg;
        t = rest.trim();
    }
    let v = parse_plain_number(t)?;
    let decimals = t
        .split_once('.')
        .map(|(_, f)| f.len().min(6) as u8)
        .unwrap_or(0);
    Some((if neg { -v } else { v }, sym, decimals))
}

pub fn parse_plain_number(s: &str) -> Option<f64> {
    if s.is_empty() {
        return None;
    }
    let unsigned = s.strip_prefix('-').or_else(|| s.strip_prefix('+')).unwrap_or(s);
    if unsigned.is_empty() {
        return None;
    }
    // Reject absurdly long digit strings (e.g., credit card numbers or IDs > 15 digits) as text
    if unsigned.bytes().all(|b| b.is_ascii_digit()) {
        if unsigned.len() > 15 || (unsigned.len() > 1 && unsigned.starts_with('0')) {
            return None;
        }
    }
    // Validate comma grouping if commas are present (e.g., 1,234,567.89)
    let cleaned = if unsigned.contains(',') {
        let int_part = unsigned.split('.').next().unwrap_or(unsigned);
        let groups: Vec<&str> = int_part.split(',').collect();
        if groups.len() < 2 || groups[0].is_empty() || groups[0].len() > 3 {
            return None;
        }
        if !groups[0].bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        for g in &groups[1..] {
            if g.len() != 3 || !g.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
        }
        s.replace(',', "")
    } else {
        s.to_string()
    };
    let lower = cleaned.to_ascii_lowercase();
    if lower.contains("inf") || lower.contains("nan") || lower.contains('_') {
        return None;
    }
    let v: f64 = cleaned.parse().ok()?;
    if v.is_finite() { Some(v) } else { None }
}

/// Natural-ish value parser specifically for CSV import: preserves existing numeric/date text faithfully
/// while turning clean numbers, booleans, ISO dates into native values without unexpected format surprises.
pub fn parse_csv_field(raw: &str, date_system: DateSystem) -> (CellValue, Option<String>, Option<NumberFormat>) {
    if raw.is_empty() {
        return (CellValue::Empty, None, None);
    }
    // Avoid interpreting random prose starting with '=' unless it looks intentional? Wait: preserve CSV formulas
    // only if requested; actually standard spreadsheet apps treat leading '=' carefully or preserve text.
    // Let's check: keep formulas starting with '=' if user opens a CSV they exported? Wait — in CSV imports,
    // treating `=SUM(...)` as text unless edited is safer against CSV formula injection AND preserves exact data,
    // EXCEPT let's parse numbers, booleans, currency, percentages, and ISO dates cleanly!
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (CellValue::Text(raw.into()), None, None);
    }
    if trimmed.eq_ignore_ascii_case("true") {
        return (CellValue::Bool(true), None, None);
    }
    if trimmed.eq_ignore_ascii_case("false") {
        return (CellValue::Bool(false), None, None);
    }
    if let Some(err) = CellError::parse(trimmed) {
        return (CellValue::Error(err), None, None);
    }
    if let Some((serial, fmt)) = parse_date_string(trimmed, date_system) {
        return (CellValue::Number(serial), None, Some(fmt));
    }
    if let Some((num, sym, decimals)) = parse_currency_strict(trimmed) {
        return (
            CellValue::Number(num),
            None,
            Some(NumberFormat::Currency { symbol: sym, decimals }),
        );
    }
    if let Some(rest) = trimmed.strip_suffix('%') {
        let cleaned = rest.trim().replace(',', "");
        if let Ok(v) = cleaned.parse::<f64>()
            && v.is_finite()
            && !cleaned.to_ascii_lowercase().contains("inf")
            && !cleaned.to_ascii_lowercase().contains("nan")
        {
            let decimals = cleaned
                .split_once('.')
                .map(|(_, f)| f.len().min(6) as u8)
                .unwrap_or(0);
            return (CellValue::Number(v / 100.0), None, Some(NumberFormat::Percent { decimals }));
        }
    }
    if let Some(v) = parse_plain_number(trimmed) {
        return (CellValue::Number(v), None, None);
    }
    (CellValue::Text(raw.into()), None, None)
}
