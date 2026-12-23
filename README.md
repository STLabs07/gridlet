# Gridlet

A fast, lightweight, native Linux spreadsheet viewer and editor built with **Rust + GTK4 + Cairo/Pango**, designed specifically for Linux Mint / Cinnamon with a clean Google Sheets-inspired interface and zero bloat.

![Gridlet with a sales workbook open](docs/screenshot.png)

## Features

- **Formats**: Reads and writes `.xlsx`, `.xlsm`, `.ods`, `.csv`, `.tsv`, `.psv` (auto-detects delimiter, strips UTF-8 BOM, falls back to Windows-1252/Latin-1, detects misnamed files via magic bytes). Also reads legacy binary `.xls` via system `python3` + `xlrd` when installed.
- **Google Sheets look & feel**: Rounded pill toolbar, crisp virtualized gridlines, frozen header rows/columns, blue active cell & fill handle (drag to autofill linear series/formulas!), column/row resizing (double-click divider to auto-fit), inline cell editing, formula bar with jumpable Name Box, sheet tabs, live Quick Stats pill (`Sum`, `Avg`, `Count`).
- **Auto-Filter (`Ctrl+Shift+L`)**:
  - Header filter buttons showing green indicator when active
  - Cascading distinct value checklist with `(Blanks)`, occurrence counts, live value search, `Select all` / `Clear`
  - Condition filters (`contains`, `starts/ends with`, `equal`, `empty`, `>`, `>=`, `<`, `<=`, `between`, case-sensitivity) across text, numbers, currency, percentages, and dates
  - Type-aware sorting (`A→Z` / `Z→A`) that respects header rows and hidden rows
  - **Quick Filter Bar (`Ctrl+Shift+F`)** for instant multi-token live filtering across all columns
  - `Ctrl+C` copies **only visible rows**, and `File → Export filtered rows as…` exports only matching rows
- **Search & Replace (`Ctrl+F` / `Ctrl+H`)**:
  - Floating top-right Find Bar with live `X of Y` match count, green highlight of all matches, wrap-around `Enter` / `Shift+Enter` navigation
  - Match case, whole cell, linear-time ReDoS-safe Unicode regex (with `$1` capture replacement), search within formulas, search raw numeric values behind currency formatting, multi-sheet & selected-range scope, visible-only vs include filtered rows
  - Clickable match list and atomic Undo/Redo for Replace All
- **Everyday basics only (no bloatware)**: `SUM`, `AVERAGE`, `COUNT`, `COUNTA`, `COUNTBLANK`, `MIN`, `MAX`, `ROUND`, `ABS`, `IF`, `IFERROR`, `AND`, `OR`, `NOT`, `CONCAT`, `LEN`, `LOWER`, `UPPER`, `TRIM`, `LEFT`, `RIGHT`, `MID`, `COUNTIF`, `SUMIF`, circular reference detection, Undo/Redo, bold/italic/underline/strikethrough, text/fill colors, borders, alignment, wrap, number formats, atomic crash-safe saves (`tmp` + `fsync` + `rename`).

## Install

Needs Linux with GTK 4.14+ (Ubuntu 24.04, Mint 22 or newer) and stable Rust via [rustup](https://rustup.rs).

```bash
sudo apt install build-essential pkg-config libgtk-4-dev
git clone https://github.com/STLabs07/gridlet.git
cd gridlet
cargo run --release -- samples/sales_report_2026.xlsx

./install.sh    # optional: app menu entry, Desktop icon and `gridlet` command in ~/.local
```

Run the tests with `cargo test --release` (some of them use `python3` with `openpyxl` to check the saved files).

## Sample Files

See `samples/` for ready-to-open examples:
- `sales_report_2026.xlsx` — Multi-sheet workbook with cross-sheet formulas, AutoFilter, frozen header, and formatting
- `expenses_tracker.csv` — CSV with quotes, commas, currencies, percentages, and multiline notes
- `european_orders.csv` — Semicolon-delimited UTF-8 BOM CSV with accents and leading-zero postal codes
- `project_tasks.ods` — Multi-sheet OpenDocument Spreadsheet with formulas
- `inventory_25k.csv` — 25,000-row dataset for testing instant filtering and search

## License

[MIT](LICENSE)
