use std::collections::HashMap;
use std::path::Path;

use crate::filter::FilterState;
use crate::model::address::{RangeAddr, col_to_letters, parse_cell_ref_fast};
use crate::model::format::{classify_excel_format, parse_date_string};
use crate::model::{
    Borders, CellError, CellStyle, CellValue, DateSystem, HAlign, Rgb, Sheet,
    VAlign, Workbook,
};

use super::IoError;
use super::xml::{XmlEvent, XmlReader, escape_xml, get_attr, local_name, unescape_excel_x};
use super::zip::{ZipReader, ZipWriter, normalize_zip_path};

pub fn read_xlsx_bytes(bytes: &[u8], path: Option<&Path>) -> Result<Workbook, IoError> {
    let zip = ZipReader::open(bytes)?;

    let wb_xml = zip
        .read_entry_string("xl/workbook.xml")?
        .ok_or_else(|| IoError::Corrupt("Missing xl/workbook.xml in XLSX archive".into()))?;
    let rels_xml = zip
        .read_entry_string("xl/_rels/workbook.xml.rels")?
        .unwrap_or_default();

    let rels = parse_rels(&rels_xml)?;
    let (sheet_metas, date_system) = parse_workbook_xml(&wb_xml)?;
    if sheet_metas.is_empty() {
        return Err(IoError::Corrupt("XLSX workbook contains no sheets".into()));
    }

    let shared_strings = match zip.read_entry_string("xl/sharedStrings.xml")? {
        Some(xml) => parse_shared_strings(&xml)?,
        None => Vec::new(),
    };

    let cell_styles = match zip.read_entry_string("xl/styles.xml")? {
        Some(xml) => parse_styles_xml(&xml).unwrap_or_else(|_| vec![CellStyle::default()]),
        None => vec![CellStyle::default()],
    };

    let mut wb = Workbook::new_blank();
    wb.date_system = date_system;
    if let Some(p) = path {
        wb.path = Some(p.to_path_buf());
        if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
            wb.title = stem.to_string();
        }
    }

    let mut sheets = Vec::with_capacity(sheet_metas.len());
    for meta in sheet_metas {
        let Some(raw_target) = rels.get(&meta.rid) else {
            sheets.push(Sheet::new(meta.name));
            continue;
        };
        let target_path = if raw_target.starts_with('/') {
            normalize_zip_path(raw_target)
        } else if raw_target.starts_with("xl/") {
            normalize_zip_path(raw_target)
        } else {
            normalize_zip_path(&format!("xl/{raw_target}"))
        };
        let sheet_xml = zip
            .read_entry_string(&target_path)?
            .ok_or_else(|| IoError::Corrupt(format!("Missing worksheet XML '{target_path}'")))?;
        let sheet = parse_worksheet_xml(
            &meta.name,
            &sheet_xml,
            &shared_strings,
            &cell_styles,
            date_system,
        )?;
        sheets.push(sheet);
    }

    wb.sheets = sheets;
    wb.active_sheet = 0;
    // Preserve cached values for unsupported formulas while evaluating supported ones cleanly.
    crate::formula::recalculate_on_load(&mut wb);
    Ok(wb)
}

struct SheetMeta {
    name: String,
    rid: String,
}

fn parse_rels(xml: &str) -> Result<HashMap<String, String>, IoError> {
    let mut reader = XmlReader::new(xml);
    let mut map = HashMap::new();
    while let Some(ev) = reader.next_event()? {
        if let XmlEvent::Start { name, raw_attrs, .. } = ev
            && local_name(name) == "Relationship"
            && let (Some(id), Some(target)) = (get_attr(raw_attrs, "Id"), get_attr(raw_attrs, "Target"))
        {
            map.insert(id.into_owned(), target.into_owned());
        }
    }
    Ok(map)
}

fn parse_workbook_xml(xml: &str) -> Result<(Vec<SheetMeta>, DateSystem), IoError> {
    let mut reader = XmlReader::new(xml);
    let mut sheets = Vec::new();
    let mut date_system = DateSystem::Date1900;
    while let Some(ev) = reader.next_event()? {
        if let XmlEvent::Start { name, raw_attrs, .. } = ev {
            match local_name(name) {
                "workbookPr" => {
                    if let Some(d1904) = get_attr(raw_attrs, "date1904")
                        && (d1904 == "1" || d1904.eq_ignore_ascii_case("true"))
                    {
                        date_system = DateSystem::Date1904;
                    }
                }
                "sheet" => {
                    let sname = get_attr(raw_attrs, "name")
                        .map(|c| c.into_owned())
                        .unwrap_or_else(|| format!("Sheet{}", sheets.len() + 1));
                    let rid = get_attr(raw_attrs, "id")
                        .map(|c| c.into_owned())
                        .unwrap_or_default();
                    sheets.push(SheetMeta { name: sname, rid });
                }
                _ => {}
            }
        }
    }
    Ok((sheets, date_system))
}

fn parse_shared_strings(xml: &str) -> Result<Vec<String>, IoError> {
    let mut reader = XmlReader::new(xml);
    let mut strings = Vec::new();
    let mut in_si = false;
    let mut in_t = false;
    let mut in_rph = false;
    let mut current = String::new();

    while let Some(ev) = reader.next_event()? {
        match ev {
            XmlEvent::Start { name, empty, .. } => match local_name(name) {
                "si" => {
                    in_si = !empty;
                    current.clear();
                    if empty {
                        strings.push(String::new());
                    }
                }
                "rPh" if in_si => {
                    if !empty {
                        in_rph = true;
                    }
                }
                "t" if in_si && !in_rph => {
                    if !empty {
                        in_t = true;
                    }
                }
                _ => {}
            },
            XmlEvent::Text(t) if in_t => {
                current.push_str(&t);
            }
            XmlEvent::End { name } => match local_name(name) {
                "t" => in_t = false,
                "rPh" => in_rph = false,
                "si" => {
                    in_si = false;
                    in_t = false;
                    in_rph = false;
                    strings.push(unescape_excel_x(&current));
                    current.clear();
                }
                _ => {}
            },
            _ => {}
        }
    }
    Ok(strings)
}

#[derive(Default, Clone)]
struct FontInfo {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    size: u16,
    color: Option<Rgb>,
}

fn parse_styles_xml(xml: &str) -> Result<Vec<CellStyle>, IoError> {
    let mut reader = XmlReader::new(xml);
    let mut custom_num_fmts: HashMap<u32, String> = HashMap::new();
    let mut fonts: Vec<FontInfo> = Vec::new();
    let mut fills: Vec<Option<Rgb>> = Vec::new();
    let mut borders: Vec<Borders> = Vec::new();
    let mut xfs: Vec<CellStyle> = Vec::new();

    #[derive(PartialEq)]
    enum Sec {
        None,
        Fonts,
        Fills,
        Borders,
        CellXfs,
    }
    let mut sec = Sec::None;
    let mut cur_font: Option<FontInfo> = None;
    let mut in_fill = false;
    let mut in_pattern_fill = false;
    let mut fill_is_solid = false;
    let mut cur_fill: Option<Rgb> = None;
    let mut cur_border: Option<Borders> = None;
    let mut cur_xf: Option<(u32, usize, usize, usize, CellStyle)> = None;

    while let Some(ev) = reader.next_event()? {
        match ev {
            XmlEvent::Start { name, raw_attrs, empty } => match local_name(name) {
                "numFmt" => {
                    if let (Some(id_s), Some(code)) = (get_attr(raw_attrs, "numFmtId"), get_attr(raw_attrs, "formatCode"))
                        && let Ok(id) = id_s.parse::<u32>()
                    {
                        custom_num_fmts.insert(id, code.into_owned());
                    }
                }
                "fonts" => {
                    if !empty {
                        sec = Sec::Fonts;
                    }
                }
                "fills" => {
                    if !empty {
                        sec = Sec::Fills;
                    }
                }
                "borders" => {
                    if !empty {
                        sec = Sec::Borders;
                    }
                }
                "cellXfs" => {
                    if !empty {
                        sec = Sec::CellXfs;
                    }
                }
                "font" if sec == Sec::Fonts => {
                    cur_font = Some(FontInfo { size: crate::model::DEFAULT_FONT_SIZE, ..Default::default() });
                    if empty {
                        fonts.push(cur_font.take().unwrap());
                    }
                }
                "b" if cur_font.is_some() => {
                    let val = get_attr(raw_attrs, "val");
                    if val.as_deref() != Some("0") && val.as_deref() != Some("false") {
                        cur_font.as_mut().unwrap().bold = true;
                    }
                }
                "i" if cur_font.is_some() => {
                    let val = get_attr(raw_attrs, "val");
                    if val.as_deref() != Some("0") && val.as_deref() != Some("false") {
                        cur_font.as_mut().unwrap().italic = true;
                    }
                }
                "u" if cur_font.is_some() => {
                    let val = get_attr(raw_attrs, "val");
                    if val.as_deref() != Some("none") {
                        cur_font.as_mut().unwrap().underline = true;
                    }
                }
                "strike" if cur_font.is_some() => {
                    let val = get_attr(raw_attrs, "val");
                    if val.as_deref() != Some("0") && val.as_deref() != Some("false") {
                        cur_font.as_mut().unwrap().strike = true;
                    }
                }
                "sz" if cur_font.is_some() => {
                    if let Some(v) = get_attr(raw_attrs, "val").and_then(|s| s.parse::<f64>().ok()) {
                        cur_font.as_mut().unwrap().size = v.round().clamp(6.0, 72.0) as u16;
                    }
                }
                "color" if cur_font.is_some() => {
                    if let Some(rgb) = parse_excel_color(raw_attrs) {
                        cur_font.as_mut().unwrap().color = Some(rgb);
                    }
                }
                "fill" if sec == Sec::Fills => {
                    in_fill = !empty;
                    fill_is_solid = false;
                    cur_fill = None;
                    if empty {
                        fills.push(None);
                    }
                }
                "patternFill" if in_fill => {
                    if let Some(pt) = get_attr(raw_attrs, "patternType") {
                        fill_is_solid = pt == "solid";
                    }
                    in_pattern_fill = !empty;
                }
                "fgColor" if in_pattern_fill && fill_is_solid => {
                    cur_fill = parse_excel_color(raw_attrs);
                }
                "border" if sec == Sec::Borders => {
                    cur_border = Some(Borders::none());
                    if empty {
                        borders.push(cur_border.take().unwrap());
                    }
                }
                "left" | "right" | "top" | "bottom" if cur_border.is_some() => {
                    let has_style = get_attr(raw_attrs, "style")
                        .is_some_and(|s| !s.is_empty() && s != "none");
                    if has_style {
                        let b = cur_border.as_mut().unwrap();
                        match local_name(name) {
                            "left" => b.left = true,
                            "right" => b.right = true,
                            "top" => b.top = true,
                            "bottom" => b.bottom = true,
                            _ => {}
                        }
                    }
                }
                "xf" if sec == Sec::CellXfs => {
                    let num_fmt_id = get_attr(raw_attrs, "numFmtId")
                        .and_then(|s| s.parse::<u32>().ok())
                        .unwrap_or(0);
                    let font_id = get_attr(raw_attrs, "fontId")
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(0);
                    let fill_id = get_attr(raw_attrs, "fillId")
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(0);
                    let border_id = get_attr(raw_attrs, "borderId")
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(0);
                    let tuple = (num_fmt_id, font_id, fill_id, border_id, CellStyle::default());
                    if empty {
                        xfs.push(finalize_xf(tuple, &custom_num_fmts, &fonts, &fills, &borders));
                    } else {
                        cur_xf = Some(tuple);
                    }
                }
                "alignment" if cur_xf.is_some() => {
                    let st = &mut cur_xf.as_mut().unwrap().4;
                    if let Some(h) = get_attr(raw_attrs, "horizontal") {
                        st.h_align = match h.as_ref() {
                            "left" => HAlign::Left,
                            "center" | "centerContinuous" => HAlign::Center,
                            "right" => HAlign::Right,
                            _ => HAlign::Auto,
                        };
                    }
                    if let Some(v) = get_attr(raw_attrs, "vertical") {
                        st.v_align = match v.as_ref() {
                            "top" => VAlign::Top,
                            "bottom" => VAlign::Bottom,
                            _ => VAlign::Middle,
                        };
                    }
                    if let Some(w) = get_attr(raw_attrs, "wrapText") {
                        st.wrap = w == "1" || w.eq_ignore_ascii_case("true");
                    }
                }
                _ => {}
            },
            XmlEvent::End { name } => match local_name(name) {
                "fonts" if sec == Sec::Fonts => sec = Sec::None,
                "fills" if sec == Sec::Fills => sec = Sec::None,
                "borders" if sec == Sec::Borders => sec = Sec::None,
                "cellXfs" if sec == Sec::CellXfs => sec = Sec::None,
                "font" => {
                    if let Some(f) = cur_font.take() {
                        fonts.push(f);
                    }
                }
                "patternFill" => in_pattern_fill = false,
                "fill" if in_fill => {
                    in_fill = false;
                    in_pattern_fill = false;
                    fills.push(cur_fill.take());
                }
                "border" => {
                    if let Some(b) = cur_border.take() {
                        borders.push(b);
                    }
                }
                "xf" if sec == Sec::CellXfs => {
                    if let Some(tuple) = cur_xf.take() {
                        xfs.push(finalize_xf(tuple, &custom_num_fmts, &fonts, &fills, &borders));
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    if xfs.is_empty() {
        xfs.push(CellStyle::default());
    }
    Ok(xfs)
}

fn finalize_xf(
    (num_fmt_id, font_id, fill_id, border_id, mut st): (u32, usize, usize, usize, CellStyle),
    custom_num_fmts: &HashMap<u32, String>,
    fonts: &[FontInfo],
    fills: &[Option<Rgb>],
    borders: &[Borders],
) -> CellStyle {
    st.num_fmt = classify_excel_format(
        num_fmt_id,
        custom_num_fmts.get(&num_fmt_id).map(|s| s.as_str()),
    );
    if let Some(f) = fonts.get(font_id) {
        st.bold = f.bold;
        st.italic = f.italic;
        st.underline = f.underline;
        st.strikethrough = f.strike;
        st.font_size = if f.size == 0 { crate::model::DEFAULT_FONT_SIZE } else { f.size };
        // Ignore pure default black (#000000) so theme text works cleanly
        if f.color != Some(Rgb(0x000000)) {
            st.fg_color = f.color;
        }
    }
    if let Some(Some(bg)) = fills.get(fill_id) {
        if *bg != Rgb(0xFFFFFF) {
            st.bg_color = Some(*bg);
        }
    }
    if let Some(b) = borders.get(border_id) {
        st.borders = *b;
    }
    st
}

fn parse_excel_color(raw_attrs: &str) -> Option<Rgb> {
    if let Some(rgb_s) = get_attr(raw_attrs, "rgb") {
        if let Some(c) = Rgb::parse_hex(&rgb_s) {
            return Some(c);
        }
    }
    if let Some(idx_s) = get_attr(raw_attrs, "indexed")
        && let Ok(idx) = idx_s.parse::<usize>()
    {
        return indexed_color(idx);
    }
    if let Some(th_s) = get_attr(raw_attrs, "theme")
        && let Ok(theme) = th_s.parse::<usize>()
    {
        let base = match theme {
            0 => Rgb(0xFFFFFF),
            1 => Rgb(0x000000),
            2 => Rgb(0xE7E6E6),
            3 => Rgb(0x44546A),
            4 => Rgb(0x4472C4),
            5 => Rgb(0xED7D31),
            6 => Rgb(0xA5A5A5),
            7 => Rgb(0xFFC000),
            8 => Rgb(0x5B9BD5),
            9 => Rgb(0x70AD47),
            _ => return None,
        };
        let tint = get_attr(raw_attrs, "tint")
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0);
        return Some(apply_tint(base, tint));
    }
    None
}

fn apply_tint(c: Rgb, tint: f64) -> Rgb {
    if tint.abs() < 1e-4 {
        return c;
    }
    let adjust = |ch: u8| -> u8 {
        let f = ch as f64 / 255.0;
        let out = if tint < 0.0 {
            f * (1.0 + tint)
        } else {
            f * (1.0 - tint) + tint
        };
        (out.clamp(0.0, 1.0) * 255.0).round() as u8
    };
    Rgb::from_rgb(adjust(c.r()), adjust(c.g()), adjust(c.b()))
}

fn indexed_color(idx: usize) -> Option<Rgb> {
    const PALETTE: &[u32] = &[
        0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF,
        0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF,
        0x800000, 0x008000, 0x000080, 0x808000, 0x800080, 0x008080, 0xC0C0C0, 0x808080,
        0x9999FF, 0x993366, 0xFFFFCC, 0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF,
        0x000080, 0xFF00FF, 0xFFFF00, 0x00FFFF, 0x800080, 0x800000, 0x008080, 0x0000FF,
        0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99, 0x99CCFF, 0xFF99CC, 0xCC99FF, 0xFFCC99,
        0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00, 0xFF9900, 0xFF6600, 0x666699, 0x969696,
        0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366, 0x333399, 0x333333,
    ];
    PALETTE.get(idx).map(|&v| Rgb(v))
}

fn parse_worksheet_xml(
    sheet_name: &str,
    xml: &str,
    shared_strings: &[String],
    cell_styles: &[CellStyle],
    date_system: DateSystem,
) -> Result<Sheet, IoError> {
    let mut sheet = Sheet::new(sheet_name);
    let mut reader = XmlReader::new(xml);

    // Pre-intern all styles referenced via `cell_styles` lazily for tiny memory footprint.
    let mut xf_to_sheet_style: HashMap<usize, u32> = HashMap::new();

    let mut cur_row: usize = 0;
    let mut next_row: usize = 0;
    let mut cur_col: usize = 0;
    let mut next_col: usize = 0;
    let mut cur_type: String = String::new();
    let mut cur_style_idx: Option<usize> = None;
    let mut in_c = false;
    let mut in_v = false;
    let mut in_f = false;
    let mut in_is = false;
    let mut in_t = false;
    let mut in_rph = false;
    let mut buf_v = String::new();
    let mut buf_f = String::new();
    let mut buf_is = String::new();

    while let Some(ev) = reader.next_event()? {
        match ev {
            XmlEvent::Start { name, raw_attrs, empty } => match local_name(name) {
                "pane" => {
                    let state = get_attr(raw_attrs, "state");
                    if state.as_deref() == Some("frozen") || state.as_deref() == Some("frozenSplit") {
                        if let Some(ys) = get_attr(raw_attrs, "ySplit").and_then(|s| s.parse::<f64>().ok()) {
                            sheet.frozen_rows = ys.round().max(0.0) as usize;
                        }
                        if let Some(xs) = get_attr(raw_attrs, "xSplit").and_then(|s| s.parse::<f64>().ok()) {
                            sheet.frozen_cols = xs.round().max(0.0) as usize;
                        }
                    }
                }
                "col" => {
                    if let (Some(min_s), Some(max_s)) = (get_attr(raw_attrs, "min"), get_attr(raw_attrs, "max"))
                        && let (Ok(min_c), Ok(max_c)) = (min_s.parse::<usize>(), max_s.parse::<usize>())
                    {
                        let width_px = get_attr(raw_attrs, "width")
                            .and_then(|s| s.parse::<f64>().ok())
                            .map(|w| (w * 8.0 + 12.0).clamp(28.0, 600.0));
                        let hidden = get_attr(raw_attrs, "hidden")
                            .is_some_and(|h| h == "1" || h.eq_ignore_ascii_case("true"));
                        let capped_max = max_c.min(min_c.saturating_add(500));
                        for c1 in min_c..=capped_max {
                            if c1 == 0 {
                                continue;
                            }
                            let c0 = c1 - 1;
                            if let Some(px) = width_px {
                                sheet.col_widths.insert(c0, px);
                            }
                            if hidden {
                                sheet.hidden_cols.insert(c0);
                            }
                        }
                    }
                }
                "row" => {
                    cur_row = get_attr(raw_attrs, "r")
                        .and_then(|s| s.parse::<usize>().ok())
                        .map(|r| r.saturating_sub(1))
                        .unwrap_or(next_row);
                    next_row = cur_row + 1;
                    next_col = 0;
                    if let Some(ht) = get_attr(raw_attrs, "ht").and_then(|s| s.parse::<f64>().ok()) {
                        // Excel row height is in points (~1.333 px at 96dpi)
                        sheet.row_heights.insert(cur_row, (ht * 1.333).clamp(16.0, 400.0));
                    }
                    if get_attr(raw_attrs, "hidden")
                        .is_some_and(|h| h == "1" || h.eq_ignore_ascii_case("true"))
                    {
                        sheet.hidden_rows.insert(cur_row);
                    }
                }
                "c" => {
                    if let Some(r_attr) = get_attr(raw_attrs, "r")
                        && let Some((r, c)) = parse_cell_ref_fast(&r_attr)
                    {
                        cur_row = r;
                        cur_col = c;
                    } else {
                        cur_col = next_col;
                    }
                    next_col = cur_col + 1;
                    cur_type = get_attr(raw_attrs, "t")
                        .map(|s| s.into_owned())
                        .unwrap_or_default();
                    cur_style_idx = get_attr(raw_attrs, "s").and_then(|s| s.parse::<usize>().ok());
                    buf_v.clear();
                    buf_f.clear();
                    buf_is.clear();

                    if empty {
                        // Style-only empty cell
                        if let Some(si) = cur_style_idx {
                            apply_xf_style(&mut sheet, cur_row, cur_col, si, cell_styles, &mut xf_to_sheet_style);
                        }
                    } else {
                        in_c = true;
                    }
                }
                "v" if in_c => {
                    if !empty {
                        in_v = true;
                    }
                }
                "f" if in_c => {
                    if !empty {
                        in_f = true;
                    }
                }
                "is" if in_c => {
                    if !empty {
                        in_is = true;
                    }
                }
                "rPh" if in_is => {
                    if !empty {
                        in_rph = true;
                    }
                }
                "t" if in_is && !in_rph => {
                    if !empty {
                        in_t = true;
                    }
                }
                "mergeCell" => {
                    if let Some(ref_s) = get_attr(raw_attrs, "ref")
                        && let Some(range) = RangeAddr::parse_a1(&ref_s)
                    {
                        sheet.merges.push(range);
                    }
                }
                "autoFilter" => {
                    if let Some(ref_s) = get_attr(raw_attrs, "ref")
                        && let Some(range) = RangeAddr::parse_a1(&ref_s)
                    {
                        sheet.filter = Some(FilterState::new(range.start.row));
                    }
                }
                _ => {}
            },
            XmlEvent::Text(t) => {
                if in_v {
                    buf_v.push_str(&t);
                } else if in_f {
                    buf_f.push_str(&t);
                } else if in_t {
                    buf_is.push_str(&t);
                }
            }
            XmlEvent::End { name } => match local_name(name) {
                "v" => in_v = false,
                "f" => in_f = false,
                "t" => in_t = false,
                "rPh" => in_rph = false,
                "is" => in_is = false,
                "c" if in_c => {
                    in_c = false;
                    in_v = false;
                    in_f = false;
                    in_is = false;
                    in_t = false;
                    in_rph = false;

                    if let Some(si) = cur_style_idx {
                        apply_xf_style(&mut sheet, cur_row, cur_col, si, cell_styles, &mut xf_to_sheet_style);
                    }
                    if !buf_f.is_empty() {
                        sheet.set_formula(cur_row, cur_col, Some(buf_f.clone()));
                    }
                    let val = decode_xlsx_cell_value(&cur_type, &buf_v, &buf_is, shared_strings, date_system);
                    if !val.is_empty() {
                        sheet.set_value(cur_row, cur_col, val);
                    }
                }
                _ => {}
            },
        }
    }

    sheet.trim_trailing_empty_rows();
    sheet.recompute_max_col();
    Ok(sheet)
}

fn apply_xf_style(
    sheet: &mut Sheet,
    row: usize,
    col: usize,
    xf_idx: usize,
    cell_styles: &[CellStyle],
    cache: &mut HashMap<usize, u32>,
) {
    let Some(st) = cell_styles.get(xf_idx) else {
        return;
    };
    if st.is_default() {
        return;
    }
    let sheet_id = *cache.entry(xf_idx).or_insert_with(|| sheet.intern_style(st.clone()));
    sheet.set_style_id(row, col, sheet_id);
}

fn decode_xlsx_cell_value(
    cell_type: &str,
    v: &str,
    inline_str: &str,
    shared_strings: &[String],
    date_system: DateSystem,
) -> CellValue {
    match cell_type {
        "s" => {
            if let Ok(idx) = v.trim().parse::<usize>()
                && let Some(s) = shared_strings.get(idx)
            {
                CellValue::Text(s.clone().into())
            } else {
                CellValue::Empty
            }
        }
        "inlineStr" => CellValue::Text(unescape_excel_x(inline_str).into()),
        "str" => CellValue::Text(unescape_excel_x(v).into()),
        "b" => CellValue::Bool(v.trim() == "1" || v.trim().eq_ignore_ascii_case("true")),
        "e" => CellValue::Error(CellError::parse(v).unwrap_or(CellError::Value)),
        "d" => {
            if let Some((serial, _)) = parse_date_string(v, date_system) {
                CellValue::Number(serial)
            } else {
                CellValue::Text(v.into())
            }
        }
        _ => {
            let trimmed = v.trim();
            if trimmed.is_empty() {
                CellValue::Empty
            } else if let Ok(n) = trimmed.parse::<f64>() {
                CellValue::Number(n)
            } else {
                CellValue::Text(v.into())
            }
        }
    }
}

/// Write a `Workbook` to clean OOXML `.xlsx` bytes compatible with Excel, LibreOffice, Google Sheets, and `openpyxl`.
pub fn write_xlsx_bytes(wb: &Workbook) -> Result<Vec<u8>, IoError> {
    let mut zip = ZipWriter::new();

    // Build shared string table and deduplicated style tables.
    let mut sst: Vec<String> = Vec::new();
    let mut sst_map: HashMap<String, usize> = HashMap::new();
    let mut intern_str = |s: &str| -> usize {
        if let Some(&idx) = sst_map.get(s) {
            return idx;
        }
        let idx = sst.len();
        sst_map.insert(s.to_string(), idx);
        sst.push(s.to_string());
        idx
    };

    // Style registry for `xl/styles.xml`
    let mut custom_fmts: Vec<(u32, String)> = Vec::new();
    let mut custom_fmt_map: HashMap<String, u32> = HashMap::new();
    let mut next_fmt_id = 164u32;

    #[derive(Hash, PartialEq, Eq, Clone)]
    struct FontKey {
        bold: bool,
        italic: bool,
        underline: bool,
        strike: bool,
        size: u16,
        color: Option<u32>,
    }
    let mut fonts: Vec<FontKey> = vec![FontKey {
        bold: false,
        italic: false,
        underline: false,
        strike: false,
        size: crate::model::DEFAULT_FONT_SIZE,
        color: None,
    }];
    let mut font_map: HashMap<FontKey, usize> = HashMap::new();
    font_map.insert(fonts[0].clone(), 0);

    // OOXML requires fills[0] = none and fills[1] = gray125!
    let mut fills: Vec<Option<u32>> = vec![None, None];
    let mut fill_map: HashMap<u32, usize> = HashMap::new();

    let mut borders: Vec<Borders> = vec![Borders::none()];
    let mut border_map: HashMap<Borders, usize> = HashMap::new();
    border_map.insert(Borders::none(), 0);

    #[derive(Hash, PartialEq, Eq, Clone)]
    struct XfKey {
        num_fmt_id: u32,
        font_id: usize,
        fill_id: usize,
        border_id: usize,
        h_align: HAlign,
        v_align: VAlign,
        wrap: bool,
    }
    let mut xfs: Vec<XfKey> = vec![XfKey {
        num_fmt_id: 0,
        font_id: 0,
        fill_id: 0,
        border_id: 0,
        h_align: HAlign::Auto,
        v_align: VAlign::Middle,
        wrap: false,
    }];
    let mut xf_map: HashMap<XfKey, usize> = HashMap::new();
    xf_map.insert(xfs[0].clone(), 0);

    let mut sheet_style_to_xf: Vec<Vec<usize>> = Vec::with_capacity(wb.sheets.len());
    for sheet in &wb.sheets {
        let mut mapping = Vec::with_capacity(sheet.style_table.len());
        for st in &sheet.style_table {
            let (base_id, custom_code) = st.num_fmt.excel_num_fmt_id();
            let num_fmt_id = if let Some(code) = custom_code {
                if let Some(&id) = custom_fmt_map.get(&code) {
                    id
                } else {
                    let id = next_fmt_id;
                    next_fmt_id += 1;
                    custom_fmt_map.insert(code.clone(), id);
                    custom_fmts.push((id, code));
                    id
                }
            } else {
                base_id
            };
            let fk = FontKey {
                bold: st.bold,
                italic: st.italic,
                underline: st.underline,
                strike: st.strikethrough,
                size: if st.font_size == 0 { crate::model::DEFAULT_FONT_SIZE } else { st.font_size },
                color: st.fg_color.map(|c| c.0 & 0x00ff_ffff),
            };
            let font_id = *font_map.entry(fk.clone()).or_insert_with(|| {
                let id = fonts.len();
                fonts.push(fk);
                id
            });
            let fill_id = match st.bg_color {
                Some(c) => {
                    let rgb = c.0 & 0x00ff_ffff;
                    *fill_map.entry(rgb).or_insert_with(|| {
                        let id = fills.len();
                        fills.push(Some(rgb));
                        id
                    })
                }
                None => 0,
            };
            let border_id = *border_map.entry(st.borders).or_insert_with(|| {
                let id = borders.len();
                borders.push(st.borders);
                id
            });
            let xk = XfKey {
                num_fmt_id,
                font_id,
                fill_id,
                border_id,
                h_align: st.h_align,
                v_align: st.v_align,
                wrap: st.wrap,
            };
            let xf_id = *xf_map.entry(xk.clone()).or_insert_with(|| {
                let id = xfs.len();
                xfs.push(xk);
                id
            });
            mapping.push(xf_id);
        }
        sheet_style_to_xf.push(mapping);
    }

    // Generate each worksheet XML
    let mut sheet_xmls: Vec<String> = Vec::with_capacity(wb.sheets.len());
    for (si, sheet) in wb.sheets.iter().enumerate() {
        let xf_map_slice = &sheet_style_to_xf[si];
        let mut xml = String::with_capacity(4096);
        xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
        xml.push_str("<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">");

        // Frozen panes
        if sheet.frozen_rows > 0 || sheet.frozen_cols > 0 {
            let active_pane = if sheet.frozen_rows > 0 && sheet.frozen_cols > 0 {
                "bottomRight"
            } else if sheet.frozen_rows > 0 {
                "bottomLeft"
            } else {
                "topRight"
            };
            let tl = format!("{}{}", col_to_letters(sheet.frozen_cols), sheet.frozen_rows + 1);
            xml.push_str("<sheetViews><sheetView workbookViewId=\"0\"");
            if si == wb.active_sheet {
                xml.push_str(" tabSelected=\"1\"");
            }
            xml.push_str(&format!(
                "><pane xSplit=\"{}\" ySplit=\"{}\" topLeftCell=\"{}\" activePane=\"{}\" state=\"frozen\"/></sheetView></sheetViews>",
                sheet.frozen_cols, sheet.frozen_rows, tl, active_pane
            ));
        }

        // Column widths
        if !sheet.col_widths.is_empty() {
            let mut cols_sorted: Vec<(usize, f64)> = sheet.col_widths.iter().map(|(&c, &w)| (c, w)).collect();
            cols_sorted.sort_by_key(|p| p.0);
            xml.push_str("<cols>");
            for (c, px) in cols_sorted {
                let width_chars = ((px - 12.0) / 8.0).max(2.0);
                let hidden = if sheet.hidden_cols.contains(&c) { " hidden=\"1\"" } else { "" };
                xml.push_str(&format!(
                    "<col min=\"{}\" max=\"{}\" width=\"{:.2}\" customWidth=\"1\"{hidden}/>",
                    c + 1,
                    c + 1,
                    width_chars
                ));
            }
            xml.push_str("</cols>");
        }

        xml.push_str("<sheetData>");
        let (used_r, used_c) = sheet.used_bounds();
        let max_style_r = sheet.styles.keys().map(|&(r, _)| r + 1).max().unwrap_or(0);
        let row_limit = used_r.max(max_style_r);
        let max_style_c = sheet.styles.keys().map(|&(_, c)| c + 1).max().unwrap_or(0);
        let col_limit = used_c.max(max_style_c);

        for r in 0..row_limit {
            let row_vals = sheet.rows.get(r);
            let mut row_xml = String::new();
            for c in 0..col_limit {
                let val = row_vals.and_then(|rv| rv.get(c)).unwrap_or(&CellValue::Empty);
                let formula = sheet.get_formula(r, c);
                let st_id = sheet.styles.get(&(r, c)).copied().unwrap_or(0) as usize;
                let xf_id = xf_map_slice.get(st_id).copied().unwrap_or(0);
                if val.is_empty() && formula.is_none() && xf_id == 0 {
                    continue;
                }
                let cell_ref = format!("{}{}", col_to_letters(c), r + 1);
                let s_attr = if xf_id > 0 {
                    format!(" s=\"{xf_id}\"")
                } else {
                    String::new()
                };
                if let Some(f) = formula {
                    let f_body = f.strip_prefix('=').unwrap_or(f);
                    let f_esc = escape_xml(f_body);
                    match val {
                        CellValue::Number(n) if n.is_finite() => {
                            row_xml.push_str(&format!("<c r=\"{cell_ref}\"{s_attr}><f>{f_esc}</f><v>{n}</v></c>"));
                        }
                        CellValue::Bool(b) => {
                            row_xml.push_str(&format!(
                                "<c r=\"{cell_ref}\"{s_attr} t=\"b\"><f>{f_esc}</f><v>{}</v></c>",
                                if *b { 1 } else { 0 }
                            ));
                        }
                        CellValue::Text(s) => {
                            row_xml.push_str(&format!(
                                "<c r=\"{cell_ref}\"{s_attr} t=\"str\"><f>{f_esc}</f><v>{}</v></c>",
                                escape_xml(s)
                            ));
                        }
                        CellValue::Error(e) => {
                            row_xml.push_str(&format!(
                                "<c r=\"{cell_ref}\"{s_attr} t=\"e\"><f>{f_esc}</f><v>{}</v></c>",
                                e.as_str()
                            ));
                        }
                        _ => {
                            row_xml.push_str(&format!("<c r=\"{cell_ref}\"{s_attr}><f>{f_esc}</f></c>"));
                        }
                    }
                } else {
                    match val {
                        CellValue::Empty => {
                            row_xml.push_str(&format!("<c r=\"{cell_ref}\"{s_attr}/>"));
                        }
                        CellValue::Number(n) if n.is_finite() => {
                            row_xml.push_str(&format!("<c r=\"{cell_ref}\"{s_attr}><v>{n}</v></c>"));
                        }
                        CellValue::Number(_) => {
                            row_xml.push_str(&format!("<c r=\"{cell_ref}\"{s_attr} t=\"e\"><v>#NUM!</v></c>"));
                        }
                        CellValue::Bool(b) => {
                            row_xml.push_str(&format!(
                                "<c r=\"{cell_ref}\"{s_attr} t=\"b\"><v>{}</v></c>",
                                if *b { 1 } else { 0 }
                            ));
                        }
                        CellValue::Error(e) => {
                            row_xml.push_str(&format!(
                                "<c r=\"{cell_ref}\"{s_attr} t=\"e\"><v>{}</v></c>",
                                e.as_str()
                            ));
                        }
                        CellValue::Text(s) => {
                            let idx = intern_str(s);
                            row_xml.push_str(&format!("<c r=\"{cell_ref}\"{s_attr} t=\"s\"><v>{idx}</v></c>"));
                        }
                    }
                }
            }
            let ht_attr = sheet
                .row_heights
                .get(&r)
                .map(|h| format!(" ht=\"{:.1}\" customHeight=\"1\"", h / 1.333))
                .unwrap_or_default();
            let hid_attr = if sheet.hidden_rows.contains(&r) {
                " hidden=\"1\""
            } else {
                ""
            };
            if !row_xml.is_empty() || !ht_attr.is_empty() || !hid_attr.is_empty() {
                xml.push_str(&format!("<row r=\"{}\"{ht_attr}{hid_attr}>{row_xml}</row>", r + 1));
            }
        }
        xml.push_str("</sheetData>");

        // AutoFilter ref
        if let Some(f) = &sheet.filter {
            let end_r = used_r.max(f.header_row + 1);
            let end_c = used_c.max(1);
            let af_ref = format!(
                "{}{}:{}{}",
                col_to_letters(0),
                f.header_row + 1,
                col_to_letters(end_c - 1),
                end_r
            );
            xml.push_str(&format!("<autoFilter ref=\"{af_ref}\"/>"));
        }

        // Merged cells
        if !sheet.merges.is_empty() {
            xml.push_str(&format!("<mergeCells count=\"{}\">", sheet.merges.len()));
            for m in &sheet.merges {
                xml.push_str(&format!("<mergeCell ref=\"{}\"/>", m.to_a1()));
            }
            xml.push_str("</mergeCells>");
        }
        xml.push_str("</worksheet>");
        sheet_xmls.push(xml);
    }

    // Build sharedStrings.xml
    let mut sst_xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
    sst_xml.push_str(&format!(
        "<sst xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" count=\"{}\" uniqueCount=\"{}\">",
        sst.len(),
        sst.len()
    ));
    for s in &sst {
        let esc = escape_xml(s);
        if s.starts_with(' ') || s.ends_with(' ') || s.contains('\n') || s.contains('\t') {
            sst_xml.push_str(&format!("<si><t xml:space=\"preserve\">{esc}</t></si>"));
        } else {
            sst_xml.push_str(&format!("<si><t>{esc}</t></si>"));
        }
    }
    sst_xml.push_str("</sst>");

    // Build styles.xml
    let mut styles_xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
    styles_xml.push_str("<styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">");
    if !custom_fmts.is_empty() {
        styles_xml.push_str(&format!("<numFmts count=\"{}\">", custom_fmts.len()));
        for (id, code) in &custom_fmts {
            styles_xml.push_str(&format!("<numFmt numFmtId=\"{id}\" formatCode=\"{}\"/>", escape_xml(code)));
        }
        styles_xml.push_str("</numFmts>");
    }
    styles_xml.push_str(&format!("<fonts count=\"{}\">", fonts.len()));
    for f in &fonts {
        styles_xml.push_str("<font>");
        if f.bold { styles_xml.push_str("<b/>"); }
        if f.italic { styles_xml.push_str("<i/>"); }
        if f.underline { styles_xml.push_str("<u/>"); }
        if f.strike { styles_xml.push_str("<strike/>"); }
        styles_xml.push_str(&format!("<sz val=\"{}\"/>", f.size));
        if let Some(rgb) = f.color {
            styles_xml.push_str(&format!("<color rgb=\"FF{rgb:06X}\"/>"));
        }
        styles_xml.push_str("<name val=\"Liberation Sans\"/></font>");
    }
    styles_xml.push_str("</fonts>");
    styles_xml.push_str(&format!("<fills count=\"{}\">", fills.len()));
    styles_xml.push_str("<fill><patternFill patternType=\"none\"/></fill>");
    styles_xml.push_str("<fill><patternFill patternType=\"gray125\"/></fill>");
    for fill in fills.iter().skip(2) {
        if let Some(rgb) = fill {
            styles_xml.push_str(&format!(
                "<fill><patternFill patternType=\"solid\"><fgColor rgb=\"FF{rgb:06X}\"/><bgColor indexed=\"64\"/></patternFill></fill>"
            ));
        } else {
            styles_xml.push_str("<fill><patternFill patternType=\"none\"/></fill>");
        }
    }
    styles_xml.push_str("</fills>");
    styles_xml.push_str(&format!("<borders count=\"{}\">", borders.len()));
    for b in &borders {
        let side = |tag: &str, on: bool| {
            if on {
                format!("<{tag} style=\"thin\"><color rgb=\"FF5F6368\"/></{tag}>")
            } else {
                format!("<{tag}/>")
            }
        };
        styles_xml.push_str(&format!(
            "<border>{}{}{}{}<diagonal/></border>",
            side("left", b.left),
            side("right", b.right),
            side("top", b.top),
            side("bottom", b.bottom)
        ));
    }
    styles_xml.push_str("</borders>");
    styles_xml.push_str("<cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>");
    styles_xml.push_str(&format!("<cellXfs count=\"{}\">", xfs.len()));
    for xf in &xfs {
        let has_align = xf.h_align != HAlign::Auto || xf.v_align != VAlign::Middle || xf.wrap;
        styles_xml.push_str(&format!(
            "<xf numFmtId=\"{}\" fontId=\"{}\" fillId=\"{}\" borderId=\"{}\" xfId=\"0\" applyFont=\"1\" applyFill=\"1\" applyBorder=\"1\" applyNumberFormat=\"1\"",
            xf.num_fmt_id, xf.font_id, xf.fill_id, xf.border_id
        ));
        if has_align {
            styles_xml.push_str(" applyAlignment=\"1\"><alignment");
            match xf.h_align {
                HAlign::Left => styles_xml.push_str(" horizontal=\"left\""),
                HAlign::Center => styles_xml.push_str(" horizontal=\"center\""),
                HAlign::Right => styles_xml.push_str(" horizontal=\"right\""),
                HAlign::Auto => {}
            }
            match xf.v_align {
                VAlign::Top => styles_xml.push_str(" vertical=\"top\""),
                VAlign::Bottom => styles_xml.push_str(" vertical=\"bottom\""),
                VAlign::Middle => styles_xml.push_str(" vertical=\"center\""),
            }
            if xf.wrap {
                styles_xml.push_str(" wrapText=\"1\"");
            }
            styles_xml.push_str("/></xf>");
        } else {
            styles_xml.push_str("/>");
        }
    }
    styles_xml.push_str("</cellXfs>");
    styles_xml.push_str("<cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles>");
    styles_xml.push_str("</styleSheet>");

    // workbook.xml & rels & Content_Types
    let mut wb_xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
    wb_xml.push_str("<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">");
    if wb.date_system == DateSystem::Date1904 {
        wb_xml.push_str("<workbookPr date1904=\"1\"/>");
    }
    wb_xml.push_str("<sheets>");
    let mut wb_rels = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
    wb_rels.push_str("<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">");
    let mut ct = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
    ct.push_str("<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">");
    ct.push_str("<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>");
    ct.push_str("<Default Extension=\"xml\" ContentType=\"application/xml\"/>");
    ct.push_str("<Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>");
    ct.push_str("<Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>");
    ct.push_str("<Override PartName=\"/xl/sharedStrings.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml\"/>");

    for (i, s) in wb.sheets.iter().enumerate() {
        let idx = i + 1;
        wb_xml.push_str(&format!(
            "<sheet name=\"{}\" sheetId=\"{idx}\" r:id=\"rId{idx}\"/>",
            escape_xml(&s.name)
        ));
        wb_rels.push_str(&format!(
            "<Relationship Id=\"rId{idx}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{idx}.xml\"/>"
        ));
        ct.push_str(&format!(
            "<Override PartName=\"/xl/worksheets/sheet{idx}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
        ));
    }
    let st_rid = wb.sheets.len() + 1;
    let ss_rid = wb.sheets.len() + 2;
    wb_rels.push_str(&format!(
        "<Relationship Id=\"rId{st_rid}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>"
    ));
    wb_rels.push_str(&format!(
        "<Relationship Id=\"rId{ss_rid}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings\" Target=\"sharedStrings.xml\"/>"
    ));
    wb_xml.push_str("</sheets></workbook>");
    wb_rels.push_str("</Relationships>");
    ct.push_str("</Types>");

    let root_rels = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>";

    zip.add_deflated("[Content_Types].xml", ct.as_bytes())?;
    zip.add_deflated("_rels/.rels", root_rels.as_bytes())?;
    zip.add_deflated("xl/workbook.xml", wb_xml.as_bytes())?;
    zip.add_deflated("xl/_rels/workbook.xml.rels", wb_rels.as_bytes())?;
    zip.add_deflated("xl/styles.xml", styles_xml.as_bytes())?;
    zip.add_deflated("xl/sharedStrings.xml", sst_xml.as_bytes())?;
    for (i, xml) in sheet_xmls.iter().enumerate() {
        zip.add_deflated(&format!("xl/worksheets/sheet{}.xml", i + 1), xml.as_bytes())?;
    }
    zip.finish()
}
