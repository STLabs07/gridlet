use std::path::Path;
use std::process::Command;

use serde::Deserialize;

use crate::model::{CellError, CellValue, NumberFormat, Sheet, Workbook};

use super::IoError;

const XLRD_SCRIPT: &str = r##"
import json, sys, xlrd
wb = xlrd.open_workbook(sys.argv[1])
sheets = []
for name in wb.sheet_names():
    sh = wb.sheet_by_name(name)
    rows = []
    for r in range(sh.nrows):
        row = []
        for c in range(sh.ncols):
            ctype = sh.cell_type(r, c)
            val = sh.cell_value(r, c)
            if ctype == xlrd.XL_CELL_EMPTY or ctype == xlrd.XL_CELL_BLANK:
                row.append(None)
            elif ctype == xlrd.XL_CELL_TEXT:
                row.append({"t": "s", "v": str(val)})
            elif ctype == xlrd.XL_CELL_NUMBER:
                row.append({"t": "n", "v": float(val)})
            elif ctype == xlrd.XL_CELL_DATE:
                row.append({"t": "d", "v": float(val)})
            elif ctype == xlrd.XL_CELL_BOOLEAN:
                row.append({"t": "b", "v": bool(val)})
            elif ctype == xlrd.XL_CELL_ERROR:
                err_map = {0:"#NULL!", 7:"#DIV/0!", 15:"#VALUE!", 23:"#REF!", 29:"#NAME?", 36:"#NUM!", 42:"#N/A"}
                row.append({"t": "e", "v": err_map.get(int(val), "#VALUE!")})
            else:
                row.append({"t": "s", "v": str(val)})
        rows.append(row)
    sheets.append({"name": name, "rows": rows})
print(json.dumps({"datemode": wb.datemode, "sheets": sheets}, ensure_ascii=False))
"##;

#[derive(Deserialize)]
struct XlsPayload {
    datemode: i32,
    sheets: Vec<XlsSheet>,
}

#[derive(Deserialize)]
struct XlsSheet {
    name: String,
    rows: Vec<Vec<Option<XlsCell>>>,
}

#[derive(Deserialize)]
struct XlsCell {
    t: String,
    v: serde_json::Value,
}

/// Read legacy binary `.xls` (BIFF8) using system `python3` + `xlrd` when available.
pub fn read_xls_file(path: &Path) -> Result<Workbook, IoError> {
    let output = Command::new("python3")
        .arg("-c")
        .arg(XLRD_SCRIPT)
        .arg(path)
        .output()
        .map_err(|e| {
            IoError::Unsupported(format!(
                "Cannot read legacy .xls file (python3 unavailable: {e}). Save as .xlsx or .csv instead."
            ))
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("No module named 'xlrd'") {
            return Err(IoError::Unsupported(
                "Reading legacy .xls files requires python3-xlrd. Install it or convert the file to .xlsx / .csv."
                    .into(),
            ));
        }
        return Err(IoError::Corrupt(format!(
            "Failed to parse .xls file: {}",
            stderr.lines().last().unwrap_or("unknown error")
        )));
    }

    let payload: XlsPayload = serde_json::from_slice(&output.stdout)
        .map_err(|e| IoError::Corrupt(format!("Invalid .xls bridge output: {e}")))?;

    let mut wb = Workbook::new_blank();
    wb.path = Some(path.to_path_buf());
    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
        wb.title = stem.to_string();
    }
    wb.date_system = if payload.datemode == 1 {
        crate::model::DateSystem::Date1904
    } else {
        crate::model::DateSystem::Date1900
    };

    let mut sheets = Vec::with_capacity(payload.sheets.len());
    for xs in payload.sheets {
        let mut sheet = Sheet::new(xs.name);
        for (r, row) in xs.rows.into_iter().enumerate() {
            for (c, cell_opt) in row.into_iter().enumerate() {
                let Some(cell) = cell_opt else {
                    continue;
                };
                match cell.t.as_str() {
                    "s" => {
                        if let Some(s) = cell.v.as_str()
                            && !s.is_empty()
                        {
                            sheet.set_value(r, c, CellValue::Text(s.into()));
                        }
                    }
                    "n" => {
                        if let Some(n) = cell.v.as_f64() {
                            sheet.set_value(r, c, CellValue::Number(n));
                        }
                    }
                    "d" => {
                        if let Some(n) = cell.v.as_f64() {
                            sheet.set_value(r, c, CellValue::Number(n));
                            let mut st = sheet.get_style(r, c).clone();
                            st.num_fmt = if n.fract().abs() > 1e-6 {
                                NumberFormat::DateTime
                            } else {
                                NumberFormat::Date
                            };
                            sheet.set_style(r, c, st);
                        }
                    }
                    "b" => {
                        if let Some(b) = cell.v.as_bool() {
                            sheet.set_value(r, c, CellValue::Bool(b));
                        }
                    }
                    "e" => {
                        let e = cell
                            .v
                            .as_str()
                            .and_then(CellError::parse)
                            .unwrap_or(CellError::Value);
                        sheet.set_value(r, c, CellValue::Error(e));
                    }
                    _ => {}
                }
            }
        }
        sheet.trim_trailing_empty_rows();
        sheet.recompute_max_col();
        sheets.push(sheet);
    }
    if sheets.is_empty() {
        sheets.push(Sheet::new("Sheet1"));
    }
    wb.sheets = sheets;
    Ok(wb)
}
