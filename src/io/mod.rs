pub mod csv_io;
pub mod ods;
pub mod recent;
pub mod xls;
pub mod xml;
pub mod xlsx;
pub mod zip;

use std::io::Write;
use std::path::Path;

use thiserror::Error;

use crate::model::Workbook;

#[derive(Debug, Error)]
pub enum IoError {
    #[error("I/O error: {0}")]
    Io(String),
    #[error("Invalid or corrupted file: {0}")]
    Corrupt(String),
    #[error("Unsupported format: {0}")]
    Unsupported(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileFormat {
    Csv,
    Tsv,
    Psv,
    Xlsx,
    Ods,
    Xls,
}

impl FileFormat {
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "csv" => Some(FileFormat::Csv),
            "tsv" | "tab" => Some(FileFormat::Tsv),
            "psv" => Some(FileFormat::Psv),
            "xlsx" | "xlsm" | "xltx" | "xltm" => Some(FileFormat::Xlsx),
            "ods" => Some(FileFormat::Ods),
            "xls" => Some(FileFormat::Xls),
            _ => None,
        }
    }

    pub fn is_lossless_workbook(self) -> bool {
        matches!(self, FileFormat::Xlsx | FileFormat::Ods)
    }
}

/// Detect file format from magic bytes first (handles misnamed files exported by banks/WPS!),
/// then fall back to extension.
pub fn detect_format(bytes: &[u8], path: &Path) -> FileFormat {
    // ZIP archive: XLSX or ODS
    if bytes.len() >= 4 && bytes[0..4] == [0x50, 0x4b, 0x03, 0x04] {
        if let Ok(z) = zip::ZipReader::open(bytes) {
            if z.contains("xl/workbook.xml") {
                return FileFormat::Xlsx;
            }
            if z.contains("content.xml") && z.contains("META-INF/manifest.xml") {
                return FileFormat::Ods;
            }
        }
        return match FileFormat::from_path(path) {
            Some(FileFormat::Ods) => FileFormat::Ods,
            _ => FileFormat::Xlsx,
        };
    }
    // OLE2 compound binary document: legacy .xls
    if bytes.len() >= 8 && bytes[0..8] == [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1] {
        return FileFormat::Xls;
    }
    match FileFormat::from_path(path) {
        Some(FileFormat::Tsv) => FileFormat::Tsv,
        Some(FileFormat::Psv) => FileFormat::Psv,
        Some(FileFormat::Csv) => FileFormat::Csv,
        // Misnamed .xls / .xlsx that is actually plain delimited text (very common!)
        _ => FileFormat::Csv,
    }
}

/// Open any supported spreadsheet file safely (`.csv`, `.tsv`, `.psv`, `.txt`, `.xlsx`, `.xlsm`, `.ods`, `.xls`).
pub fn load_workbook(path: &Path) -> Result<Workbook, IoError> {
    let bytes = std::fs::read(path).map_err(|e| IoError::Io(format!("Could not read '{}': {e}", path.display())))?;
    if bytes.is_empty() {
        let mut wb = Workbook::new_blank();
        wb.path = Some(path.to_path_buf());
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            wb.title = stem.to_string();
        }
        return Ok(wb);
    }

    let fmt = detect_format(&bytes, path);
    let sheet_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Sheet1");

    let mut wb = match fmt {
        FileFormat::Xlsx => xlsx::read_xlsx_bytes(&bytes, Some(path))?,
        FileFormat::Ods => ods::read_ods_bytes(&bytes, Some(path))?,
        FileFormat::Xls => xls::read_xls_file(path)?,
        FileFormat::Tsv => csv_io::read_csv_bytes(&bytes, Some(path), sheet_name, Some(b'\t')),
        FileFormat::Psv => csv_io::read_csv_bytes(&bytes, Some(path), sheet_name, Some(b'|')),
        FileFormat::Csv => csv_io::read_csv_bytes(&bytes, Some(path), sheet_name, None),
    };
    wb.dirty = false;
    Ok(wb)
}

/// Save workbook atomically (write temp file in same directory -> sync -> rename) so crashes never corrupt files!
pub fn save_workbook(wb: &Workbook, path: &Path, visible_only: bool) -> Result<(), IoError> {
    let fmt = FileFormat::from_path(path).unwrap_or(FileFormat::Xlsx);
    let data = match fmt {
        FileFormat::Xlsx => {
            if visible_only {
                let filtered = build_filtered_workbook_copy(wb);
                xlsx::write_xlsx_bytes(&filtered)?
            } else {
                xlsx::write_xlsx_bytes(wb)?
            }
        }
        FileFormat::Ods => {
            if visible_only {
                let filtered = build_filtered_workbook_copy(wb);
                ods::write_ods_bytes(&filtered)?
            } else {
                ods::write_ods_bytes(wb)?
            }
        }
        FileFormat::Csv => csv_io::write_csv_bytes(wb, wb.active_sheet, b',', visible_only)?,
        FileFormat::Tsv => csv_io::write_csv_bytes(wb, wb.active_sheet, b'\t', visible_only)?,
        FileFormat::Psv => csv_io::write_csv_bytes(wb, wb.active_sheet, b'|', visible_only)?,
        FileFormat::Xls => {
            return Err(IoError::Unsupported(
                "Saving directly to legacy .xls is not supported. Please save as .xlsx, .ods, or .csv.".into(),
            ));
        }
    };
    atomic_write(path, &data)
}

/// Write bytes atomically: write sibling temp file, fsync, then rename over target.
pub fn atomic_write(path: &Path, data: &[u8]) -> Result<(), IoError> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("gridlet_out");
    let pid = std::process::id();
    let tmp_path = parent.join(format!(".{fname}.{pid}.gridlet.tmp"));

    let write_res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp_path)?;
        f.write_all(data)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(IoError::Io(format!("Failed writing '{}': {e}", path.display())));
    }
    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(IoError::Io(format!("Failed saving '{}': {e}", path.display())));
    }
    Ok(())
}

fn build_filtered_workbook_copy(wb: &Workbook) -> Workbook {
    let mut copy = wb.clone();
    let sheet = copy.active_mut();
    let vis_rows = sheet.build_view_rows(false);
    let mut new_rows = Vec::with_capacity(vis_rows.len());
    let mut new_styles = std::collections::HashMap::new();
    for (dst_r, src_r) in vis_rows.into_iter().enumerate() {
        let rv = sheet.rows.get(src_r).cloned().unwrap_or_default();
        new_rows.push(rv);
        for (&(r, c), &sid) in &sheet.styles {
            if r == src_r {
                new_styles.insert((dst_r, c), sid);
            }
        }
    }
    sheet.rows = new_rows;
    sheet.styles = new_styles;
    // Drop formulas in filtered snapshot so compacted rows preserve exact displayed/computed values
    // instead of referencing shifted/deleted source row numbers when opened in Excel/LibreOffice.
    sheet.formulas.clear();
    sheet.filter = None;
    sheet.quick_filter.clear();
    sheet.visible_rows = None;
    sheet.hidden_rows.clear();
    sheet.recompute_max_col();
    copy
}
