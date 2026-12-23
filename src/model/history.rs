use super::{CellStyle, CellValue, Sheet};

const MAX_UNDO_STEPS: usize = 150;
const MAX_SNAPSHOT_CELLS: usize = 200_000;

#[derive(Debug, Clone)]
pub struct CellSnapshot {
    pub row: usize,
    pub col: usize,
    pub value: CellValue,
    pub formula: Option<String>,
    pub style_id: u32,
}

#[derive(Debug, Clone)]
pub enum UndoEntry {
    /// Compact reversible patch of individual cells on one sheet.
    Cells {
        sheet_idx: usize,
        before: Vec<CellSnapshot>,
        after: Vec<CellSnapshot>,
        /// Any newly created styles are already in `style_table` so style IDs stay valid.
        label: String,
    },
    /// Multi-sheet cell patches (e.g. Replace All across all sheets).
    MultiCells {
        patches: Vec<(usize, Vec<CellSnapshot>, Vec<CellSnapshot>)>,
        label: String,
    },
    /// Full sheet snapshot (used for sort, insert/delete row/col, merge changes).
    SheetSnapshot {
        sheet_idx: usize,
        before: Box<Sheet>,
        after: Box<Sheet>,
        label: String,
    },
}

impl UndoEntry {
    pub fn label(&self) -> &str {
        match self {
            UndoEntry::Cells { label, .. } => label,
            UndoEntry::MultiCells { label, .. } => label,
            UndoEntry::SheetSnapshot { label, .. } => label,
        }
    }
}

#[derive(Debug, Default)]
pub struct History {
    undo_stack: Vec<UndoEntry>,
    redo_stack: Vec<UndoEntry>,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo_stack.last().map(|e| e.label())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo_stack.last().map(|e| e.label())
    }

    pub fn push(&mut self, entry: UndoEntry) {
        self.redo_stack.clear();
        if self.undo_stack.len() >= MAX_UNDO_STEPS {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(entry);
    }

    pub fn can_snapshot_sheet(sheet: &Sheet) -> bool {
        let approx_cells: usize = sheet.rows.iter().map(|r| r.len()).sum();
        approx_cells <= MAX_SNAPSHOT_CELLS
    }

    pub fn snapshot_cell(sheet: &Sheet, row: usize, col: usize) -> CellSnapshot {
        CellSnapshot {
            row,
            col,
            value: sheet.get_value(row, col).clone(),
            formula: sheet.get_formula(row, col).map(str::to_string),
            style_id: sheet.styles.get(&(row, col)).copied().unwrap_or(0),
        }
    }

    pub fn undo(&mut self, sheets: &mut [Sheet]) -> Option<usize> {
        let entry = self.undo_stack.pop()?;
        let affected_sheet = match &entry {
            UndoEntry::Cells { sheet_idx, before, .. } => {
                if let Some(s) = sheets.get_mut(*sheet_idx) {
                    apply_snapshots(s, before);
                }
                *sheet_idx
            }
            UndoEntry::MultiCells { patches, .. } => {
                let first = patches.first().map(|p| p.0).unwrap_or(0);
                for (si, before, _) in patches {
                    if let Some(s) = sheets.get_mut(*si) {
                        apply_snapshots(s, before);
                    }
                }
                first
            }
            UndoEntry::SheetSnapshot { sheet_idx, before, .. } => {
                if let Some(s) = sheets.get_mut(*sheet_idx) {
                    *s = (**before).clone();
                    s.rebuild_style_lookup();
                }
                *sheet_idx
            }
        };
        self.redo_stack.push(entry);
        Some(affected_sheet)
    }

    pub fn redo(&mut self, sheets: &mut [Sheet]) -> Option<usize> {
        let entry = self.redo_stack.pop()?;
        let affected_sheet = match &entry {
            UndoEntry::Cells { sheet_idx, after, .. } => {
                if let Some(s) = sheets.get_mut(*sheet_idx) {
                    apply_snapshots(s, after);
                }
                *sheet_idx
            }
            UndoEntry::MultiCells { patches, .. } => {
                let first = patches.first().map(|p| p.0).unwrap_or(0);
                for (si, _, after) in patches {
                    if let Some(s) = sheets.get_mut(*si) {
                        apply_snapshots(s, after);
                    }
                }
                first
            }
            UndoEntry::SheetSnapshot { sheet_idx, after, .. } => {
                if let Some(s) = sheets.get_mut(*sheet_idx) {
                    *s = (**after).clone();
                    s.rebuild_style_lookup();
                }
                *sheet_idx
            }
        };
        self.undo_stack.push(entry);
        Some(affected_sheet)
    }
}

fn apply_snapshots(sheet: &mut Sheet, snaps: &[CellSnapshot]) {
    for snap in snaps {
        sheet.set_value(snap.row, snap.col, snap.value.clone());
        sheet.set_formula(snap.row, snap.col, snap.formula.clone());
        sheet.set_style_id(snap.row, snap.col, snap.style_id);
    }
    sheet.recompute_max_col();
}

/// Helper to build a single-cell undo entry after capturing `before`.
pub fn make_style_patch(sheet: &mut Sheet, cells: &[(usize, usize)], mut f: impl FnMut(&mut CellStyle)) -> (Vec<CellSnapshot>, Vec<CellSnapshot>) {
    let mut before = Vec::with_capacity(cells.len());
    let mut after = Vec::with_capacity(cells.len());
    for &(r, c) in cells {
        before.push(History::snapshot_cell(sheet, r, c));
        let mut st = sheet.get_style(r, c).clone();
        f(&mut st);
        sheet.set_style(r, c, st);
        after.push(History::snapshot_cell(sheet, r, c));
    }
    (before, after)
}
