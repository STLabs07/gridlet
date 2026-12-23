use std::path::Path;

use crate::model::format::{format_value, parse_date_string};
use crate::model::{CellValue, NumberFormat, Sheet, Workbook};

use super::IoError;
use super::xml::{XmlEvent, XmlReader, escape_xml, get_attr, local_name};
use super::zip::{ZipReader, ZipWriter};

const MAX_REPEAT_EXPAND: usize = 5000;

/// Read OpenDocument Spreadsheet (`.ods`) bytes into a `Workbook`.
pub fn read_ods_bytes(bytes: &[u8], path: Option<&Path>) -> Result<Workbook, IoError> {
    let zip = ZipReader::open(bytes)?;
    let content = zip
        .read_entry_string("content.xml")?
        .ok_or_else(|| IoError::Corrupt("Missing content.xml in ODS archive".into()))?;

    let mut wb = Workbook::new_blank();
    if let Some(p) = path {
        wb.path = Some(p.to_path_buf());
        if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
            wb.title = stem.to_string();
        }
    }
    let mut sheets = Vec::new();
    let mut reader = XmlReader::new(&content);

    let mut cur_sheet: Option<Sheet> = None;
    let mut cur_row: Vec<CellValue> = Vec::new();
    let mut row_repeat: usize = 1;
    let mut cur_col_repeat: usize = 1;
    let mut in_cell = false;
    let mut in_p = false;
    let mut cell_vtype = String::new();
    let mut cell_val_attr = String::new();
    let mut cell_date_attr = String::new();
    let mut cell_bool_attr = String::new();
    let mut cell_currency_attr = String::new();
    let mut cell_formula = String::new();
    let mut cell_text = String::new();
    let mut cell_has_p = false;
    let mut pending_formulas: Vec<(usize, String)> = Vec::new();

    while let Some(ev) = reader.next_event()? {
        match ev {
            XmlEvent::Start { name, raw_attrs, empty } => match local_name(name) {
                "table" => {
                    let sname = get_attr(raw_attrs, "name")
                        .map(|c| c.into_owned())
                        .unwrap_or_else(|| format!("Sheet{}", sheets.len() + 1));
                    cur_sheet = Some(Sheet::new(sname));
                    if empty {
                        sheets.push(cur_sheet.take().unwrap());
                    }
                }
                "table-row" if cur_sheet.is_some() => {
                    cur_row.clear();
                    pending_formulas.clear();
                    row_repeat = get_attr(raw_attrs, "number-rows-repeated")
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(1)
                        .clamp(1, MAX_REPEAT_EXPAND);
                }
                "table-cell" | "covered-table-cell" if cur_sheet.is_some() => {
                    cur_col_repeat = get_attr(raw_attrs, "number-columns-repeated")
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(1)
                        .min(MAX_REPEAT_EXPAND);
                    cell_vtype = get_attr(raw_attrs, "value-type")
                        .map(|s| s.into_owned())
                        .unwrap_or_default();
                    cell_val_attr = get_attr(raw_attrs, "value")
                        .map(|s| s.into_owned())
                        .unwrap_or_default();
                    cell_date_attr = get_attr(raw_attrs, "date-value")
                        .map(|s| s.into_owned())
                        .unwrap_or_default();
                    cell_bool_attr = get_attr(raw_attrs, "boolean-value")
                        .map(|s| s.into_owned())
                        .unwrap_or_default();
                    cell_currency_attr = get_attr(raw_attrs, "currency")
                        .map(|s| s.into_owned())
                        .unwrap_or_default();
                    cell_formula = get_attr(raw_attrs, "formula")
                        .map(|s| s.into_owned())
                        .unwrap_or_default();
                    cell_text.clear();
                    cell_has_p = false;

                    if empty {
                        // Avoid pushing huge runs of trailing empty cells.
                        if cell_vtype.is_empty() && cell_formula.is_empty() && cur_col_repeat > 50 {
                            // Leave untouched; real non-empty cells later won't follow trailing blanks.
                        } else {
                            let val = ods_cell_value(&cell_vtype, &cell_val_attr, &cell_date_attr, &cell_bool_attr, "");
                            let rep = if val.is_empty() && cell_formula.is_empty() {
                                cur_col_repeat
                            } else {
                                cur_col_repeat.min(500)
                            };
                            for _ in 0..rep {
                                cur_row.push(val.clone());
                            }
                        }
                    } else {
                        in_cell = true;
                    }
                }
                "p" if in_cell => {
                    if cell_has_p {
                        cell_text.push('\n');
                    }
                    cell_has_p = true;
                    if !empty {
                        in_p = true;
                    }
                }
                "s" if in_p => {
                    let c = get_attr(raw_attrs, "c")
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(1)
                        .min(100);
                    for _ in 0..c {
                        cell_text.push(' ');
                    }
                }
                "tab" if in_p => cell_text.push('\t'),
                "line-break" if in_p => cell_text.push('\n'),
                _ => {}
            },
            XmlEvent::Text(t) if in_p => {
                cell_text.push_str(&t);
            }
            XmlEvent::End { name } => match local_name(name) {
                "p" => in_p = false,
                "table-cell" | "covered-table-cell" if in_cell => {
                    in_cell = false;
                    in_p = false;
                    let val = ods_cell_value(&cell_vtype, &cell_val_attr, &cell_date_attr, &cell_bool_attr, &cell_text);
                    if !val.is_empty() || !cell_formula.is_empty() || cur_col_repeat <= 50 {
                        let start_c = cur_row.len();
                        let rep = cur_col_repeat.min(500);
                        let fmt = match cell_vtype.as_str() {
                            "percentage" => Some(NumberFormat::Percent { decimals: 2 }),
                            "date" => Some(if cell_date_attr.contains('T') {
                                NumberFormat::DateTime
                            } else {
                                NumberFormat::Date
                            }),
                            "currency" => {
                                let sym = match cell_currency_attr.as_str() {
                                    "EUR" => "€",
                                    "GBP" => "£",
                                    "JPY" => "¥",
                                    "THB" => "฿",
                                    _ => "$",
                                };
                                Some(NumberFormat::Currency { symbol: sym.into(), decimals: 2 })
                            }
                            _ => None,
                        };
                        for k in 0..rep {
                            let c = start_c + k;
                            if let Some(ref f) = fmt
                                && let Some(s) = cur_sheet.as_mut()
                            {
                                let r = s.rows.len();
                                let mut st = s.get_style(r, c).clone();
                                st.num_fmt = f.clone();
                                s.set_style(r, c, st);
                            }
                            if !cell_formula.is_empty() {
                                let clean_f = strip_ods_formula(&cell_formula);
                                pending_formulas.push((c, clean_f));
                            }
                            cur_row.push(val.clone());
                        }
                    }
                }
                "table-row" => {
                    if let Some(s) = cur_sheet.as_mut() {
                        // Trim trailing empties in this row
                        while cur_row.last().is_some_and(CellValue::is_empty) {
                            cur_row.pop();
                        }
                        if cur_row.is_empty() && pending_formulas.is_empty() {
                            // Only emit empty rows if repeated reasonably (skip LibreOffice's 1,048,500 tail rows!)
                            if row_repeat < 50 {
                                for _ in 0..row_repeat {
                                    s.rows.push(Vec::new());
                                }
                            }
                        } else {
                            let rep = row_repeat.min(500);
                            for _ in 0..rep {
                                let r = s.rows.len();
                                if cur_row.len() > s.max_col {
                                    s.max_col = cur_row.len();
                                }
                                for (c, f) in &pending_formulas {
                                    s.set_formula(r, *c, Some(f.clone()));
                                }
                                s.rows.push(cur_row.clone());
                            }
                        }
                    }
                    cur_row.clear();
                    pending_formulas.clear();
                }
                "table" => {
                    if let Some(mut s) = cur_sheet.take() {
                        s.trim_trailing_empty_rows();
                        s.recompute_max_col();
                        sheets.push(s);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    if sheets.is_empty() {
        sheets.push(Sheet::new("Sheet1"));
    }
    wb.sheets = sheets;
    crate::formula::recalculate_on_load(&mut wb);
    Ok(wb)
}

fn ods_cell_value(vtype: &str, val_attr: &str, date_attr: &str, bool_attr: &str, text: &str) -> CellValue {
    match vtype {
        "float" | "percentage" | "currency" => {
            if let Ok(n) = val_attr.trim().parse::<f64>() {
                CellValue::Number(n)
            } else if !text.is_empty() {
                CellValue::Text(text.into())
            } else {
                CellValue::Empty
            }
        }
        "boolean" => CellValue::Bool(bool_attr.eq_ignore_ascii_case("true")),
        "date" => {
            if let Some((serial, _)) = parse_date_string(date_attr, crate::model::DateSystem::Date1900) {
                CellValue::Number(serial)
            } else if !text.is_empty() {
                CellValue::Text(text.into())
            } else {
                CellValue::Empty
            }
        }
        _ => {
            if text.is_empty() {
                CellValue::Empty
            } else {
                CellValue::Text(text.into())
            }
        }
    }
}

/// Convert OpenFormula `of:=SUM([.A1:.A5])` into standard Excel-style `=SUM(A1:A5)`.
fn strip_ods_formula(raw: &str) -> String {
    let body = raw
        .strip_prefix("of:=")
        .or_else(|| raw.strip_prefix('='))
        .unwrap_or(raw);
    let mut out = String::with_capacity(body.len() + 1);
    out.push('=');
    let mut in_bracket = false;
    for ch in body.chars() {
        match ch {
            '[' => in_bracket = true,
            ']' => in_bracket = false,
            '.' if in_bracket => {}
            ';' if !in_bracket => out.push(','),
            c => out.push(c),
        }
    }
    out
}

/// Write a `Workbook` to clean OpenDocument Spreadsheet (`.ods`) bytes.
pub fn write_ods_bytes(wb: &Workbook) -> Result<Vec<u8>, IoError> {
    let mut zip = ZipWriter::new();
    // ODF specification requires `mimetype` stored uncompressed as the very first entry!
    zip.add_stored("mimetype", b"application/vnd.oasis.opendocument.spreadsheet")?;

    let manifest = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
        <manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" manifest:version=\"1.2\">\
        <manifest:file-entry manifest:full-path=\"/\" manifest:version=\"1.2\" manifest:media-type=\"application/vnd.oasis.opendocument.spreadsheet\"/>\
        <manifest:file-entry manifest:full-path=\"content.xml\" manifest:media-type=\"text/xml\"/>\
        </manifest:manifest>";
    zip.add_deflated("META-INF/manifest.xml", manifest.as_bytes())?;

    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
        <office:document-content \
        xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" \
        xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" \
        xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" \
        office:version=\"1.2\">\
        <office:body><office:spreadsheet>",
    );
    for sheet in &wb.sheets {
        xml.push_str(&format!("<table:table table:name=\"{}\">", escape_xml(&sheet.name)));
        let (used_r, used_c) = sheet.used_bounds();
        for r in 0..used_r {
            xml.push_str("<table:table-row>");
            for c in 0..used_c {
                let val = sheet.get_value(r, c);
                let style = sheet.get_style(r, c);
                let text = format_value(val, &style.num_fmt, wb.date_system);
                match val {
                    CellValue::Empty => {
                        xml.push_str("<table:table-cell/>");
                    }
                    CellValue::Number(n) if n.is_finite() => {
                        if style.num_fmt.is_date_like() {
                            xml.push_str(&format!(
                                "<table:table-cell office:value-type=\"date\" office:date-value=\"{}\"><text:p>{}</text:p></table:table-cell>",
                                escape_xml(&text.replace(' ', "T")),
                                escape_xml(&text)
                            ));
                        } else {
                            xml.push_str(&format!(
                                "<table:table-cell office:value-type=\"float\" office:value=\"{n}\"><text:p>{}</text:p></table:table-cell>",
                                escape_xml(&text)
                            ));
                        }
                    }
                    CellValue::Bool(b) => {
                        let bv = if *b { "true" } else { "false" };
                        xml.push_str(&format!(
                            "<table:table-cell office:value-type=\"boolean\" office:boolean-value=\"{bv}\"><text:p>{text}</text:p></table:table-cell>"
                        ));
                    }
                    _ => {
                        xml.push_str(&format!(
                            "<table:table-cell office:value-type=\"string\"><text:p>{}</text:p></table:table-cell>",
                            escape_xml(&text)
                        ));
                    }
                }
            }
            xml.push_str("</table:table-row>");
        }
        xml.push_str("</table:table>");
    }
    xml.push_str("</office:spreadsheet></office:body></office:document-content>");
    zip.add_deflated("content.xml", xml.as_bytes())?;
    zip.finish()
}
