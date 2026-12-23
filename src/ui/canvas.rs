use std::cell::RefCell;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::model::address::{CellAddr, RangeAddr};
use crate::model::format::format_for_edit;
use crate::model::history::{History, UndoEntry};
use crate::model::ops::{self, SortOrder};
use crate::model::CellValue;
use crate::ui::filter_popover::{perform_sort, show_column_filter_popover};
use crate::ui::render::{self, HitTarget};
use crate::ui::state::SharedState;

#[derive(Debug, Clone)]
enum DragMode {
    None,
    Selecting { anchor: CellAddr },
    SelectingCols { anchor_col: usize },
    SelectingRows { anchor_row: usize },
    ResizingCol { col: usize, start_x: f64, orig_w: f64 },
    ResizingRow { row: usize, start_y: f64, orig_h: f64 },
    Filling { source: RangeAddr },
}

/// Build the scrollable interactive spreadsheet canvas wrapped in an overlay supporting:
/// - pixel-exact inline editing
/// - floating Find bar slot
/// - native horizontal/vertical scrollbars
pub fn build_canvas_area(
    state: SharedState,
    on_sync_ui: Rc<dyn Fn()>,
) -> (gtk::Box, gtk::Overlay, gtk::DrawingArea, gtk::Entry) {
    let canvas = gtk::DrawingArea::new();
    canvas.set_hexpand(true);
    canvas.set_vexpand(true);
    canvas.set_focusable(true);
    canvas.set_can_focus(true);

    let overlay = gtk::Overlay::new();
    overlay.set_hexpand(true);
    overlay.set_vexpand(true);
    overlay.set_child(Some(&canvas));

    // Inline floating editor placed inside a Fixed container that passes through events outside the editor!
    let editor_fixed = gtk::Fixed::new();
    editor_fixed.set_hexpand(true);
    editor_fixed.set_vexpand(true);
    editor_fixed.set_can_target(false);

    let inline_editor = gtk::Entry::new();
    inline_editor.add_css_class("inline-cell-editor");
    inline_editor.set_visible(false);
    inline_editor.set_can_target(true);
    editor_fixed.put(&inline_editor, 0.0, 0.0);
    overlay.add_overlay(&editor_fixed);

    // Scrollbars
    let h_adj = gtk::Adjustment::new(0.0, 0.0, 1000.0, 40.0, 200.0, 400.0);
    let v_adj = gtk::Adjustment::new(0.0, 0.0, 1000.0, 24.0, 200.0, 400.0);
    let hscroll = gtk::Scrollbar::new(gtk::Orientation::Horizontal, Some(&h_adj));
    let vscroll = gtk::Scrollbar::new(gtk::Orientation::Vertical, Some(&v_adj));

    let grid_shell = gtk::Box::new(gtk::Orientation::Vertical, 0);
    grid_shell.set_hexpand(true);
    grid_shell.set_vexpand(true);
    let top_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    top_row.set_hexpand(true);
    top_row.set_vexpand(true);
    top_row.append(&overlay);
    top_row.append(&vscroll);
    grid_shell.append(&top_row);
    grid_shell.append(&hscroll);

    // Save handles
    {
        let mut s = state.borrow_mut();
        s.widgets.canvas = Some(canvas.clone());
        s.widgets.canvas_overlay = Some(overlay.clone());
        s.widgets.inline_editor = Some(inline_editor.clone());
        s.widgets.hscroll = Some(hscroll.clone());
        s.widgets.vscroll = Some(vscroll.clone());
        s.widgets.h_adj = Some(h_adj.clone());
        s.widgets.v_adj = Some(v_adj.clone());
    }

    let drag_mode: Rc<RefCell<DragMode>> = Rc::new(RefCell::new(DragMode::None));

    // Pure draw function (NEVER mutate sibling Adjustment during GTK4 snapshot phase!)
    {
        let st = state.clone();
        canvas.set_draw_func(move |_area, cr, width, height| {
            let s = st.borrow();
            let sheet = s.wb.active();
            render::render_sheet(cr, sheet, &s.view_rows, &s.view, s.wb.date_system, width as f64, height as f64);
        });
    }

    // Update scrollbar geometry cleanly on canvas resize
    {
        let st = state.clone();
        canvas.connect_resize(move |_, w, h| {
            sync_scrollbars_with_size(&st, w as f64, h as f64);
        });
    }

    // Scrollbar adjustments -> state.view.scroll_{x,y}
    {
        let st = state.clone();
        let cv = canvas.clone();
        let ed = inline_editor.clone();
        h_adj.connect_value_changed(move |adj| {
            if st.borrow().syncing_scroll {
                return;
            }
            if gtk::prelude::WidgetExt::is_visible(&ed) {
                commit_inline_edit(&st, &ed, 0, 0);
            }
            st.borrow_mut().view.scroll_x = adj.value().max(0.0);
            cv.queue_draw();
        });
    }
    {
        let st = state.clone();
        let cv = canvas.clone();
        let ed = inline_editor.clone();
        v_adj.connect_value_changed(move |adj| {
            if st.borrow().syncing_scroll {
                return;
            }
            if gtk::prelude::WidgetExt::is_visible(&ed) {
                commit_inline_edit(&st, &ed, 0, 0);
            }
            st.borrow_mut().view.scroll_y = adj.value().max(0.0);
            cv.queue_draw();
        });
    }

    // Mouse wheel scrolling (Shift+wheel or horizontal wheel -> horizontal scroll; Ctrl+wheel -> zoom!)
    let scroll_ctrl = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
    {
        let st = state.clone();
        let cv = canvas.clone();
        let ed = inline_editor.clone();
        let cb = on_sync_ui.clone();
        scroll_ctrl.connect_scroll(move |ctrl, dx, dy| {
            let mods = ctrl.current_event_state();
            if mods.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
                let mut s = st.borrow_mut();
                let step = if dy < 0.0 { 0.1 } else { -0.1 };
                s.view.zoom = (s.view.zoom + step).clamp(0.5, 2.5);
                drop(s);
                cb();
                cv.queue_draw();
                return gtk::glib::Propagation::Stop;
            }
            if gtk::prelude::WidgetExt::is_visible(&ed) {
                commit_inline_edit(&st, &ed, 0, 0);
            }
            let mut s = st.borrow_mut();
            let sheet = s.wb.active();
            let total_w = render::total_content_width(sheet);
            let total_h = render::total_content_height(sheet, &s.view_rows);
            let z = s.view.zoom;
            let page_w = ((cv.width() as f64 - render::row_header_width(sheet, z)) / z).max(1.0);
            let page_h = ((cv.height() as f64 - render::col_header_height(z)) / z).max(1.0);
            let max_x = (total_w - page_w).max(0.0);
            let max_y = (total_h - page_h).max(0.0);

            if mods.contains(gtk::gdk::ModifierType::SHIFT_MASK) && dx.abs() < 0.01 {
                s.view.scroll_x = (s.view.scroll_x + dy * 64.0).clamp(0.0, max_x);
            } else {
                s.view.scroll_x = (s.view.scroll_x + dx * 64.0).clamp(0.0, max_x);
                s.view.scroll_y = (s.view.scroll_y + dy * 56.0).clamp(0.0, max_y);
            }
            drop(s);
            sync_scrollbars(&st);
            cv.queue_draw();
            gtk::glib::Propagation::Stop
        });
    }
    canvas.add_controller(scroll_ctrl);

    // Pointer motion -> dynamic cursor + filter button hover highlight
    let motion_ctrl = gtk::EventControllerMotion::new();
    {
        let st = state.clone();
        let cv = canvas.clone();
        motion_ctrl.connect_motion(move |_, px, py| {
            let mut s = st.borrow_mut();
            let w = cv.width() as f64;
            let h = cv.height() as f64;
            let hit = render::hit_test(s.wb.active(), &s.view_rows, &s.view, px, py, w, h);
            let mut new_hover = None;
            let cursor_name = match hit {
                HitTarget::ColResizeBorder { .. } => "col-resize",
                HitTarget::RowResizeBorder { .. } => "row-resize",
                HitTarget::FillHandle => "crosshair",
                HitTarget::FilterButton { col, .. } => {
                    new_hover = Some(col);
                    "pointer"
                }
                _ => "cell",
            };
            cv.set_cursor_from_name(Some(cursor_name));
            if s.view.hover_filter_col != new_hover {
                s.view.hover_filter_col = new_hover;
                cv.queue_draw();
            }
        });
    }
    canvas.add_controller(motion_ctrl);

    // Primary click / double-click / drag gesture
    let drag_gesture = gtk::GestureDrag::new();
    drag_gesture.set_button(1);
    let click_gesture = gtk::GestureClick::new();
    click_gesture.set_button(1);

    {
        let st = state.clone();
        let dm = drag_mode.clone();
        let cv = canvas.clone();
        let ed = inline_editor.clone();
        let ef = editor_fixed.clone();
        let cb = on_sync_ui.clone();
        click_gesture.connect_pressed(move |gest, n_press, px, py| {
            if n_press == 2 {
                // Double-click: auto-fit column width on border, or open inline editor on cell!
                let hit = {
                    let s = st.borrow();
                    render::hit_test(s.wb.active(), &s.view_rows, &s.view, px, py, cv.width() as f64, cv.height() as f64)
                };
                match hit {
                    HitTarget::ColResizeBorder { col } => {
                        auto_fit_column(&st, col);
                        cb();
                    }
                    HitTarget::Cell { row, col } => {
                        start_inline_edit(&st, &ed, &ef, row, col, None);
                    }
                    _ => {}
                }
                *dm.borrow_mut() = DragMode::None;
                return;
            }
            let _ = gest;
        });
    }

    {
        let st = state.clone();
        let dm = drag_mode.clone();
        let cv = canvas.clone();
        let ed = inline_editor.clone();
        let cb = on_sync_ui.clone();
        drag_gesture.connect_drag_begin(move |gest, px, py| {
            if gtk::prelude::WidgetExt::is_visible(&ed) {
                commit_inline_edit(&st, &ed, 0, 0);
            }
            cv.grab_focus();
            let mods = gest.current_event_state();
            let shift = mods.contains(gtk::gdk::ModifierType::SHIFT_MASK);

            let hit = {
                let s = st.borrow();
                render::hit_test(s.wb.active(), &s.view_rows, &s.view, px, py, cv.width() as f64, cv.height() as f64)
            };

            match hit {
                HitTarget::FilterButton { col, x, y, w, h } => {
                    *dm.borrow_mut() = DragMode::None;
                    show_column_filter_popover(st.clone(), col, x, y, w, h, cb.clone());
                }
                HitTarget::Corner => {
                    let mut s = st.borrow_mut();
                    let last_r = s.wb.active().display_row_count().saturating_sub(1);
                    let last_c = s.wb.active().display_col_count().saturating_sub(1);
                    s.view.selection = RangeAddr::new(CellAddr::new(0, 0), CellAddr::new(last_r, last_c));
                    *dm.borrow_mut() = DragMode::None;
                    drop(s);
                    cb();
                }
                HitTarget::ColResizeBorder { col } => {
                    let orig_w = st.borrow().wb.active().col_width(col);
                    *dm.borrow_mut() = DragMode::ResizingCol { col, start_x: px, orig_w };
                }
                HitTarget::RowResizeBorder { row } => {
                    let orig_h = st.borrow().wb.active().row_height(row);
                    *dm.borrow_mut() = DragMode::ResizingRow { row, start_y: py, orig_h };
                }
                HitTarget::ColHeader { col } => {
                    let mut s = st.borrow_mut();
                    let last_r = s.wb.active().display_row_count().saturating_sub(1);
                    if shift {
                        let a_col = s.view.active_col;
                        s.view.selection = RangeAddr::new(CellAddr::new(0, a_col), CellAddr::new(last_r, col));
                    } else {
                        s.view.active_col = col;
                        s.view.active_row = s.view_rows.first().copied().unwrap_or(0);
                        s.view.selection = RangeAddr::new(CellAddr::new(0, col), CellAddr::new(last_r, col));
                    }
                    *dm.borrow_mut() = DragMode::SelectingCols { anchor_col: col };
                    drop(s);
                    cb();
                }
                HitTarget::RowHeader { row } => {
                    let mut s = st.borrow_mut();
                    let last_c = s.wb.active().display_col_count().saturating_sub(1);
                    if shift {
                        let a_row = s.view.active_row;
                        s.view.selection = RangeAddr::new(CellAddr::new(a_row, 0), CellAddr::new(row, last_c));
                    } else {
                        s.view.active_row = row;
                        s.view.active_col = 0;
                        s.view.selection = RangeAddr::new(CellAddr::new(row, 0), CellAddr::new(row, last_c));
                    }
                    *dm.borrow_mut() = DragMode::SelectingRows { anchor_row: row };
                    drop(s);
                    cb();
                }
                HitTarget::FillHandle => {
                    let src = st.borrow().view.selection;
                    st.borrow_mut().view.fill_preview = Some(src);
                    *dm.borrow_mut() = DragMode::Filling { source: src };
                }
                HitTarget::Cell { row, col } => {
                    let mut s = st.borrow_mut();
                    let addr = CellAddr::new(row, col);
                    if shift {
                        let anchor = CellAddr::new(s.view.active_row, s.view.active_col);
                        s.view.selection = RangeAddr::new(anchor, addr);
                        *dm.borrow_mut() = DragMode::Selecting { anchor };
                    } else {
                        s.view.active_row = row;
                        s.view.active_col = col;
                        s.view.selection = RangeAddr::single(addr);
                        *dm.borrow_mut() = DragMode::Selecting { anchor: addr };
                    }
                    drop(s);
                    cb();
                }
            }
        });
    }

    {
        let st = state.clone();
        let dm = drag_mode.clone();
        let cv = canvas.clone();
        let cb = on_sync_ui.clone();
        drag_gesture.connect_drag_update(move |gest, ox, oy| {
            let Some((sx, sy)) = gest.start_point() else {
                return;
            };
            let px = sx + ox;
            let py = sy + oy;
            let mode = dm.borrow().clone();
            match mode {
                DragMode::None => {}
                DragMode::ResizingCol { col, start_x, orig_w } => {
                    let mut s = st.borrow_mut();
                    let z = s.view.zoom;
                    let new_w = (orig_w + (px - start_x) / z).clamp(28.0, 640.0);
                    s.wb.active_mut().col_widths.insert(col, new_w);
                    s.wb.dirty = true;
                    cv.queue_draw();
                }
                DragMode::ResizingRow { row, start_y, orig_h } => {
                    let mut s = st.borrow_mut();
                    let z = s.view.zoom;
                    let new_h = (orig_h + (py - start_y) / z).clamp(18.0, 320.0);
                    s.wb.active_mut().row_heights.insert(row, new_h);
                    s.wb.dirty = true;
                    cv.queue_draw();
                }
                DragMode::Selecting { anchor } => {
                    let mut s = st.borrow_mut();
                    let hit = render::hit_test(s.wb.active(), &s.view_rows, &s.view, px, py, cv.width() as f64, cv.height() as f64);
                    let opt_rc = match hit {
                        HitTarget::Cell { row, col } => Some((row, col)),
                        HitTarget::FilterButton { col, .. } => {
                            let hdr = s.wb.active().filter.as_ref().map(|f| f.header_row).unwrap_or(0);
                            Some((hdr, col))
                        }
                        _ => None,
                    };
                    if let Some((r, col)) = opt_rc {
                        let new_sel = RangeAddr::new(anchor, CellAddr::new(r, col));
                        if s.view.selection != new_sel {
                            s.view.selection = new_sel;
                            drop(s);
                            cb();
                        }
                    }
                }
                DragMode::SelectingCols { anchor_col } => {
                    let mut s = st.borrow_mut();
                    let hit = render::hit_test(s.wb.active(), &s.view_rows, &s.view, px, py, cv.width() as f64, cv.height() as f64);
                    let col = match hit {
                        HitTarget::ColHeader { col } | HitTarget::ColResizeBorder { col } | HitTarget::Cell { col, .. } => col,
                        _ => return,
                    };
                    let last_r = s.wb.active().display_row_count().saturating_sub(1);
                    s.view.selection = RangeAddr::new(CellAddr::new(0, anchor_col), CellAddr::new(last_r, col));
                    drop(s);
                    cb();
                }
                DragMode::SelectingRows { anchor_row } => {
                    let mut s = st.borrow_mut();
                    let hit = render::hit_test(s.wb.active(), &s.view_rows, &s.view, px, py, cv.width() as f64, cv.height() as f64);
                    let row = match hit {
                        HitTarget::RowHeader { row } | HitTarget::RowResizeBorder { row } | HitTarget::Cell { row, .. } => row,
                        _ => return,
                    };
                    let last_c = s.wb.active().display_col_count().saturating_sub(1);
                    s.view.selection = RangeAddr::new(CellAddr::new(anchor_row, 0), CellAddr::new(row, last_c));
                    drop(s);
                    cb();
                }
                DragMode::Filling { source } => {
                    let mut s = st.borrow_mut();
                    let hit = render::hit_test(s.wb.active(), &s.view_rows, &s.view, px, py, cv.width() as f64, cv.height() as f64);
                    if let HitTarget::Cell { row, col } = hit {
                        let dr = if row > source.end.row {
                            row - source.end.row
                        } else if row < source.start.row {
                            source.start.row - row
                        } else {
                            0
                        };
                        let dc = if col > source.end.col {
                            col - source.end.col
                        } else if col < source.start.col {
                            source.start.col - col
                        } else {
                            0
                        };
                        let target = if dr >= dc && dr > 0 {
                            RangeAddr::new(
                                CellAddr::new(source.start.row.min(row), source.start.col),
                                CellAddr::new(source.end.row.max(row), source.end.col),
                            )
                        } else if dc > 0 {
                            RangeAddr::new(
                                CellAddr::new(source.start.row, source.start.col.min(col)),
                                CellAddr::new(source.end.row, source.end.col.max(col)),
                            )
                        } else {
                            source
                        };
                        s.view.fill_preview = Some(target);
                        cv.queue_draw();
                    }
                }
            }
        });
    }

    {
        let st = state.clone();
        let dm = drag_mode.clone();
        let cb = on_sync_ui.clone();
        drag_gesture.connect_drag_end(move |_, _, _| {
            let mode = std::mem::replace(&mut *dm.borrow_mut(), DragMode::None);
            if let DragMode::Filling { source } = mode {
                let target_opt = st.borrow_mut().view.fill_preview.take();
                if let Some(target) = target_opt
                    && target != source
                {
                    let mut s = st.borrow_mut();
                    let si = s.wb.active_sheet;
                    let can_snap = History::can_snapshot_sheet(s.wb.active());
                    let before = if can_snap {
                        Some(Box::new(s.wb.active().clone()))
                    } else {
                        None
                    };
                    ops::autofill_range(&mut s.wb, si, source, target);
                    let ds = s.wb.date_system;
                    crate::filter::recompute_visible_rows(s.wb.active_mut(), ds);
                    s.view.selection = target;
                    if let Some(b) = before {
                        let after = Box::new(s.wb.active().clone());
                        s.history.push(UndoEntry::SheetSnapshot {
                            sheet_idx: si,
                            before: b,
                            after,
                            label: "Autofill".into(),
                        });
                    }
                    s.refresh_view_rows();
                    s.refresh_search();
                }
                cb();
            }
        });
    }

    canvas.add_controller(drag_gesture);
    canvas.add_controller(click_gesture);

    // Right-click context menu!
    let rclick = gtk::GestureClick::new();
    rclick.set_button(3);
    {
        let st = state.clone();
        let cv = canvas.clone();
        let cb = on_sync_ui.clone();
        rclick.connect_pressed(move |_, _, px, py| {
            let hit = {
                let mut s = st.borrow_mut();
                let h = render::hit_test(s.wb.active(), &s.view_rows, &s.view, px, py, cv.width() as f64, cv.height() as f64);
                if let HitTarget::Cell { row, col } = h {
                    let addr = CellAddr::new(row, col);
                    if !s.view.selection.contains(addr) {
                        s.view.active_row = row;
                        s.view.active_col = col;
                        s.view.selection = RangeAddr::single(addr);
                    }
                }
                h
            };
            cb();
            let col_ctx = match hit {
                HitTarget::Cell { col, .. } | HitTarget::ColHeader { col } => col,
                _ => st.borrow().view.active_col,
            };
            show_context_menu(st.clone(), &cv, px, py, col_ctx, cb.clone());
        });
    }
    canvas.add_controller(rclick);

    // Inline editor keyboard handling (Enter, Shift+Enter, Tab, Shift+Tab, Escape)
    let ed_key = gtk::EventControllerKey::new();
    {
        let st = state.clone();
        let ed = inline_editor.clone();
        let cv = canvas.clone();
        let cb = on_sync_ui.clone();
        ed_key.connect_key_pressed(move |_, key, _, mods| {
            let shift = mods.contains(gtk::gdk::ModifierType::SHIFT_MASK);
            match key {
                gtk::gdk::Key::Escape => {
                    ed.set_visible(false);
                    st.borrow_mut().editing = None;
                    cv.grab_focus();
                    gtk::glib::Propagation::Stop
                }
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                    let dr = if shift { -1 } else { 1 };
                    commit_inline_edit(&st, &ed, dr, 0);
                    cv.grab_focus();
                    cb();
                    gtk::glib::Propagation::Stop
                }
                gtk::gdk::Key::Tab => {
                    let dc = if shift { -1 } else { 1 };
                    commit_inline_edit(&st, &ed, 0, dc);
                    cv.grab_focus();
                    cb();
                    gtk::glib::Propagation::Stop
                }
                _ => gtk::glib::Propagation::Proceed,
            }
        });
    }
    inline_editor.add_controller(ed_key);

    // Mirror inline editor text into formula bar live while typing!
    {
        let st = state.clone();
        let ed = inline_editor.clone();
        inline_editor.connect_changed(move |_| {
            let s = st.borrow();
            if s.editing.is_some() && !s.syncing_ui
                && let Some(fe) = s.widgets.formula_entry.clone()
            {
                let txt = ed.text().to_string();
                drop(s);
                st.borrow_mut().syncing_ui = true;
                fe.set_text(&txt);
                st.borrow_mut().syncing_ui = false;
            }
        });
    }

    // Canvas keyboard navigation & direct typing into cells!
    let cv_key = gtk::EventControllerKey::new();
    {
        let st = state.clone();
        let ed = inline_editor.clone();
        let ef = editor_fixed.clone();
        let cb = on_sync_ui.clone();
        cv_key.connect_key_pressed(move |_, key, _, mods| {
            let ctrl = mods.contains(gtk::gdk::ModifierType::CONTROL_MASK);
            let shift = mods.contains(gtk::gdk::ModifierType::SHIFT_MASK);
            let alt = mods.contains(gtk::gdk::ModifierType::ALT_MASK);

            if ctrl || alt {
                // Ctrl+Arrow jump to data edge handled here; global shortcuts handled by window actions!
                if ctrl && !alt {
                    match key {
                        gtk::gdk::Key::Up => {
                            jump_edge(&st, -1, 0, shift);
                            cb();
                            return gtk::glib::Propagation::Stop;
                        }
                        gtk::gdk::Key::Down => {
                            jump_edge(&st, 1, 0, shift);
                            cb();
                            return gtk::glib::Propagation::Stop;
                        }
                        gtk::gdk::Key::Left => {
                            jump_edge(&st, 0, -1, shift);
                            cb();
                            return gtk::glib::Propagation::Stop;
                        }
                        gtk::gdk::Key::Right => {
                            jump_edge(&st, 0, 1, shift);
                            cb();
                            return gtk::glib::Propagation::Stop;
                        }
                        gtk::gdk::Key::Home => {
                            let r = st.borrow().view_rows.first().copied().unwrap_or(0);
                            move_selection(&st, r, 0, shift);
                            cb();
                            return gtk::glib::Propagation::Stop;
                        }
                        gtk::gdk::Key::End => {
                            let (r, c) = {
                                let s = st.borrow();
                                let (ur, uc) = s.wb.active().used_bounds();
                                (ur.saturating_sub(1), uc.saturating_sub(1))
                            };
                            move_selection(&st, r, c, shift);
                            cb();
                            return gtk::glib::Propagation::Stop;
                        }
                        _ => {}
                    }
                }
                return gtk::glib::Propagation::Proceed;
            }

            match key {
                gtk::gdk::Key::Up => {
                    step_selection(&st, -1, 0, shift);
                    cb();
                    gtk::glib::Propagation::Stop
                }
                gtk::gdk::Key::Down => {
                    step_selection(&st, 1, 0, shift);
                    cb();
                    gtk::glib::Propagation::Stop
                }
                gtk::gdk::Key::Left => {
                    step_selection(&st, 0, -1, shift);
                    cb();
                    gtk::glib::Propagation::Stop
                }
                gtk::gdk::Key::Right => {
                    step_selection(&st, 0, 1, shift);
                    cb();
                    gtk::glib::Propagation::Stop
                }
                gtk::gdk::Key::Tab => {
                    step_selection(&st, 0, if shift { -1 } else { 1 }, false);
                    cb();
                    gtk::glib::Propagation::Stop
                }
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                    if shift {
                        step_selection(&st, -1, 0, false);
                        cb();
                    } else {
                        let (r, c) = {
                            let s = st.borrow();
                            (s.view.active_row, s.view.active_col)
                        };
                        start_inline_edit(&st, &ed, &ef, r, c, None);
                    }
                    gtk::glib::Propagation::Stop
                }
                gtk::gdk::Key::F2 => {
                    let (r, c) = {
                        let s = st.borrow();
                        (s.view.active_row, s.view.active_col)
                    };
                    start_inline_edit(&st, &ed, &ef, r, c, None);
                    gtk::glib::Propagation::Stop
                }
                gtk::gdk::Key::Home => {
                    let r = st.borrow().view.active_row;
                    move_selection(&st, r, 0, shift);
                    cb();
                    gtk::glib::Propagation::Stop
                }
                gtk::gdk::Key::Page_Up => {
                    step_selection(&st, -20, 0, shift);
                    cb();
                    gtk::glib::Propagation::Stop
                }
                gtk::gdk::Key::Page_Down => {
                    step_selection(&st, 20, 0, shift);
                    cb();
                    gtk::glib::Propagation::Stop
                }
                gtk::gdk::Key::Delete | gtk::gdk::Key::BackSpace => {
                    clear_selection(&st);
                    cb();
                    gtk::glib::Propagation::Stop
                }
                _ => {
                    if let Some(ch) = key.to_unicode()
                        && !ch.is_control()
                    {
                        let (r, c) = {
                            let s = st.borrow();
                            (s.view.active_row, s.view.active_col)
                        };
                        start_inline_edit(&st, &ed, &ef, r, c, Some(&ch.to_string()));
                        return gtk::glib::Propagation::Stop;
                    }
                    gtk::glib::Propagation::Proceed
                }
            }
        });
    }
    canvas.add_controller(cv_key);

    (grid_shell, overlay, canvas, inline_editor)
}

pub fn sync_scrollbars(state: &SharedState) {
    let dims = {
        let s = state.borrow();
        s.widgets.canvas.as_ref().map(|c| (c.width() as f64, c.height() as f64))
    };
    if let Some((w, h)) = dims && w > 10.0 && h > 10.0 {
        sync_scrollbars_with_size(state, w, h);
    }
}

pub fn sync_scrollbars_with_size(state: &SharedState, w: f64, h: f64) {
    let params = {
        let mut s = state.borrow_mut();
        let (Some(ha), Some(va)) = (s.widgets.h_adj.clone(), s.widgets.v_adj.clone()) else {
            return;
        };
        let sheet = s.wb.active();
        let z = s.view.zoom;
        let rh_w = render::row_header_width(sheet, z);
        let ch_h = render::col_header_height(z);
        let total_w = render::total_content_width(sheet);
        let total_h = render::total_content_height(sheet, &s.view_rows);
        let page_w = ((w - rh_w) / z).max(1.0);
        let page_h = ((h - ch_h) / z).max(1.0);
        let sx = s.view.scroll_x.min((total_w - page_w).max(0.0));
        let sy = s.view.scroll_y.min((total_h - page_h).max(0.0));
        s.view.scroll_x = sx;
        s.view.scroll_y = sy;
        s.syncing_scroll = true;
        (ha, va, sx, sy, total_w.max(page_w), total_h.max(page_h), page_w, page_h)
    };
    let (ha, va, sx, sy, tw, th, pw, ph) = params;
    ha.configure(sx, 0.0, tw, 40.0, pw * 0.85, pw);
    va.configure(sy, 0.0, th, 24.0, ph * 0.85, ph);
    state.borrow_mut().syncing_scroll = false;
}

pub fn start_inline_edit(
    state: &SharedState,
    editor: &gtk::Entry,
    fixed: &gtk::Fixed,
    row: usize,
    col: usize,
    seed: Option<&str>,
) {
    let rect_and_text = {
        let mut s = state.borrow_mut();
        s.ensure_cell_visible(row, col);
        let sheet = s.wb.active();
        let rect = render::cell_rect_on_screen(sheet, &s.view_rows, &s.view, row, col);
        let existing = format_for_edit(
            sheet.get_value(row, col),
            sheet.get_formula(row, col),
            &sheet.get_style(row, col).num_fmt,
            s.wb.date_system,
        );
        s.editing = Some((row, col));
        (rect, existing)
    };
    let (Some((x, y, w, h)), existing) = rect_and_text else {
        return;
    };
    fixed.move_(editor, x, y);
    editor.set_size_request(w.max(90.0) as i32, h.max(24.0) as i32);
    let initial = seed.unwrap_or(&existing);
    editor.set_text(initial);
    editor.set_visible(true);
    editor.grab_focus();
    if seed.is_some() {
        editor.set_position(-1);
    } else {
        editor.set_position(-1);
    }
}

pub fn commit_inline_edit(state: &SharedState, editor: &gtk::Entry, dr: isize, dc: isize) {
    let editing = state.borrow_mut().editing.take();
    editor.set_visible(false);
    let Some((row, col)) = editing else {
        return;
    };
    let raw = editor.text().to_string();
    {
        let mut s = state.borrow_mut();
        let si = s.wb.active_sheet;
        let before = History::snapshot_cell(s.wb.active(), row, col);
        let old_edit = format_for_edit(
            &before.value,
            before.formula.as_deref(),
            &s.wb.active().get_style(row, col).num_fmt,
            s.wb.date_system,
        );
        if raw != old_edit {
            s.wb.set_cell_input(si, row, col, &raw);
            let after = History::snapshot_cell(s.wb.active(), row, col);
            s.history.push(UndoEntry::Cells {
                sheet_idx: si,
                before: vec![before],
                after: vec![after],
                label: "Edit cell".into(),
            });
            let ds = s.wb.date_system;
            crate::filter::recompute_visible_rows(s.wb.active_mut(), ds);
            s.refresh_view_rows();
            s.refresh_search();
        }
    }
    if dr != 0 || dc != 0 {
        step_selection(state, dr, dc, false);
    }
}

pub fn step_selection(state: &SharedState, dr: isize, dc: isize, extend: bool) {
    let mut s = state.borrow_mut();
    let max_c = s.wb.active().display_col_count().saturating_sub(1);
    let cur_vis_idx = s
        .view_rows
        .iter()
        .position(|&r| r == s.view.active_row)
        .unwrap_or(0);
    let next_vis_idx = (cur_vis_idx as isize + dr)
        .clamp(0, s.view_rows.len().saturating_sub(1) as isize) as usize;
    let next_r = s.view_rows.get(next_vis_idx).copied().unwrap_or(0);
    let next_c = (s.view.active_col as isize + dc).clamp(0, max_c as isize) as usize;
    if extend {
        let anchor = if s.view.selection.start == CellAddr::new(s.view.active_row, s.view.active_col) {
            s.view.selection.end
        } else {
            s.view.selection.start
        };
        s.view.active_row = next_r;
        s.view.active_col = next_c;
        s.view.selection = RangeAddr::new(anchor, CellAddr::new(next_r, next_c));
    } else {
        s.view.active_row = next_r;
        s.view.active_col = next_c;
        s.view.selection = RangeAddr::single(CellAddr::new(next_r, next_c));
    }
    s.ensure_cell_visible(next_r, next_c);
}

fn move_selection(state: &SharedState, row: usize, col: usize, extend: bool) {
    let mut s = state.borrow_mut();
    if extend {
        let anchor = CellAddr::new(s.view.active_row, s.view.active_col);
        s.view.selection = RangeAddr::new(anchor, CellAddr::new(row, col));
    } else {
        s.view.active_row = row;
        s.view.active_col = col;
        s.view.selection = RangeAddr::single(CellAddr::new(row, col));
    }
    s.ensure_cell_visible(row, col);
}

fn jump_edge(state: &SharedState, dr: isize, dc: isize, extend: bool) {
    let mut s = state.borrow_mut();
    let sheet = s.wb.active();
    let (used_r, used_c) = sheet.used_bounds();
    let cur_r = s.view.active_row;
    let cur_c = s.view.active_col;

    let (nr, nc) = if dr != 0 {
        let Some(mut vi) = s.view_rows.iter().position(|&r| r == cur_r) else {
            return;
        };
        let len = s.view_rows.len();
        let cur_non_empty = !sheet.get_value(cur_r, cur_c).is_empty();
        let step_next = |i: usize| -> Option<usize> {
            let n = i as isize + dr;
            if n >= 0 && (n as usize) < len {
                Some(n as usize)
            } else {
                None
            }
        };
        if let Some(first) = step_next(vi) {
            let first_non_empty = !sheet.get_value(s.view_rows[first], cur_c).is_empty();
            if cur_non_empty && first_non_empty {
                while let Some(ni) = step_next(vi) {
                    if sheet.get_value(s.view_rows[ni], cur_c).is_empty() {
                        break;
                    }
                    vi = ni;
                }
            } else {
                vi = first;
                while let Some(ni) = step_next(vi) {
                    if !sheet.get_value(s.view_rows[vi], cur_c).is_empty() {
                        break;
                    }
                    if s.view_rows[ni] >= used_r && dr > 0 {
                        vi = len - 1;
                        break;
                    }
                    vi = ni;
                }
            }
        }
        (s.view_rows[vi], cur_c)
    } else {
        let mut c = cur_c;
        let max_c = sheet.display_col_count().saturating_sub(1);
        let cur_non_empty = !sheet.get_value(cur_r, cur_c).is_empty();
        let step = |col: usize| -> Option<usize> {
            let n = col as isize + dc;
            if n >= 0 && (n as usize) <= max_c {
                Some(n as usize)
            } else {
                None
            }
        };
        if let Some(first) = step(c) {
            let first_non_empty = !sheet.get_value(cur_r, first).is_empty();
            if cur_non_empty && first_non_empty {
                while let Some(nc) = step(c) {
                    if sheet.get_value(cur_r, nc).is_empty() {
                        break;
                    }
                    c = nc;
                }
            } else {
                c = first;
                while let Some(nc) = step(c) {
                    if !sheet.get_value(cur_r, c).is_empty() {
                        break;
                    }
                    if nc >= used_c && dc > 0 {
                        c = max_c;
                        break;
                    }
                    c = nc;
                }
            }
        }
        (cur_r, c)
    };

    if extend {
        let anchor = CellAddr::new(cur_r, cur_c);
        s.view.selection = RangeAddr::new(anchor, CellAddr::new(nr, nc));
    } else {
        s.view.active_row = nr;
        s.view.active_col = nc;
        s.view.selection = RangeAddr::single(CellAddr::new(nr, nc));
    }
    s.ensure_cell_visible(nr, nc);
}

pub fn clear_selection(state: &SharedState) {
    let mut s = state.borrow_mut();
    let si = s.wb.active_sheet;
    let sel = s.view.selection;
    let mut before = Vec::new();
    let mut after = Vec::new();
    let used_r = s.wb.active().rows.len();
    let end_r = sel.end.row.min(used_r.saturating_sub(1));
    if used_r == 0 || sel.start.row > end_r {
        return;
    }
    for r in sel.start.row..=end_r {
        if !s.wb.active().is_row_visible(r) {
            continue;
        }
        for c in sel.start.col..=sel.end.col {
            let snap_b = History::snapshot_cell(s.wb.active(), r, c);
            if snap_b.value.is_empty() && snap_b.formula.is_none() {
                continue;
            }
            s.wb.active_mut().set_formula(r, c, None);
            s.wb.active_mut().set_value(r, c, CellValue::Empty);
            let snap_a = History::snapshot_cell(s.wb.active(), r, c);
            before.push(snap_b);
            after.push(snap_a);
        }
    }
    if !before.is_empty() {
        s.wb.dirty = true;
        crate::formula::recalculate_workbook(&mut s.wb);
        let ds = s.wb.date_system;
        crate::filter::recompute_visible_rows(s.wb.active_mut(), ds);
        s.history.push(UndoEntry::Cells {
            sheet_idx: si,
            before,
            after,
            label: "Clear cells".into(),
        });
        s.refresh_view_rows();
        s.refresh_search();
    }
}

pub fn auto_fit_column(state: &SharedState, col: usize) {
    let mut s = state.borrow_mut();
    let ds = s.wb.date_system;
    let sheet = s.wb.active();
    let limit = sheet.used_bounds().0.min(1000);
    let mut max_chars = 4usize;
    for r in 0..limit {
        let txt = sheet.display_text(r, col, ds);
        let line_max = txt.lines().map(|l| l.chars().count()).max().unwrap_or(0);
        if line_max > max_chars {
            max_chars = line_max;
        }
    }
    let extra = if sheet.filter.is_some() { 26.0 } else { 0.0 };
    let px = ((max_chars as f64 * 7.6) + 20.0 + extra).clamp(52.0, 460.0);
    s.wb.active_mut().col_widths.insert(col, px);
    s.wb.dirty = true;
}

fn show_context_menu(
    state: SharedState,
    canvas: &gtk::DrawingArea,
    px: f64,
    py: f64,
    col: usize,
    on_sync_ui: Rc<dyn Fn()>,
) {
    let pop = gtk::Popover::new();
    pop.set_parent(canvas);
    pop.set_has_arrow(false);
    pop.set_pointing_to(Some(&gtk::gdk::Rectangle::new(px as i32, py as i32, 1, 1)));
    let pop_cleanup = pop.clone();
    pop.connect_closed(move |_| {
        let p = pop_cleanup.clone();
        gtk::glib::idle_add_local_once(move || p.unparent());
    });

    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 1);
    vbox.set_margin_top(4);
    vbox.set_margin_bottom(4);
    vbox.set_margin_start(4);
    vbox.set_margin_end(4);

    let add_item = |label: &str, f: Box<dyn Fn()>| {
        let b = gtk::Button::with_label(label);
        b.add_css_class("menu-btn");
        b.set_halign(gtk::Align::Fill);
        if let Some(child) = b.child().and_then(|c| c.downcast::<gtk::Label>().ok()) {
            child.set_halign(gtk::Align::Start);
        }
        let p = pop.clone();
        b.connect_clicked(move |_| {
            p.popdown();
            f();
        });
        vbox.append(&b);
    };

    // Copy / Paste / Clear
    {
        let st = state.clone();
        let cb = on_sync_ui.clone();
        add_item("Copy (Ctrl+C)", Box::new(move || {
            copy_selection_to_clipboard(&st);
            cb();
        }));
    }
    {
        let st = state.clone();
        let cb = on_sync_ui.clone();
        add_item("Cut (Ctrl+X)", Box::new(move || {
            copy_selection_to_clipboard(&st);
            clear_selection(&st);
            cb();
        }));
    }
    {
        let st = state.clone();
        let cb = on_sync_ui.clone();
        add_item("Paste (Ctrl+V)", Box::new(move || {
            paste_from_clipboard(st.clone(), cb.clone());
        }));
    }
    {
        let st = state.clone();
        let cb = on_sync_ui.clone();
        add_item("Clear contents", Box::new(move || {
            clear_selection(&st);
            cb();
        }));
    }

    vbox.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    // Row / Column ops
    {
        let st = state.clone();
        let cb = on_sync_ui.clone();
        add_item("Insert row above", Box::new(move || {
            structural_op(&st, "Insert row", |sh, r, _| ops::insert_row(sh, r));
            cb();
        }));
    }
    {
        let st = state.clone();
        let cb = on_sync_ui.clone();
        add_item("Insert row below", Box::new(move || {
            structural_op(&st, "Insert row", |sh, r, _| ops::insert_row(sh, r + 1));
            cb();
        }));
    }
    {
        let st = state.clone();
        let cb = on_sync_ui.clone();
        add_item("Delete row", Box::new(move || {
            structural_op(&st, "Delete row", |sh, r, _| ops::delete_row(sh, r));
            cb();
        }));
    }
    {
        let st = state.clone();
        let cb = on_sync_ui.clone();
        add_item("Insert column left", Box::new(move || {
            structural_op(&st, "Insert column", |sh, _, c| ops::insert_col(sh, c));
            cb();
        }));
    }
    {
        let st = state.clone();
        let cb = on_sync_ui.clone();
        add_item("Insert column right", Box::new(move || {
            structural_op(&st, "Insert column", |sh, _, c| ops::insert_col(sh, c + 1));
            cb();
        }));
    }
    {
        let st = state.clone();
        let cb = on_sync_ui.clone();
        add_item("Delete column", Box::new(move || {
            structural_op(&st, "Delete column", |sh, _, c| ops::delete_col(sh, c));
            cb();
        }));
    }

    vbox.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    // Font size section right inside context menu (works on any highlighted cell/range/row/col!)
    {
        let fs_hdr = gtk::Label::new(Some("Font size"));
        fs_hdr.set_halign(gtk::Align::Start);
        fs_hdr.add_css_class("muted-label");
        fs_hdr.set_margin_start(8);
        fs_hdr.set_margin_top(2);
        vbox.append(&fs_hdr);

        let row1 = gtk::Box::new(gtk::Orientation::Horizontal, 3);
        row1.set_margin_start(6);
        row1.set_margin_end(6);
        row1.set_margin_bottom(2);
        for sz in [8u16, 10, 12, 14, 16] {
            let sb = gtk::Button::with_label(&sz.to_string());
            sb.add_css_class("preset-chip");
            let p = pop.clone();
            let st = state.clone();
            let cb = on_sync_ui.clone();
            sb.connect_clicked(move |_| {
                p.popdown();
                crate::ui::apply_font_size(&st, sz);
                cb();
            });
            row1.append(&sb);
        }
        vbox.append(&row1);

        let row2 = gtk::Box::new(gtk::Orientation::Horizontal, 3);
        row2.set_margin_start(6);
        row2.set_margin_end(6);
        row2.set_margin_bottom(3);
        for sz in [18u16, 20, 24, 36] {
            let sb = gtk::Button::with_label(&sz.to_string());
            sb.add_css_class("preset-chip");
            let p = pop.clone();
            let st = state.clone();
            let cb = on_sync_ui.clone();
            sb.connect_clicked(move |_| {
                p.popdown();
                crate::ui::apply_font_size(&st, sz);
                cb();
            });
            row2.append(&sb);
        }
        vbox.append(&row2);

        let inc_b = {
            let st = state.clone();
            let cb = on_sync_ui.clone();
            add_item("Increase font size (+2)", Box::new(move || {
                crate::ui::step_font_size(&st, 2);
                cb();
            }));
            let st2 = state.clone();
            let cb2 = on_sync_ui.clone();
            add_item("Decrease font size (−2)", Box::new(move || {
                crate::ui::step_font_size(&st2, -2);
                cb2();
            }));
        };
        let _ = inc_b;
    }

    vbox.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    // Type-aware Sort & Filter shortcuts
    let (sort_asc_lbl, sort_desc_lbl, has_bg_color) = {
        let s = state.borrow();
        let kind = crate::filter::detect_column_kind(s.wb.active(), col, s.wb.date_system);
        let (a, d) = kind.sort_labels();
        let bg = s.wb.active().get_style(s.view.active_row, s.view.active_col).bg_color;
        (a, d, bg.is_some())
    };
    {
        let st = state.clone();
        let cb = on_sync_ui.clone();
        add_item(sort_asc_lbl, Box::new(move || {
            perform_sort(&st, col, SortOrder::Ascending);
            cb();
        }));
    }
    {
        let st = state.clone();
        let cb = on_sync_ui.clone();
        add_item(sort_desc_lbl, Box::new(move || {
            perform_sort(&st, col, SortOrder::Descending);
            cb();
        }));
    }
    {
        let st = state.clone();
        let cb = on_sync_ui.clone();
        add_item("Filter by this value", Box::new(move || {
            {
                let mut s = st.borrow_mut();
                let r = s.view.active_row;
                let c = s.view.active_col;
                let ds = s.wb.date_system;
                let val = s.wb.active().get_value(r, c).clone();
                let disp = s.wb.active().display_text(r, c, ds);
                let hdr = crate::filter::detect_header_row(s.wb.active());
                crate::filter::filter_by_cell_value(s.wb.active_mut(), hdr, c, &val, &disp, ds);
                s.refresh_view_rows();
                s.refresh_search();
            }
            cb();
        }));
    }
    if has_bg_color {
        let st = state.clone();
        let cb = on_sync_ui.clone();
        add_item("Filter by cell color", Box::new(move || {
            {
                let mut s = st.borrow_mut();
                let r = s.view.active_row;
                let c = s.view.active_col;
                let ds = s.wb.date_system;
                let bg = s.wb.active().get_style(r, c).bg_color;
                let hdr = crate::filter::detect_header_row(s.wb.active());
                crate::filter::filter_by_cell_color(s.wb.active_mut(), hdr, c, bg, ds);
                s.refresh_view_rows();
                s.refresh_search();
            }
            cb();
        }));
    }
    {
        let st = state.clone();
        let cb = on_sync_ui.clone();
        add_item("Auto-fit column width", Box::new(move || {
            auto_fit_column(&st, col);
            cb();
        }));
    }

    pop.set_child(Some(&vbox));
    pop.popup();
}

pub fn structural_op(state: &SharedState, label: &str, f: impl FnOnce(&mut crate::model::Sheet, usize, usize)) {
    let mut s = state.borrow_mut();
    let si = s.wb.active_sheet;
    let r = s.view.active_row;
    let c = s.view.active_col;
    let ds = s.wb.date_system;
    let before = if History::can_snapshot_sheet(s.wb.active()) {
        Some(Box::new(s.wb.active().clone()))
    } else {
        None
    };
    f(s.wb.active_mut(), r, c);
    crate::formula::recalculate_workbook(&mut s.wb);
    crate::filter::recompute_visible_rows(s.wb.active_mut(), ds);
    s.wb.dirty = true;
    if let Some(b) = before {
        let after = Box::new(s.wb.active().clone());
        s.history.push(UndoEntry::SheetSnapshot {
            sheet_idx: si,
            before: b,
            after,
            label: label.into(),
        });
    }
    s.refresh_view_rows();
    s.refresh_search();
}

pub fn copy_selection_to_clipboard(state: &SharedState) {
    let (tsv, display_opt) = {
        let s = state.borrow();
        let tsv = ops::copy_range_tsv(s.wb.active(), s.view.selection, s.wb.date_system);
        let disp = s.widgets.window.as_ref().map(|w| gtk::prelude::WidgetExt::display(w));
        (tsv, disp)
    };
    if let Some(d) = display_opt {
        d.clipboard().set_text(&tsv);
    }
}

pub fn paste_from_clipboard(state: SharedState, on_sync_ui: Rc<dyn Fn()>) {
    let Some(disp) = state.borrow().widgets.window.as_ref().map(|w| gtk::prelude::WidgetExt::display(w)) else {
        return;
    };
    let cb = disp.clipboard();
    cb.read_text_async(gtk::gio::Cancellable::NONE, move |res: Result<Option<gtk::glib::GString>, _>| {
        if let Ok(Some(text)) = res {
            let rows = ops::parse_tsv_clipboard(&text);
            if rows.is_empty() {
                return;
            }
            {
                let mut s = state.borrow_mut();
                let si = s.wb.active_sheet;
                let base_r = s.view.active_row;
                let base_c = s.view.active_col;
                let ds = s.wb.date_system;
                let mut before = Vec::new();
                let mut after = Vec::new();
                let mut cur_r = base_r;
                for row_vals in &rows {
                    // Advance to next visible row when pasting into filtered view
                    while !s.wb.active().is_row_visible(cur_r) && cur_r < s.wb.active().rows.len() + 100 {
                        cur_r += 1;
                    }
                    for (dc, raw) in row_vals.iter().enumerate() {
                        let c = base_c + dc;
                        before.push(History::snapshot_cell(s.wb.active(), cur_r, c));
                        let (val, formula, fmt) = crate::model::format::parse_user_input(raw, ds);
                        let sh = s.wb.active_mut();
                        sh.set_formula(cur_r, c, formula);
                        if sh.get_formula(cur_r, c).is_none() {
                            sh.set_value(cur_r, c, val);
                        }
                        if let Some(nf) = fmt {
                            let mut st = sh.get_style(cur_r, c).clone();
                            st.num_fmt = nf;
                            sh.set_style(cur_r, c, st);
                        }
                        after.push(History::snapshot_cell(s.wb.active(), cur_r, c));
                    }
                    cur_r += 1;
                }
                s.wb.dirty = true;
                crate::formula::recalculate_workbook(&mut s.wb);
                crate::filter::recompute_visible_rows(s.wb.active_mut(), ds);
                if !before.is_empty() {
                    s.history.push(UndoEntry::Cells {
                        sheet_idx: si,
                        before,
                        after,
                        label: "Paste".into(),
                    });
                }
                s.refresh_view_rows();
                s.refresh_search();
            }
            on_sync_ui();
        }
    });
}
