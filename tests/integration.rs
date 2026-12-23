use std::collections::HashSet;
use std::path::Path;
use std::time::Instant;

use gridlet::filter::{
    self, ColumnFilter, ConditionOp, FilterCondition, FilterState, collect_column_values,
    filter_by_cell_value, recompute_visible_rows,
};
use gridlet::formula;
use gridlet::io;
use gridlet::model::address::{CellAddr, RangeAddr};
use gridlet::model::format::{self, NumberFormat};
use gridlet::model::history::{History, UndoEntry};
use gridlet::model::ops::{self, SortOrder};
use gridlet::model::{Borders, CellError, CellValue, DateSystem, HAlign, Rgb, Sheet, Workbook};
use gridlet::search::{self, SearchOptions, SearchScope};
use gridlet::ui::render::{self, ViewState};

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn sample(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(name)
}

// ======================= CSV / TSV / PSV / ENCODING =======================

#[test]
fn csv_rfc4180_edge_cases() {
    let wb = io::load_workbook(&fixture("messy_rfc4180.csv")).expect("load messy csv");
    let sh = wb.active();
    assert_eq!(sh.used_bounds().0, 4); // header + 3 rows
    // BOM stripped cleanly from header "ID"
    assert_eq!(sh.display_text(0, 0, wb.date_system), "ID");
    // Leading zeros preserved as Text!
    assert_eq!(sh.get_value(1, 1), &CellValue::Text("00123".into()));
    assert_eq!(sh.get_value(2, 1), &CellValue::Text("08099".into()));
    assert_eq!(sh.get_value(3, 1), &CellValue::Text("00001".into()));
    // Huge 18-digit ID preserved as exact text (no float rounding!)
    assert_eq!(sh.get_value(1, 2), &CellValue::Text("123456789012345678".into()));
    // Currency, negative currency, percent, scientific notation
    assert_eq!(sh.get_value(1, 3), &CellValue::Number(1234.56));
    assert_eq!(sh.display_text(1, 3, wb.date_system), "$1,234.56");
    assert_eq!(sh.get_value(2, 3), &CellValue::Number(-50.0));
    assert_eq!(sh.display_text(2, 3, wb.date_system), "-$50.00");
    assert_eq!(sh.get_value(1, 4), &CellValue::Number(0.125));
    assert_eq!(sh.display_text(1, 4, wb.date_system), "12.5%");
    assert_eq!(sh.get_value(1, 5), &CellValue::Number(1500.0));
    // Escaped quotes & embedded newline!
    assert_eq!(
        sh.display_text(1, 6, wb.date_system),
        "Hello, \"world\"\nLine two"
    );
    // Ragged row has empty trailing cells without panic
    assert_eq!(sh.get_value(3, 2), &CellValue::Empty);
    assert_eq!(sh.get_value(3, 6), &CellValue::Empty);
}

#[test]
fn csv_latin1_and_european_semicolon() {
    let wb_lat = io::load_workbook(&fixture("latin1_legacy.csv")).expect("load cp1252 csv");
    let sh = wb_lat.active();
    assert_eq!(sh.display_text(1, 0, wb_lat.date_system), "René");
    assert_eq!(sh.display_text(1, 1, wb_lat.date_system), "Zürich");
    assert_eq!(sh.get_value(1, 2), &CellValue::Number(99.0));
    assert_eq!(sh.display_text(1, 3, wb_lat.date_system), "café — naïve");

    let wb_eu = io::load_workbook(&sample("european_orders.csv")).expect("load eu csv");
    assert_eq!(wb_eu.csv_delimiter, b';');
    let sh2 = wb_eu.active();
    assert_eq!(sh2.display_text(0, 0, wb_eu.date_system), "OrderID"); // BOM stripped
    assert_eq!(sh2.display_text(1, 1, wb_eu.date_system), "José García");
    assert_eq!(sh2.display_text(1, 3, wb_eu.date_system), "02801");
    assert_eq!(sh2.get_value(1, 4), &CellValue::Number(1250.0));
    assert_eq!(sh2.display_text(1, 4, wb_eu.date_system), "€1,250.00");
}

#[test]
fn tsv_psv_empty_and_misnamed_magic_bytes() {
    let tsv = io::load_workbook(&fixture("tabs.tsv")).expect("load tsv");
    assert_eq!(tsv.active().display_text(1, 1, tsv.date_system), "Widget");
    assert_eq!(tsv.active().get_value(2, 2), &CellValue::Number(45.0));

    let psv = io::load_workbook(&fixture("pipes.psv")).expect("load psv");
    assert_eq!(psv.active().display_text(1, 1, psv.date_system), "hello");
    assert_eq!(psv.active().get_value(1, 2), &CellValue::Bool(true));

    let empty = io::load_workbook(&fixture("empty.csv")).expect("load empty");
    assert_eq!(empty.active().used_bounds(), (0, 0));

    // Misnamed XLSX archive with .csv extension detected via magic bytes!
    let mis_xlsx = io::load_workbook(&fixture("misnamed_xlsx_as.csv")).expect("load misnamed xlsx");
    assert_eq!(mis_xlsx.active().name, "MacDates");
    assert_eq!(mis_xlsx.date_system, DateSystem::Date1904);
    assert_eq!(mis_xlsx.active().display_text(1, 0, mis_xlsx.date_system), "2026-06-15");

    // Misnamed TSV text with .xls extension falls back gracefully!
    let mis_tsv = io::load_workbook(&fixture("misnamed_tsv_as.xls")).expect("load misnamed tsv");
    assert_eq!(mis_tsv.active().display_text(1, 0, mis_tsv.date_system), "1001");
    assert_eq!(mis_tsv.active().get_value(1, 1), &CellValue::Number(2500.5));
}

#[test]
fn corrupt_files_fail_gracefully_without_panic() {
    assert!(io::load_workbook(&fixture("corrupt_truncated.xlsx")).is_err());
    assert!(io::load_workbook(&fixture("corrupt_garbage.xlsx")).is_err());
    assert!(io::load_workbook(&fixture("does_not_exist.xlsx")).is_err());
}

// ======================= XLSX / OPENPYXL / DATES / STYLES =======================

#[test]
fn xlsx_openpyxl_edge_cases() {
    let wb = io::load_workbook(&fixture("openpyxl_edge_cases.xlsx")).expect("load edge xlsx");
    assert_eq!(wb.sheets.len(), 2);
    assert_eq!(wb.sheets[0].name, "EdgeCases");
    assert_eq!(wb.sheets[1].name, "Q1 '26 Notes");

    let sh = &wb.sheets[0];
    // Styling preserved
    let h_st = sh.get_style(0, 0);
    assert!(h_st.bold && h_st.italic && h_st.underline && h_st.strikethrough);
    assert_eq!(h_st.font_size, 12);
    assert_eq!(h_st.fg_color, Some(Rgb(0x1A73E8)));
    assert_eq!(h_st.bg_color, Some(Rgb(0xE8F0FE)));

    // XML entities & multiline & leading/trailing whitespace preserved!
    assert_eq!(sh.display_text(1, 1, wb.date_system), "A & B < C > D \"quoted\" 'single'");
    assert_eq!(sh.display_text(1, 2, wb.date_system), "Line 1\nLine 2\n  indented  ");
    assert!(sh.get_style(1, 2).wrap);
    assert_eq!(sh.display_text(2, 1, wb.date_system), "สวัสดีครับ • こんにちは • Café 🚀");
    assert_eq!(sh.display_text(2, 2, wb.date_system), "   leading and trailing   ");

    // Date, negative currency, percent, booleans
    assert_eq!(sh.display_text(3, 1, wb.date_system), "2026-12-19");
    assert_eq!(sh.display_text(4, 1, wb.date_system), "-$12,345.67");
    assert_eq!(sh.display_text(5, 1, wb.date_system), "18.75%");
    assert_eq!(sh.get_value(6, 1), &CellValue::Bool(true));
    assert_eq!(sh.get_value(7, 1), &CellValue::Bool(false));

    // Formulas evaluated cleanly
    assert!((sh.get_value(8, 1).as_number().unwrap() - (-12345.4825)).abs() < 1e-6);
    assert!((sh.get_value(9, 1).as_number().unwrap() - 12345.67).abs() < 1e-6);
    assert_eq!(sh.get_value(10, 1), &CellValue::Error(CellError::Div0));

    // Merged cells, borders, hidden rows/cols, frozen panes
    assert_eq!(sh.merges.len(), 1);
    assert_eq!(sh.merges[0].to_a1(), "A13:C13");
    assert!(sh.get_style(13, 0).borders.all_eq_true());
    assert!(sh.hidden_rows.contains(&14));
    assert!(sh.hidden_cols.contains(&5));
    assert_eq!(sh.frozen_rows, 1);
    assert_eq!(sh.frozen_cols, 1);

    // Second sheet formula
    assert_eq!(wb.sheets[1].get_value(3, 1), &CellValue::Number(1000.0));
}

trait BordersExt {
    fn all_eq_true(&self) -> bool;
}
impl BordersExt for Borders {
    fn all_eq_true(&self) -> bool {
        self.top && self.right && self.bottom && self.left
    }
}

#[test]
fn xlsx_cached_unsupported_formula_and_escapes() {
    let wb = io::load_workbook(&fixture("cached_unsupported.xlsx")).expect("load cached xlsx");
    let sh = wb.active();
    // Unsupported XLOOKUP keeps cached value instead of clobbering with #NAME?!
    assert_eq!(sh.get_formula(0, 1), Some("=XLOOKUP(\"k\",C1:C5,D1:D5)"));
    assert_eq!(sh.display_text(0, 1, wb.date_system), "CachedWinner");
    // Phonetic ruby <rPh> skipped cleanly!
    assert_eq!(sh.display_text(1, 0, wb.date_system), "RichInline");
    // _x000A_ decoded to newline!
    assert_eq!(sh.display_text(2, 0, wb.date_system), "Escape\nTest");
    // Error cell preserved
    assert_eq!(sh.get_value(2, 1), &CellValue::Error(CellError::Na));
}

#[test]
fn xlsx_1900_leap_year_and_1904_dates() {
    // 1900 leap bug serial 60 == 1900-02-29
    assert_eq!(
        format::serial_to_datetime(60.0, DateSystem::Date1900).map(|t| (t.0, t.1, t.2)),
        Some((1900, 2, 29))
    );
    // Roundtrip normal date
    let s = format::datetime_to_serial(2026, 12, 19, 14, 30, 0, DateSystem::Date1900);
    assert_eq!(
        format::serial_to_datetime(s, DateSystem::Date1900),
        Some((2026, 12, 19, 14, 30, 0))
    );
    let wb = io::load_workbook(&fixture("sample_1904.xlsx")).expect("load 1904 xlsx");
    assert_eq!(wb.date_system, DateSystem::Date1904);
    assert_eq!(wb.active().display_text(1, 0, wb.date_system), "2026-06-15");
}

#[test]
fn xlsx_sales_sample_cross_sheet_formulas() {
    let wb = io::load_workbook(&sample("sales_report_2026.xlsx")).expect("load sales xlsx");
    assert_eq!(wb.sheets.len(), 3);
    assert!(wb.sheets[0].is_filter_enabled());
    assert_eq!(wb.sheets[0].frozen_rows, 1);

    let summary = &wb.sheets[1];
    // Total orders = 120
    assert_eq!(summary.get_value(1, 1), &CellValue::Number(120.0));
    // Gross revenue > 0
    let rev = summary.get_value(3, 1).as_number().expect("gross revenue num");
    assert!(rev > 10_000.0, "expected realistic revenue, got {rev}");
    // Blank customers == 1 (row index 17 in script)
    assert_eq!(summary.get_value(10, 1), &CellValue::Number(1.0));
    // Paid + Overdue <= 120
    let paid = summary.get_value(6, 1).as_number().unwrap();
    let overdue = summary.get_value(7, 1).as_number().unwrap();
    assert!(paid > 20.0 && overdue > 5.0 && paid + overdue <= 120.0);
}

#[test]
fn xlsx_write_roundtrip_verified_by_openpyxl() {
    let mut wb = Workbook::new_blank();
    wb.title = "RoundTrip".into();
    let sh = wb.active_mut();
    sh.name = "Budget".into();
    sh.set_value(0, 0, CellValue::Text("Item".into()));
    sh.set_value(0, 1, CellValue::Text("Amount".into()));
    let mut hdr_style = sh.get_style(0, 0).clone();
    hdr_style.bold = true;
    hdr_style.bg_color = Some(Rgb(0xD9EAD3));
    hdr_style.h_align = HAlign::Center;
    sh.set_style(0, 0, hdr_style.clone());
    sh.set_style(0, 1, hdr_style);

    sh.set_value(1, 0, CellValue::Text("Rent & Utilities".into()));
    sh.set_value(1, 1, CellValue::Number(1850.5));
    let mut cur_st = sh.get_style(1, 1).clone();
    cur_st.num_fmt = NumberFormat::Currency { symbol: "$".into(), decimals: 2 };
    sh.set_style(1, 1, cur_st);

    sh.set_value(2, 0, CellValue::Text("Groceries".into()));
    sh.set_value(2, 1, CellValue::Number(420.25));
    sh.set_value(3, 0, CellValue::Text("Total".into()));
    sh.set_formula(3, 1, Some("=SUM(B2:B3)".into()));
    sh.col_widths.insert(0, 180.0);
    sh.frozen_rows = 1;
    sh.filter = Some(FilterState::new(0));
    sh.merges.push(RangeAddr::new(CellAddr::new(5, 0), CellAddr::new(5, 1)));
    sh.set_value(5, 0, CellValue::Text("Merged Note 🚀".into()));
    formula::recalculate_workbook(&mut wb);

    let tmp = std::env::temp_dir().join("gridlet_roundtrip_test.xlsx");
    io::save_workbook(&wb, &tmp, false).expect("save xlsx");

    // Read back with Gridlet
    let wb2 = io::load_workbook(&tmp).expect("reload xlsx");
    assert_eq!(wb2.sheets[0].name, "Budget");
    assert!(wb2.sheets[0].get_style(0, 0).bold);
    assert_eq!(wb2.sheets[0].get_style(0, 0).bg_color, Some(Rgb(0xD9EAD3)));
    assert_eq!(wb2.sheets[0].display_text(1, 0, wb2.date_system), "Rent & Utilities");
    assert_eq!(wb2.sheets[0].display_text(1, 1, wb2.date_system), "$1,850.50");
    assert_eq!(wb2.sheets[0].get_value(3, 1), &CellValue::Number(2270.75));
    assert_eq!(wb2.sheets[0].merges.len(), 1);
    assert_eq!(wb2.sheets[0].frozen_rows, 1);
    assert!(wb2.sheets[0].is_filter_enabled());

    // Validate externally with Python `openpyxl`!
    let status = std::process::Command::new("python3")
        .arg("-c")
        .arg(format!(
            "import openpyxl; wb=openpyxl.load_workbook('{}', data_only=False); ws=wb['Budget']; \
             assert ws['A2'].value=='Rent & Utilities'; \
             assert ws['B2'].value==1850.5; \
             assert ws['B4'].value=='=SUM(B2:B3)'; \
             assert ws['A6'].value=='Merged Note 🚀'; \
             assert ws['A1'].font.bold is True; \
             wb2=openpyxl.load_workbook('{}', data_only=True); \
             assert wb2['Budget']['B4'].value==2270.75; \
             print('openpyxl OK')",
            tmp.display(),
            tmp.display()
        ))
        .status()
        .expect("run python3 openpyxl validator");
    assert!(status.success(), "openpyxl failed to validate Gridlet-written XLSX!");
    let _ = std::fs::remove_file(&tmp);
}

// ======================= ODS =======================

#[test]
fn ods_read_and_write_roundtrip() {
    let wb = io::load_workbook(&fixture("multi_sheet.ods")).expect("load ods");
    assert_eq!(wb.sheets.len(), 2);
    let sh = &wb.sheets[0];
    // Repeated 1,048,000 empty tail rows must NOT expand!
    assert!(sh.used_bounds().0 <= 10);
    assert_eq!(sh.display_text(1, 0, wb.date_system), "Design  UI");
    assert_eq!(sh.display_text(2, 0, wb.date_system), "Build\nEngine");
    assert_eq!(sh.get_value(1, 2), &CellValue::Bool(true));
    assert_eq!(sh.display_text(1, 3, wb.date_system), "2026-12-20");
    // OpenFormula `of:=SUM([.B2:.B4])` evaluated!
    assert_eq!(sh.get_value(4, 1), &CellValue::Number(44.0));

    let tmp = std::env::temp_dir().join("gridlet_roundtrip_test.ods");
    io::save_workbook(&wb, &tmp, false).expect("save ods");
    let wb2 = io::load_workbook(&tmp).expect("reload ods");
    assert_eq!(wb2.sheets[0].display_text(1, 0, wb2.date_system), "Design  UI");
    assert_eq!(wb2.sheets[0].get_value(1, 1), &CellValue::Number(12.5));
    let _ = std::fs::remove_file(&tmp);
}

// ======================= FORMULAS =======================

#[test]
fn formula_engine_core_and_cycle_detection() {
    let mut wb = Workbook::new_blank();
    let sh = wb.active_mut();
    sh.name = "Calc".into();
    sh.set_value(0, 0, CellValue::Number(10.0));
    sh.set_value(1, 0, CellValue::Number(20.0));
    sh.set_value(2, 0, CellValue::Number(30.0));
    sh.set_value(0, 1, CellValue::Text("  hello  world  ".into()));

    let cases: &[(usize, usize, &str)] = &[
        (0, 2, "=SUM(A1:A3)"),
        (1, 2, "=AVERAGE(A1:A3)"),
        (2, 2, "=MIN(A1:A3)+MAX(A1:A3)"),
        (3, 2, "=2+3*4^2"),
        (4, 2, "=IF(A2>15,\"high\",\"low\")"),
        (5, 2, "=AND(A1>0,OR(A2=99,A3=30))"),
        (6, 2, "=NOT(FALSE)"),
        (7, 2, "=UPPER(TRIM(B1))"),
        (8, 2, "=LEFT(TRIM(B1),5)&\"!\"&RIGHT(TRIM(B1),5)"),
        (9, 2, "=MID(\"ABCDEF\",2,3)"),
        (10, 2, "=ROUND(3.14159,2)"),
        (11, 2, "=ABS(-42.5)"),
        (12, 2, "=COUNTIF(A1:A3,\">=20\")"),
        (13, 2, "=SUMIF(A1:A3,\">10\")"),
        (14, 2, "=IFERROR(1/0,999)"),
        (15, 2, "=10/0"),
        (16, 2, "=UNKNOWNFUNC(1)"),
        (17, 2, "=A1+C19"), // cycle with C19!
        (18, 2, "=C18+1"),
    ];
    for &(r, c, f) in cases {
        sh.set_formula(r, c, Some(f.into()));
    }
    formula::recalculate_workbook(&mut wb);
    let s = wb.active();
    assert_eq!(s.get_value(0, 2), &CellValue::Number(60.0));
    assert_eq!(s.get_value(1, 2), &CellValue::Number(20.0));
    assert_eq!(s.get_value(2, 2), &CellValue::Number(40.0));
    assert_eq!(s.get_value(3, 2), &CellValue::Number(50.0));
    assert_eq!(s.display_text(4, 2, wb.date_system), "high");
    assert_eq!(s.get_value(5, 2), &CellValue::Bool(true));
    assert_eq!(s.get_value(6, 2), &CellValue::Bool(true));
    assert_eq!(s.display_text(7, 2, wb.date_system), "HELLO WORLD");
    assert_eq!(s.display_text(8, 2, wb.date_system), "hello!world");
    assert_eq!(s.display_text(9, 2, wb.date_system), "BCD");
    assert_eq!(s.get_value(10, 2), &CellValue::Number(3.14));
    assert_eq!(s.get_value(11, 2), &CellValue::Number(42.5));
    assert_eq!(s.get_value(12, 2), &CellValue::Number(2.0));
    assert_eq!(s.get_value(13, 2), &CellValue::Number(50.0));
    assert_eq!(s.get_value(14, 2), &CellValue::Number(999.0));
    assert_eq!(s.get_value(15, 2), &CellValue::Error(CellError::Div0));
    assert_eq!(s.get_value(16, 2), &CellValue::Error(CellError::Name));
    assert_eq!(s.get_value(17, 2), &CellValue::Error(CellError::Cycle));
    assert_eq!(s.get_value(18, 2), &CellValue::Error(CellError::Cycle));

    // Relative formula shifting preserves `$` anchors and ignores quoted strings!
    assert_eq!(ops::shift_formula_refs("=SUM($A$1:B2)+\"B2\"", 3, 1), "=SUM($A$1:C5)+\"B2\"");
}

// ======================= FILTERING (DEEP TESTS) =======================

fn make_filter_sheet() -> Workbook {
    let mut wb = Workbook::new_blank();
    let rows = vec![
        vec!["Order", "Date", "Region", "Status", "Amount", "Customer"],
        vec!["O1", "2026-01-10", "North", "Paid", "$1,200.00", "Acme Corp"],
        vec!["O2", "2026-02-14", "South", "Overdue", "$450.00", "Beta Inc"],
        vec!["O3", "2026-03-01", "North", "Pending", "$3,500.00", ""],
        vec!["O4", "2026-04-20", "APAC", "Paid", "$890.50", "acme labs"],
        vec!["O5", "2026-05-05", "North", "Paid", "$150.00", "Gamma LLC"],
        vec!["O6", "2026-06-15", "East", "Overdue", "$2,100.00", "Delta Co"],
        vec!["O7", "2026-07-01", "South", "Paid", "$75.00", "Epsilon"],
        vec!["O8", "2026-08-19", "APAC", "Refunded", "$999.00", "Acme Corp"],
    ];
    for (r, row) in rows.into_iter().enumerate() {
        for (c, raw) in row.into_iter().enumerate() {
            wb.set_cell_input(0, r, c, raw);
        }
    }
    let ds = wb.date_system;
    filter::toggle_filter(wb.active_mut(), Some(0), ds);
    wb
}

#[test]
fn filter_values_blanks_and_cascading_counts() {
    let mut wb = make_filter_sheet();
    let ds = wb.date_system;

    // Filter Region = {North, APAC}
    let mut regions = HashSet::new();
    regions.insert("North".into());
    regions.insert("APAC".into());
    wb.active_mut().filter.as_mut().unwrap().set_column_filter(
        2,
        ColumnFilter { selected_values: Some(regions), ..Default::default() },
    );
    recompute_visible_rows(wb.active_mut(), ds);
    assert_eq!(wb.active().filtered_counts(), (5, 8));
    // Header row 0 ALWAYS visible!
    assert!(wb.active().is_row_visible(0));
    assert!(wb.active().is_row_visible(1));
    assert!(!wb.active().is_row_visible(2)); // South excluded

    // Cascading counts on Status (col 3): should reflect ONLY North & APAC rows!
    let status_vals = collect_column_values(wb.active(), 3, ds);
    let get_cnt = |k: &str| status_vals.iter().find(|v| v.key == k).map(|v| v.count).unwrap_or(0);
    assert_eq!(get_cnt("Paid"), 3); // O1, O4, O5
    assert_eq!(get_cnt("Pending"), 1); // O3
    assert_eq!(get_cnt("Refunded"), 1); // O8
    assert_eq!(get_cnt("Overdue"), 0); // none in North/APAC!

    // Add second filter: Status = {Paid}
    let mut paid = HashSet::new();
    paid.insert("Paid".into());
    wb.active_mut().filter.as_mut().unwrap().set_column_filter(
        3,
        ColumnFilter { selected_values: Some(paid), ..Default::default() },
    );
    recompute_visible_rows(wb.active_mut(), ds);
    assert_eq!(wb.active().filtered_counts(), (3, 8)); // O1, O4, O5

    // Copy visible rows TSV must ONLY contain header + O1, O4, O5!
    let tsv = ops::copy_range_tsv(
        wb.active(),
        RangeAddr::new(CellAddr::new(0, 0), CellAddr::new(8, 0)),
        ds,
    );
    assert_eq!(tsv, "Order\nO1\nO4\nO5");

    // Export filtered rows to CSV skips hidden rows!
    let tmp = std::env::temp_dir().join("gridlet_filtered_export.csv");
    io::save_workbook(&wb, &tmp, true).expect("export filtered csv");
    let reloaded = io::load_workbook(&tmp).expect("reload exported csv");
    assert_eq!(reloaded.active().used_bounds().0, 4); // header + 3 rows
    let _ = std::fs::remove_file(&tmp);

    // Filter Customer = blanks only!
    wb.active_mut().filter.as_mut().unwrap().clear_all();
    let mut blanks = HashSet::new();
    blanks.insert(String::new());
    wb.active_mut().filter.as_mut().unwrap().set_column_filter(
        5,
        ColumnFilter { selected_values: Some(blanks), ..Default::default() },
    );
    recompute_visible_rows(wb.active_mut(), ds);
    assert_eq!(wb.active().filtered_counts(), (1, 8));
    assert!(wb.active().is_row_visible(3)); // O3 has blank customer

    // One-click filter_by_cell_value helper
    let val = wb.active().get_value(2, 2).clone();
    let disp = wb.active().display_text(2, 2, ds);
    wb.active_mut().filter.as_mut().unwrap().clear_all();
    filter_by_cell_value(wb.active_mut(), 0, 2, &val, &disp, ds);
    assert_eq!(wb.active().filtered_counts(), (2, 8)); // South: O2, O7
}

#[test]
fn filter_all_condition_operators_and_quick_filter() {
    let mut wb = make_filter_sheet();
    let ds = wb.date_system;

    let run_cond = |wb: &mut Workbook, col: usize, op: ConditionOp, v1: &str, v2: &str, cs: bool| -> usize {
        wb.active_mut().filter.as_mut().unwrap().clear_all();
        wb.active_mut().filter.as_mut().unwrap().set_column_filter(
            col,
            ColumnFilter {
                selected_values: None,
                condition: Some(FilterCondition {
                    op,
                    value1: v1.into(),
                    value2: v2.into(),
                    case_sensitive: cs,
                }),
                selected_colors: None,
            },
        );
        recompute_visible_rows(wb.active_mut(), ds);
        wb.active().filtered_counts().0
    };

    assert_eq!(run_cond(&mut wb, 5, ConditionOp::Contains, "acme", "", false), 3); // O1, O4, O8
    assert_eq!(run_cond(&mut wb, 5, ConditionOp::Contains, "Acme", "", true), 2); // O1, O8 (case-sensitive!)
    assert_eq!(run_cond(&mut wb, 5, ConditionOp::NotContains, "acme", "", false), 5);
    assert_eq!(run_cond(&mut wb, 5, ConditionOp::StartsWith, "ac", "", false), 3);
    assert_eq!(run_cond(&mut wb, 5, ConditionOp::EndsWith, "Corp", "", false), 2);
    assert_eq!(run_cond(&mut wb, 2, ConditionOp::Equals, "North", "", false), 3);
    assert_eq!(run_cond(&mut wb, 2, ConditionOp::NotEquals, "North", "", false), 5);
    assert_eq!(run_cond(&mut wb, 5, ConditionOp::IsEmpty, "", "", false), 1);
    assert_eq!(run_cond(&mut wb, 5, ConditionOp::IsNotEmpty, "", "", false), 7);
    // Numeric conditions on formatted currency cells!
    assert_eq!(run_cond(&mut wb, 4, ConditionOp::GreaterThan, "1000", "", false), 3); // 1200, 3500, 2100
    assert_eq!(run_cond(&mut wb, 4, ConditionOp::GreaterOrEqual, "999", "", false), 4);
    assert_eq!(run_cond(&mut wb, 4, ConditionOp::LessThan, "500", "", false), 3); // 450, 150, 75
    assert_eq!(run_cond(&mut wb, 4, ConditionOp::LessOrEqual, "450", "", false), 3);
    assert_eq!(run_cond(&mut wb, 4, ConditionOp::Between, "400", "1200", false), 4); // 1200, 450, 890.5, 999
    // Date conditions!
    assert_eq!(run_cond(&mut wb, 1, ConditionOp::GreaterOrEqual, "2026-06-01", "", false), 3); // O6, O7, O8
    assert_eq!(run_cond(&mut wb, 1, ConditionOp::Between, "2026-02-01", "2026-04-30", false), 3); // O2, O3, O4

    // Global Quick Filter multi-token + quoted phrase!
    wb.active_mut().filter.as_mut().unwrap().clear_all();
    wb.active_mut().quick_filter = "\"acme\" paid".into();
    recompute_visible_rows(wb.active_mut(), ds);
    assert_eq!(wb.active().filtered_counts(), (2, 8)); // O1 (Acme Corp Paid), O4 (acme labs Paid)

    wb.active_mut().quick_filter.clear();
    recompute_visible_rows(wb.active_mut(), ds);
    assert_eq!(wb.active().filtered_counts(), (8, 8));
}

#[test]
fn sort_while_filtered_keeps_header_and_hidden_rows_safe() {
    let mut wb = make_filter_sheet();
    let ds = wb.date_system;
    let mut north = HashSet::new();
    north.insert("North".into());
    wb.active_mut().filter.as_mut().unwrap().set_column_filter(
        2,
        ColumnFilter { selected_values: Some(north), ..Default::default() },
    );
    recompute_visible_rows(wb.active_mut(), ds);

    // Sort visible rows (North: O1=1200, O3=3500, O5=150) ascending by Amount!
    ops::sort_sheet_by_col(wb.active_mut(), 4, SortOrder::Ascending, ds, true);
    // Header untouched
    assert_eq!(wb.active().display_text(0, 0, ds), "Order");
    // Hidden row O2 (row index 2) untouched!
    assert_eq!(wb.active().display_text(2, 0, ds), "O2");
    // North slots (rows 1, 3, 5) now sorted: O5 ($150), O1 ($1,200), O3 ($3,500)!
    assert_eq!(wb.active().display_text(1, 0, ds), "O5");
    assert_eq!(wb.active().display_text(3, 0, ds), "O1");
    assert_eq!(wb.active().display_text(5, 0, ds), "O3");

    // Descending puts blanks last too!
    wb.active_mut().filter.as_mut().unwrap().clear_all();
    recompute_visible_rows(wb.active_mut(), ds);
    ops::sort_sheet_by_col(wb.active_mut(), 5, SortOrder::Descending, ds, true);
    // Row 8 must be the blank customer row (O3)!
    assert_eq!(wb.active().display_text(8, 0, ds), "O3");
}

// ======================= SEARCH & REPLACE (DEEP TESTS) =======================

#[test]
fn search_plain_regex_formatted_unicode_formulas_and_replace_undo() {
    let mut wb = make_filter_sheet();
    let mut sh2 = Sheet::new("Archive");
    sh2.set_value(0, 0, CellValue::Text("Acme Old".into()));
    sh2.set_value(1, 0, CellValue::Text("สวัสดี Acme 🚀".into()));
    wb.sheets.push(sh2);
    // Formula cell referencing Amount
    wb.set_cell_input(0, 9, 4, "=SUM(E2:E9)");

    // 1. Plain case-insensitive search (current sheet)
    let m1 = search::find_all(&wb, &SearchOptions { query: "acme".into(), ..Default::default() }).unwrap();
    assert_eq!(m1.len(), 3); // O1, O4, O8

    // 2. Case-sensitive
    let m2 = search::find_all(&wb, &SearchOptions { query: "Acme".into(), match_case: true, ..Default::default() }).unwrap();
    assert_eq!(m2.len(), 2); // O1, O8

    // 3. Whole cell match
    let m3 = search::find_all(&wb, &SearchOptions { query: "acme corp".into(), entire_cell: true, ..Default::default() }).unwrap();
    assert_eq!(m3.len(), 2);

    // 4. All sheets including Unicode!
    let m4 = search::find_all(&wb, &SearchOptions { query: "acme".into(), scope: SearchScope::AllSheets, ..Default::default() }).unwrap();
    assert_eq!(m4.len(), 5);
    let m_thai = search::find_all(&wb, &SearchOptions { query: "สวัสดี".into(), scope: SearchScope::AllSheets, ..Default::default() }).unwrap();
    assert_eq!(m_thai.len(), 1);

    // 5. Formatted currency raw-number match ("1200" finds "$1,200.00"!)
    let m_num = search::find_all(&wb, &SearchOptions { query: "1200".into(), ..Default::default() }).unwrap();
    assert_eq!(m_num.len(), 1);
    assert_eq!((m_num[0].row, m_num[0].col), (1, 4));

    // 6. Search within formulas
    let m_f = search::find_all(&wb, &SearchOptions { query: "SUM(E2:E9)".into(), search_formulas: true, ..Default::default() }).unwrap();
    assert_eq!(m_f.len(), 1);
    assert_eq!((m_f[0].row, m_f[0].col), (9, 4));

    // 7. Regex search + capture group replace + invalid regex + ReDoS resistance!
    let m_re = search::find_all(&wb, &SearchOptions { query: r"^O[135]$".into(), use_regex: true, ..Default::default() }).unwrap();
    assert_eq!(m_re.len(), 3);
    assert!(search::find_all(&wb, &SearchOptions { query: "[unclosed".into(), use_regex: true, ..Default::default() }).is_err());

    // ReDoS safety check: classic exponential backtracking pattern completes instantly!
    let t0 = Instant::now();
    let pat = search::CompiledPattern::compile("(a+)+b", false, false, true).unwrap();
    assert!(!pat.is_match(&"a".repeat(35)));
    assert!(t0.elapsed().as_millis() < 200, "regex engine was too slow!");

    // Capture group replace inside Orders (O1 -> ORD-1, etc.) + atomic Undo/Redo!
    let mut history = History::new();
    let opts_re = SearchOptions {
        query: r"^O(\d+)$".into(),
        use_regex: true,
        scope: SearchScope::Selection(RangeAddr::new(CellAddr::new(1, 0), CellAddr::new(8, 0))),
        ..Default::default()
    };
    let (cnt, patches) = search::replace_all(&mut wb, &opts_re, "ORD-$1").unwrap();
    assert_eq!(cnt, 8);
    assert_eq!(wb.active().display_text(1, 0, wb.date_system), "ORD-1");
    assert_eq!(wb.active().display_text(8, 0, wb.date_system), "ORD-8");
    history.push(UndoEntry::MultiCells { patches, label: "Replace all".into() });

    history.undo(&mut wb.sheets);
    assert_eq!(wb.active().display_text(1, 0, wb.date_system), "O1");
    assert_eq!(wb.active().display_text(8, 0, wb.date_system), "O8");

    history.redo(&mut wb.sheets);
    assert_eq!(wb.active().display_text(1, 0, wb.date_system), "ORD-1");

    // 8. Search respects active filter (visible rows only vs include_filtered: true)!
    let mut paid = HashSet::new();
    paid.insert("Paid".into());
    wb.active_mut().filter.as_mut().unwrap().set_column_filter(
        3,
        ColumnFilter { selected_values: Some(paid), ..Default::default() },
    );
    let ds = wb.date_system;
    recompute_visible_rows(wb.active_mut(), ds);
    let vis_only = search::find_all(&wb, &SearchOptions { query: "acme".into(), include_filtered: false, ..Default::default() }).unwrap();
    assert_eq!(vis_only.len(), 2); // O1, O4 (O8 Refunded hidden!)
    let incl_hid = search::find_all(&wb, &SearchOptions { query: "acme".into(), include_filtered: true, ..Default::default() }).unwrap();
    assert_eq!(incl_hid.len(), 3); // O1, O4, O8
}

// ======================= STRUCTURAL OPS & AUTOFILL =======================

#[test]
fn insert_delete_rows_cols_and_autofill() {
    let mut wb = Workbook::new_blank();
    wb.set_cell_input(0, 0, 0, "Header");
    wb.set_cell_input(0, 0, 1, "Val");
    wb.set_cell_input(0, 1, 0, "Row1");
    wb.set_cell_input(0, 1, 1, "10");
    wb.set_cell_input(0, 2, 1, "20");
    let ds = wb.date_system;
    filter::toggle_filter(wb.active_mut(), Some(0), ds);
    wb.active_mut().filter.as_mut().unwrap().set_column_filter(
        1,
        ColumnFilter { selected_values: None, condition: Some(FilterCondition { op: ConditionOp::GreaterThan, value1: "0".into(), value2: "".into(), case_sensitive: false }), selected_colors: None },
    );

    // Insert column at col 0 shifts filter column 1 -> 2!
    ops::insert_col(wb.active_mut(), 0);
    assert!(wb.active().filter.as_ref().unwrap().is_col_filtered(2));
    // Delete col 0 shifts back 2 -> 1!
    ops::delete_col(wb.active_mut(), 0);
    assert!(wb.active().filter.as_ref().unwrap().is_col_filtered(1));

    // Autofill linear numeric series 10, 20 -> 30, 40, 50!
    ops::autofill_range(
        &mut wb,
        0,
        RangeAddr::new(CellAddr::new(1, 1), CellAddr::new(2, 1)),
        RangeAddr::new(CellAddr::new(1, 1), CellAddr::new(5, 1)),
    );
    assert_eq!(wb.active().get_value(3, 1), &CellValue::Number(30.0));
    assert_eq!(wb.active().get_value(4, 1), &CellValue::Number(40.0));
    assert_eq!(wb.active().get_value(5, 1), &CellValue::Number(50.0));
}

// ======================= PERFORMANCE & STRESS BENCHMARKS =======================

#[test]
fn stress_50k_csv_and_10k_xlsx_performance() {
    let t0 = Instant::now();
    let mut wb = io::load_workbook(&fixture("large_50k.csv")).expect("load 50k csv");
    let load_ms = t0.elapsed().as_millis();
    assert_eq!(wb.active().used_bounds(), (50_001, 12));

    // Enable filter & filter Status = "In Stock" + Margin > 40%
    let t1 = Instant::now();
    let ds = wb.date_system;
    filter::toggle_filter(wb.active_mut(), Some(0), ds);
    let mut st = HashSet::new();
    st.insert("In Stock".into());
    wb.active_mut().filter.as_mut().unwrap().set_column_filter(
        7,
        ColumnFilter { selected_values: Some(st), ..Default::default() },
    );
    wb.active_mut().filter.as_mut().unwrap().set_column_filter(
        10,
        ColumnFilter {
            selected_values: None,
            condition: Some(FilterCondition {
                op: ConditionOp::GreaterThan,
                value1: "40%".into(),
                value2: "".into(),
                case_sensitive: false,
            }),
            selected_colors: None,
        },
    );
    let ds = wb.date_system;
    recompute_visible_rows(wb.active_mut(), ds);
    let filter_ms = t1.elapsed().as_millis();
    let (shown, total) = wb.active().filtered_counts();
    assert_eq!(total, 50_000);
    assert!(shown > 1000 && shown < 15_000, "unexpected shown count {shown}");

    // Full search across filtered 50k rows
    let t2 = Instant::now();
    let hits = search::find_all(&wb, &SearchOptions { query: "Promo eligible".into(), ..Default::default() }).unwrap();
    let search_ms = t2.elapsed().as_millis();
    assert!(!hits.is_empty());

    // Load 10k-row openpyxl XLSX
    let t3 = Instant::now();
    let wb_x = io::load_workbook(&fixture("large_10k.xlsx")).expect("load 10k xlsx");
    let xlsx_ms = t3.elapsed().as_millis();
    assert_eq!(wb_x.active().used_bounds(), (10_001, 10));

    println!(
        "BENCH: 50k CSV load={load_ms}ms | multi-filter={filter_ms}ms ({shown}/{total} rows) | search={search_ms}ms ({} hits) | 10k XLSX load={xlsx_ms}ms",
        hits.len()
    );
    assert!(load_ms < 5000, "50k CSV load too slow: {load_ms}ms");
    assert!(filter_ms < 2000, "50k multi-filter too slow: {filter_ms}ms");
    assert!(search_ms < 1000, "50k search too slow: {search_ms}ms");
    assert!(xlsx_ms < 5000, "10k XLSX load too slow: {xlsx_ms}ms");
}

// ======================= VISUAL CAIRO/PANGO SNAPSHOT TEST =======================

#[test]
fn render_visual_snapshots_png() {
    let mut wb = io::load_workbook(&sample("sales_report_2026.xlsx")).expect("load sales sample");
    let ds = wb.date_system;
    // Render 1: Full sales sheet with AutoFilter enabled + active search ("Acme")
    let hits = search::find_all(&wb, &SearchOptions { query: "Acme".into(), ..Default::default() }).unwrap();
    let mut view = ViewState::default();
    view.active_row = hits[0].row;
    view.active_col = hits[0].col;
    view.selection = RangeAddr::single(CellAddr::new(hits[0].row, hits[0].col));
    for m in &hits {
        view.search_matches.insert((m.row, m.col));
    }
    view.active_match = Some((hits[0].row, hits[0].col));
    let out1 = Path::new("/tmp/gridlet_snapshot_sales.png");
    render::render_sheet_to_png(wb.active(), &view, ds, 1280, 620, out1).expect("render png 1");
    assert!(out1.exists());

    // Render 2: Filtered view (Status = "Overdue" OR "Pending" AND active search)
    let mut statuses = HashSet::new();
    statuses.insert("Overdue".into());
    statuses.insert("Pending".into());
    wb.active_mut().filter.as_mut().unwrap().set_column_filter(
        11,
        ColumnFilter { selected_values: Some(statuses), ..Default::default() },
    );
    recompute_visible_rows(wb.active_mut(), ds);
    let hits2 = search::find_all(&wb, &SearchOptions { query: "Hardware".into(), ..Default::default() }).unwrap();
    let mut view2 = ViewState::default();
    for m in &hits2 {
        view2.search_matches.insert((m.row, m.col));
    }
    if let Some(first) = hits2.first() {
        view2.active_row = first.row;
        view2.active_col = first.col;
        view2.selection = RangeAddr::new(
            CellAddr::new(first.row, 0),
            CellAddr::new(first.row, 6),
        );
        view2.active_match = Some((first.row, first.col));
    }
    let out2 = Path::new("/tmp/gridlet_snapshot_filtered.png");
    render::render_sheet_to_png(wb.active(), &view2, ds, 1280, 620, out2).expect("render png 2");
    assert!(out2.exists());
}

#[test]
fn save_all_formats_edit_overwrite_and_filtered_export() {
    let dir = std::env::temp_dir().join("gridlet_save_suite");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp save dir");

    // 1. Load real complex sales_report_2026.xlsx, edit, save XLSX, overwrite XLSX
    let mut wb = io::load_workbook(&sample("sales_report_2026.xlsx")).expect("load sales");
    let orig_rev = wb.sheets[1].get_value(3, 1).as_number().expect("orig gross rev");
    wb.set_cell_input(0, 1, 7, "100"); // Change Qty in row 2 from original to 100
    let edited_total = wb.sheets[0].get_value(1, 10).as_number().expect("recalc total");
    let new_rev = wb.sheets[1].get_value(3, 1).as_number().expect("recalc gross rev");
    assert!((new_rev - orig_rev).abs() > 1.0, "summary cross-sheet formula should recalc!");

    let xlsx_path = dir.join("edited_sales.xlsx");
    io::save_workbook(&wb, &xlsx_path, false).expect("save edited xlsx");
    // Overwrite same file atomically with another edit
    wb.set_cell_input(0, 1, 12, "Saved & Verified Note");
    io::save_workbook(&wb, &xlsx_path, false).expect("overwrite edited xlsx");

    // Confirm no leftover .tmp files in directory!
    for entry in std::fs::read_dir(&dir).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.contains(".gridlet.tmp"), "leftover tmp file found: {name}");
    }

    // Validate overwritten XLSX via Gridlet AND openpyxl (both formulas and cached values)
    let reloaded = io::load_workbook(&xlsx_path).expect("reload overwritten xlsx");
    assert_eq!(reloaded.sheets[0].get_value(1, 7), &CellValue::Number(100.0));
    assert_eq!(reloaded.sheets[0].display_text(1, 12, reloaded.date_system), "Saved & Verified Note");
    assert!((reloaded.sheets[1].get_value(3, 1).as_number().unwrap() - new_rev).abs() < 1e-4);

    let py_check = format!(
        "import openpyxl; \
         wf=openpyxl.load_workbook('{}', data_only=False); \
         wc=openpyxl.load_workbook('{}', data_only=True); \
         assert wf['Sales']['M2'].value=='Saved & Verified Note'; \
         assert wf['Sales']['H2'].value==100; \
         assert str(wf['Sales']['K2'].value).startswith('='); \
         assert abs(wc['Sales']['K2'].value - {}) < 1e-3; \
         assert abs(wc['Summary']['B4'].value - {}) < 1e-2; \
         print('SAVE_XLSX_OK')",
        xlsx_path.display(),
        xlsx_path.display(),
        edited_total,
        new_rev
    );
    let st = std::process::Command::new("python3").arg("-c").arg(&py_check).status().unwrap();
    assert!(st.success(), "openpyxl rejected saved/overwritten sales XLSX!");

    // 2. Filter Status = "Overdue" and export filtered rows as XLSX (must keep computed values, no broken formulas!)
    let mut overdue_set = HashSet::new();
    overdue_set.insert("Overdue".into());
    wb.active_mut().filter.as_mut().unwrap().set_column_filter(
        11,
        ColumnFilter { selected_values: Some(overdue_set), ..Default::default() },
    );
    let ds = wb.date_system;
    recompute_visible_rows(wb.active_mut(), ds);
    let (shown, _) = wb.active().filtered_counts();
    let expected_first_total = wb.active().build_view_rows(false)[1];
    let first_val = wb.active().get_value(expected_first_total, 10).as_number().unwrap();

    let filt_xlsx = dir.join("overdue_only.xlsx");
    io::save_workbook(&wb, &filt_xlsx, true).expect("export filtered xlsx");
    let py_filt = format!(
        "import openpyxl; \
         wb=openpyxl.load_workbook('{}', data_only=False); ws=wb['Sales']; \
         assert ws.max_row == {}, f'got {{ws.max_row}}'; \
         assert not isinstance(ws['K2'].value, str), f'formula leaked: {{ws[\"K2\"].value}}'; \
         assert abs(ws['K2'].value - {}) < 1e-3; \
         print('EXPORT_FILTERED_XLSX_OK')",
        filt_xlsx.display(),
        shown + 1,
        first_val
    );
    let st2 = std::process::Command::new("python3").arg("-c").arg(&py_filt).status().unwrap();
    assert!(st2.success(), "filtered XLSX export failed openpyxl check!");

    // 3. Save as CSV, TSV, PSV, ODS and reload each cleanly!
    let csv_p = dir.join("out.csv");
    let tsv_p = dir.join("out.tsv");
    let psv_p = dir.join("out.psv");
    let ods_p = dir.join("out.ods");
    io::save_workbook(&wb, &csv_p, false).expect("save csv");
    io::save_workbook(&wb, &tsv_p, false).expect("save tsv");
    io::save_workbook(&wb, &psv_p, false).expect("save psv");
    io::save_workbook(&wb, &ods_p, false).expect("save ods");

    for (p, expect_rows) in [(&csv_p, 121), (&tsv_p, 121), (&psv_p, 121), (&ods_p, 121)] {
        let r = io::load_workbook(p).expect("reload saved format");
        assert_eq!(r.sheets[0].used_bounds().0, expect_rows, "row mismatch in {}", p.display());
        assert_eq!(r.sheets[0].display_text(1, 12, r.date_system), "Saved & Verified Note");
    }

    // 4. Attempting to save directly to legacy .xls fails cleanly with helpful message (no panic)
    let xls_p = dir.join("nope.xls");
    let err = io::save_workbook(&wb, &xls_p, false).unwrap_err();
    assert!(err.to_string().contains(".xlsx"), "unexpected err: {err}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn filter_advanced_topn_avg_dups_colors_and_kind_detection() {
    let mut wb = make_filter_sheet();
    let ds = wb.date_system;

    // Smart column kind detection
    assert_eq!(filter::detect_column_kind(wb.active(), 1, ds), filter::ColumnKind::Date);
    assert_eq!(filter::detect_column_kind(wb.active(), 2, ds), filter::ColumnKind::Text);
    assert_eq!(filter::detect_column_kind(wb.active(), 4, ds), filter::ColumnKind::Numeric);
    assert_eq!(
        filter::detect_column_kind(wb.active(), 4, ds).sort_labels(),
        ("Sort Smallest → Largest", "Sort Largest → Smallest")
    );

    let run = |wb: &mut Workbook, col: usize, op: ConditionOp, v1: &str| -> usize {
        wb.active_mut().filter.as_mut().unwrap().clear_all();
        wb.active_mut().filter.as_mut().unwrap().set_column_filter(
            col,
            ColumnFilter {
                condition: Some(FilterCondition {
                    op,
                    value1: v1.into(),
                    value2: String::new(),
                    case_sensitive: false,
                }),
                ..Default::default()
            },
        );
        recompute_visible_rows(wb.active_mut(), ds);
        wb.active().filtered_counts().0
    };

    // Amounts: 1200, 450, 3500, 890.5, 150, 2100, 75, 999 (avg = 1170.5625)
    assert_eq!(run(&mut wb, 4, ConditionOp::TopN, "3"), 3); // 3500, 2100, 1200
    assert_eq!(run(&mut wb, 4, ConditionOp::BottomN, "2"), 2); // 75, 150
    assert_eq!(run(&mut wb, 4, ConditionOp::AboveAverage, ""), 3); // 1200, 3500, 2100
    assert_eq!(run(&mut wb, 4, ConditionOp::BelowAverage, ""), 5); // remaining 5

    // Duplicates & Unique on Region (North=3, South=2, APAC=2, East=1)
    assert_eq!(run(&mut wb, 2, ConditionOp::IsDuplicate, ""), 7);
    assert_eq!(run(&mut wb, 2, ConditionOp::IsUnique, ""), 1); // East

    // Text length filter on Customer
    assert_eq!(run(&mut wb, 5, ConditionOp::LengthGreaterThan, "8"), 4); // Acme Corp(9)x2, acme labs(9), Gamma LLC(9)
    assert_eq!(run(&mut wb, 5, ConditionOp::LengthLessThan, "8"), 2); // "" (0), Epsilon(7)

    // Value sort by frequency descending
    wb.active_mut().filter.as_mut().unwrap().clear_all();
    recompute_visible_rows(wb.active_mut(), ds);
    let mut vals = collect_column_values(wb.active(), 2, ds);
    filter::sort_value_counts(&mut vals, filter::ValueSortOrder::CountDesc);
    assert_eq!(vals[0].display, "North");
    assert_eq!(vals[0].count, 3);

    // Filter by cell fill color!
    let mut st_red = wb.active().get_style(2, 3).clone();
    st_red.bg_color = Some(Rgb(0xFCE8E6));
    wb.active_mut().set_style(2, 3, st_red.clone());
    wb.active_mut().set_style(6, 3, st_red);
    filter::filter_by_cell_color(wb.active_mut(), 0, 3, Some(Rgb(0xFCE8E6)), ds);
    assert_eq!(wb.active().filtered_counts(), (2, 8));
    let colors = filter::collect_column_colors(wb.active(), 3);
    assert_eq!(colors.len(), 2); // red + no fill
}

#[test]
fn ranked_search_best_to_worst_and_reset_filter_restores_order() {
    let mut wb = Workbook::new_blank();
    let rows = [
        ("Item", "Amount"),
        ("xacmepart", "10"),         // contains (mid-word)
        ("Global Acme Inc", "50"),   // word match
        ("Acme Corp", "30"),         // starts with
        ("acme", "20"),              // exact (ci)
        ("Acme", "40"),              // exact (case)
        ("acne clinic", "60"),       // fuzzy close match? Wait: subsequence "acne" != "acme" (good check below)
        ("Acmexyz", "70"),           // starts with (longer)
        ("North A_c_m_e", "80"),     // fuzzy tight subsequence!
    ];
    for (r, (a, b)) in rows.iter().enumerate() {
        wb.set_cell_input(0, r, 0, a);
        wb.set_cell_input(0, r, 1, b);
    }

    let ranked = search::find_all_ranked(
        &wb,
        &SearchOptions { query: "Acme".into(), ..Default::default() },
        true,
    )
    .expect("ranked search");
    let top_labels: Vec<&str> = ranked.iter().map(|m| m.item.display_value.as_str()).collect();
    // Exact case ("Acme") MUST beat exact ci ("acme"), which beats starts-with ("Acmexyz", "Acme Corp"),
    // which beats word match ("Global Acme Inc"), which beats mid-word ("xacmepart"), which beats fuzzy ("North A_c_m_e")!
    assert_eq!(top_labels[0], "Acme");
    assert_eq!(top_labels[1], "acme");
    assert_eq!(ranked[0].kind, search::MatchKind::Exact);
    assert_eq!(ranked[2].kind, search::MatchKind::StartsWith);
    assert_eq!(top_labels[4], "Global Acme Inc");
    assert_eq!(ranked[4].kind, search::MatchKind::WordMatch);
    assert_eq!(top_labels[5], "xacmepart");
    assert_eq!(ranked[5].kind, search::MatchKind::Contains);
    assert_eq!(top_labels[6], "North A_c_m_e");
    assert_eq!(ranked[6].kind, search::MatchKind::Fuzzy);

    // Filter + Sort + Edit + Reset filter must clear filters AND restore original pre-sort order (preserving edit!)
    let ds = wb.date_system;
    filter::toggle_filter(wb.active_mut(), Some(0), ds);
    ops::sort_sheet_by_col(wb.active_mut(), 1, SortOrder::Descending, ds, true);
    assert_eq!(wb.active().display_text(1, 0, ds), "North A_c_m_e"); // 80 moved to row 1!
    wb.set_cell_input(0, 1, 0, "North A_c_m_e EDITED"); // edit while sorted!
    assert!(wb.active().is_sorted());

    let mut set = HashSet::new();
    set.insert("North A_c_m_e EDITED".into());
    wb.active_mut().filter.as_mut().unwrap().set_column_filter(
        0,
        ColumnFilter { selected_values: Some(set), ..Default::default() },
    );
    recompute_visible_rows(wb.active_mut(), ds);
    assert_eq!(wb.active().filtered_counts().0, 1);

    // Reset!
    assert!(ops::reset_filters_and_order(wb.active_mut(), ds));
    assert!(!wb.active().has_active_filter());
    assert!(!wb.active().is_sorted());
    assert_eq!(wb.active().display_text(1, 0, ds), "xacmepart"); // row 1 restored!
    assert_eq!(wb.active().display_text(8, 0, ds), "North A_c_m_e EDITED"); // edit preserved at original row 8!
}
