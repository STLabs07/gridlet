pub mod canvas;
pub mod dialogs;
pub mod filter_popover;
pub mod find_bar;
pub mod icons;
pub mod render;
pub mod state;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::filter;
use crate::io::{self, recent};
use crate::model::address::RangeAddr;
use crate::model::format::{format_for_edit, NumberFormat};
use crate::model::history::{make_style_patch, UndoEntry};
use crate::model::ops::{self, SortOrder};
use crate::model::{Borders, CellStyle, HAlign, Rgb, Workbook};
use crate::ui::canvas::{
    build_canvas_area, copy_selection_to_clipboard, paste_from_clipboard, structural_op,
};
use crate::ui::dialogs::{
    build_color_popover, confirm_discard_changes, show_about_dialog, show_error_banner,
    show_open_dialog, show_rename_sheet_dialog, show_save_dialog, show_shortcuts_dialog,
};
use crate::ui::filter_popover::perform_sort;
use crate::ui::find_bar::{build_find_bar, open_find_modal, show_find_replace_dialog, update_find_bar_status};
use crate::ui::icons::IconKind;
use crate::ui::render::ViewState;
use crate::ui::state::{AppState, SharedState};

pub const APP_ID: &str = "com.gridlet.app";

pub fn load_app_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(include_str!("style.css"));
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

pub fn build_window(app: &gtk::Application, initial_path: Option<PathBuf>) -> gtk::ApplicationWindow {
    let (initial_wb, initial_error) = match &initial_path {
        Some(p) => match io::load_workbook(p) {
            Ok(wb) => {
                recent::record_recent_file(p);
                (wb, None)
            }
            Err(e) => (Workbook::new_blank(), Some(e.to_string())),
        },
        None => (Workbook::new_blank(), None),
    };

    let state: SharedState = Rc::new(RefCell::new(AppState::new(initial_wb)));

    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("Gridlet")
        .default_width(1280)
        .default_height(800)
        .build();
    window.add_css_class("gridlet-window");
    window.maximize();
    state.borrow_mut().widgets.window = Some(window.clone());

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);

    // Forward-declared sync callback slot
    let sync_slot: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let on_sync: Rc<dyn Fn()> = {
        let slot = sync_slot.clone();
        Rc::new(move || {
            if let Some(f) = slot.borrow().as_ref() {
                f();
            }
        })
    };

    // ---- Top Header (Google Sheets green icon + doc title + menu strip) ----
    let header_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    header_box.add_css_class("top-header");

    let title_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    // Crisp green Sheets icon badge rendered via Image/svg-free simple widget or Picture
    let icon_area = build_app_logo();
    title_row.append(&icon_area);

    let title_col = gtk::Box::new(gtk::Orientation::Vertical, 0);
    title_col.set_hexpand(true);

    let title_line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let title_entry = gtk::Entry::new();
    title_entry.add_css_class("doc-title-entry");
    title_entry.set_width_chars(22);
    let dirty_lbl = gtk::Label::new(Some("• Unsaved"));
    dirty_lbl.add_css_class("dirty-dot");
    dirty_lbl.set_visible(false);
    let fmt_badge = gtk::Label::new(Some("NEW"));
    fmt_badge.add_css_class("format-badge");

    title_line.append(&title_entry);
    title_line.append(&dirty_lbl);
    title_line.append(&fmt_badge);
    title_col.append(&title_line);

    let menu_strip = build_menu_strip(state.clone(), on_sync.clone(), &window);
    title_col.append(&menu_strip);
    title_row.append(&title_col);

    // Prominent right-side pill buttons (like Google Sheets top-right actions)
    let top_actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    top_actions.set_valign(gtk::Align::Center);
    top_actions.set_margin_end(4);
    let save_pill = icons::icon_label_button(IconKind::Save, "Save", "Save workbook (Ctrl+S)", "header-pill");
    {
        let st = state.clone(); let cb = on_sync.clone();
        save_pill.connect_clicked(move |_| save_file(st.clone(), cb.clone()));
    }
    let quick_filter_pill = icons::icon_label_button(
        IconKind::QuickFilter,
        "Quick filter",
        "Live filter rows across all columns (Ctrl+Shift+F)",
        "header-pill-green",
    );
    {
        let st = state.clone();
        quick_filter_pill.connect_clicked(move |_| toggle_quick_filter_bar(&st));
    }
    let quick_search_btn = icons::icon_label_button(
        IconKind::Search,
        "Find",
        "Search cells — best matches first (Ctrl+F)",
        "header-pill-primary",
    );
    {
        let st = state.clone();
        let cb = on_sync.clone();
        quick_search_btn.connect_clicked(move |_| open_find_modal(st.clone(), cb.clone()));
    }
    top_actions.append(&save_pill);
    top_actions.append(&quick_filter_pill);
    top_actions.append(&quick_search_btn);
    title_row.append(&top_actions);

    header_box.append(&title_row);
    root.append(&header_box);

    // Title edit -> wb.title
    {
        let st = state.clone();
        let cb = on_sync.clone();
        title_entry.connect_changed(move |e| {
            let mut s = st.borrow_mut();
            if s.syncing_ui {
                return;
            }
            let t = e.text().trim().to_string();
            if !t.is_empty() && t != s.wb.title {
                s.wb.title = t;
                drop(s);
                cb();
            }
        });
    }

    // ---- Google Sheets Pill Toolbar ----
    let toolbar = build_toolbar(state.clone(), on_sync.clone());
    root.append(&toolbar);

    // ---- Formula Bar ----
    let formula_bar = build_formula_bar(state.clone(), on_sync.clone());
    root.append(&formula_bar);

    // ---- Optional Quick Filter Bar (Ctrl+Shift+F) ----
    let qf_bar = build_quick_filter_bar(state.clone(), on_sync.clone());
    root.append(&qf_bar);

    // ---- Error / Warning Info Banner ----
    let banner_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    banner_box.add_css_class("info-banner");
    banner_box.set_visible(false);
    let banner_lbl = gtk::Label::new(None);
    banner_lbl.set_hexpand(true);
    banner_lbl.set_halign(gtk::Align::Start);
    banner_lbl.set_wrap(true);
    let banner_close = gtk::Button::with_label("×");
    banner_close.add_css_class("tb-btn");
    {
        let bb = banner_box.clone();
        banner_close.connect_clicked(move |_| bb.set_visible(false));
    }
    banner_box.append(&banner_lbl);
    banner_box.append(&banner_close);
    root.append(&banner_box);

    // ---- Main Spreadsheet Canvas + Floating Find Bar ----
    let (grid_shell, overlay, canvas, _inline_ed) = build_canvas_area(state.clone(), on_sync.clone());
    let find_bar = build_find_bar(state.clone(), on_sync.clone());
    overlay.add_overlay(&find_bar);
    root.append(&grid_shell);

    // ---- Bottom Sheet Tab Bar + Status / Quick Stats ----
    let (bottom_bar, tabs_box, stats_lbl, filter_status_btn) =
        build_bottom_bar(state.clone(), on_sync.clone());
    root.append(&bottom_bar);

    // Save remaining widget handles
    {
        let mut s = state.borrow_mut();
        s.widgets.title_entry = Some(title_entry.clone());
        s.widgets.dirty_label = Some(dirty_lbl.clone());
        s.widgets.format_badge = Some(fmt_badge.clone());
        s.widgets.banner_box = Some(banner_box.clone());
        s.widgets.banner_label = Some(banner_lbl.clone());
        s.widgets.tabs_box = Some(tabs_box.clone());
        s.widgets.stats_label = Some(stats_lbl.clone());
        s.widgets.filter_status_btn = Some(filter_status_btn.clone());
    }

    // Wire the central UI sync function
    let real_sync: Rc<dyn Fn()> = {
        let st = state.clone();
        let on_sync_clone = on_sync.clone();
        Rc::new(move || {
            let (win, title, dirty, badge, cell_ref, edit_text, style, can_undo, can_redo, undo_lbl, redo_lbl, filter_on, needs_reset, frozen_on, zoom_pct, stats_text, filter_chip) = {
                let mut s = st.borrow_mut();
                if s.syncing_ui {
                    return;
                }
                s.syncing_ui = true;
                let sheet = s.wb.active();
                let ar = s.view.active_row;
                let ac = s.view.active_col;
                let cell_ref = s.view.selection.to_a1();
                let edit_text = format_for_edit(
                    sheet.get_value(ar, ac),
                    sheet.get_formula(ar, ac),
                    &sheet.get_style(ar, ac).num_fmt,
                    s.wb.date_system,
                );
                let style = sheet.get_style(ar, ac).clone();
                let badge = s
                    .wb
                    .path
                    .as_ref()
                    .and_then(|p| p.extension())
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_uppercase())
                    .unwrap_or_else(|| "NEW".into());
                let qstats = ops::compute_quick_stats(sheet, s.view.selection);
                let stats_text = if qstats.numeric_count >= 2 {
                    format!(
                        "Sum: {:.2}   Avg: {:.2}   Count: {}",
                        qstats.sum, qstats.avg, qstats.numeric_count
                    )
                } else if qstats.non_empty_count >= 2 {
                    format!("Count: {}", qstats.non_empty_count)
                } else {
                    String::new()
                };
                let needs_reset = sheet.has_active_filter() || sheet.is_sorted();
                let filter_chip = if sheet.has_active_filter() {
                    let (shown, total) = sheet.filtered_counts();
                    let active_cols = sheet
                        .filter
                        .as_ref()
                        .map(|f| f.active_count())
                        .unwrap_or(0);
                    if active_cols > 0 {
                        Some(format!("Showing {shown} of {total} rows ({active_cols} filter) • Reset ×"))
                    } else {
                        Some(format!("Showing {shown} of {total} rows • Reset ×"))
                    }
                } else if sheet.is_sorted() {
                    Some("Sorted • Reset order ×".to_string())
                } else {
                    None
                };
                let out = (
                    s.widgets.window.clone(),
                    s.wb.title.clone(),
                    s.wb.dirty,
                    badge,
                    cell_ref,
                    edit_text,
                    style,
                    s.history.can_undo(),
                    s.history.can_redo(),
                    s.history.undo_label().map(str::to_string),
                    s.history.redo_label().map(str::to_string),
                    sheet.is_filter_enabled(),
                    needs_reset,
                    sheet.frozen_rows > 0,
                    (s.view.zoom * 100.0).round() as i32,
                    stats_text,
                    filter_chip,
                );
                s.syncing_ui = false;
                out
            };

            let widgets = {
                let mut s = st.borrow_mut();
                s.syncing_ui = true;
                (s.widgets.clone(), s.editing.is_some())
            };
            let (w_ref, is_editing) = widgets;

            // IMPORTANT: `st` RefCell borrow MUST be dropped before calling GTK setters,
            // because GTK emits `changed` / `toggled` synchronously inside `set_text`/`set_active`!
            if let Some(w) = win {
                let mark = if dirty { "• " } else { "" };
                w.set_title(Some(&format!("{mark}{title} — Gridlet")));
            }
            if let Some(te) = &w_ref.title_entry {
                if !te.has_focus() && te.text().as_str() != title {
                    te.set_text(&title);
                }
            }
            if let Some(dl) = &w_ref.dirty_label {
                dl.set_visible(dirty);
            }
            if let Some(fb) = &w_ref.format_badge {
                fb.set_text(&badge);
            }
            if let Some(nb) = &w_ref.name_box {
                if !nb.has_focus() {
                    nb.set_text(&cell_ref);
                }
            }
            if let Some(fe) = &w_ref.formula_entry {
                if !fe.has_focus() && !is_editing {
                    fe.set_text(&edit_text);
                }
            }
            if let Some(b) = &w_ref.bold_btn { b.set_active(style.bold); }
            if let Some((t, da)) = &w_ref.bold_tint { t.set(style.bold); da.queue_draw(); }
            if let Some(b) = &w_ref.italic_btn { b.set_active(style.italic); }
            if let Some((t, da)) = &w_ref.italic_tint { t.set(style.italic); da.queue_draw(); }
            if let Some(b) = &w_ref.underline_btn { b.set_active(style.underline); }
            if let Some((t, da)) = &w_ref.underline_tint { t.set(style.underline); da.queue_draw(); }
            if let Some(b) = &w_ref.strike_btn { b.set_active(style.strikethrough); }
            if let Some((t, da)) = &w_ref.strike_tint { t.set(style.strikethrough); da.queue_draw(); }
            if let Some(b) = &w_ref.wrap_btn { b.set_active(style.wrap); }
            if let Some((t, da)) = &w_ref.wrap_tint { t.set(style.wrap); da.queue_draw(); }
            if let Some(b) = &w_ref.freeze_btn { b.set_active(frozen_on); }
            if let Some((t, da)) = &w_ref.freeze_tint { t.set(frozen_on); da.queue_draw(); }
            if let Some(b) = &w_ref.align_left_btn { b.set_active(style.h_align == HAlign::Left); }
            if let Some(b) = &w_ref.align_center_btn { b.set_active(style.h_align == HAlign::Center); }
            if let Some(b) = &w_ref.align_right_btn { b.set_active(style.h_align == HAlign::Right); }
            if let Some(fe) = &w_ref.font_size_entry {
                if !fe.has_focus() {
                    let sz = if style.font_size == 0 { crate::model::DEFAULT_FONT_SIZE } else { style.font_size };
                    let s_sz = sz.to_string();
                    if fe.text().as_str() != s_sz {
                        fe.set_text(&s_sz);
                    }
                }
            }
            if let Some((c, da)) = &w_ref.fg_icon { c.set(style.fg_color); da.queue_draw(); }
            if let Some((c, da)) = &w_ref.bg_icon { c.set(style.bg_color); da.queue_draw(); }
            if let Some(u) = &w_ref.undo_btn {
                u.set_sensitive(can_undo);
                u.set_tooltip_text(Some(&undo_lbl.map_or("Undo (Ctrl+Z)".into(), |l| format!("Undo {l} (Ctrl+Z)"))));
            }
            if let Some(r) = &w_ref.redo_btn {
                r.set_sensitive(can_redo);
                r.set_tooltip_text(Some(&redo_lbl.map_or("Redo (Ctrl+Y)".into(), |l| format!("Redo {l} (Ctrl+Y)"))));
            }
            if let Some(ft) = &w_ref.filter_toggle_btn {
                ft.set_active(filter_on);
                let active_filter = filter_chip.is_some();
                if active_filter {
                    ft.add_css_class("filter-active");
                } else {
                    ft.remove_css_class("filter-active");
                }
                if let Some((t, da)) = &w_ref.filter_tint {
                    t.set(filter_on || active_filter);
                    da.queue_draw();
                }
            }
            if let Some(rfb) = &w_ref.reset_filter_btn {
                rfb.set_visible(needs_reset);
            }
            if let Some(zb) = &w_ref.zoom_btn {
                zb.set_label(&format!("{zoom_pct}%"));
            }
            if let Some(sl) = &w_ref.stats_label {
                sl.set_text(&stats_text);
                sl.set_visible(!stats_text.is_empty());
            }
            if let Some(fsb) = &w_ref.filter_status_btn {
                if let Some(chip) = filter_chip {
                    fsb.set_label(&chip);
                    fsb.set_visible(true);
                } else {
                    fsb.set_visible(false);
                }
            }
            st.borrow_mut().syncing_ui = false;

            rebuild_sheet_tabs(&st, on_sync_clone.clone());
            update_find_bar_status(&st);
            canvas::sync_scrollbars(&st);
            if let Some(cv) = st.borrow().widgets.canvas.clone() {
                cv.queue_draw();
            }
        })
    };
    *sync_slot.borrow_mut() = Some(real_sync.clone());

    // Keyboard shortcuts (window-level capture so Ctrl+F/S/O/Z/B/etc. always work cleanly!)
    let key_ctrl = gtk::EventControllerKey::new();
    key_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let st = state.clone();
        let cb = on_sync.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, mods| {
            let ctrl = mods.contains(gtk::gdk::ModifierType::CONTROL_MASK);
            let shift = mods.contains(gtk::gdk::ModifierType::SHIFT_MASK);
            if !ctrl {
                return gtk::glib::Propagation::Proceed;
            }
            let lower = key.to_lower();
            if lower == gtk::gdk::Key::f && shift {
                toggle_quick_filter_bar(&st);
                return gtk::glib::Propagation::Stop;
            }
            if lower == gtk::gdk::Key::f && !shift {
                open_find_modal(st.clone(), cb.clone());
                return gtk::glib::Propagation::Stop;
            }
            if lower == gtk::gdk::Key::h {
                show_find_replace_dialog(st.clone(), cb.clone());
                return gtk::glib::Propagation::Stop;
            }
            if lower == gtk::gdk::Key::l && shift {
                toggle_auto_filter(&st);
                cb();
                return gtk::glib::Propagation::Stop;
            }
            if lower == gtk::gdk::Key::s && shift {
                save_file_as(st.clone(), cb.clone());
                return gtk::glib::Propagation::Stop;
            }
            if lower == gtk::gdk::Key::s && !shift {
                save_file(st.clone(), cb.clone());
                return gtk::glib::Propagation::Stop;
            }
            if lower == gtk::gdk::Key::o {
                open_file_flow(st.clone(), cb.clone());
                return gtk::glib::Propagation::Stop;
            }
            if lower == gtk::gdk::Key::n {
                new_file_flow(st.clone(), cb.clone());
                return gtk::glib::Propagation::Stop;
            }
            if (lower == gtk::gdk::Key::z && !shift) && !entry_has_focus(&st) {
                perform_undo(&st);
                cb();
                return gtk::glib::Propagation::Stop;
            }
            if ((lower == gtk::gdk::Key::z && shift) || lower == gtk::gdk::Key::y) && !entry_has_focus(&st) {
                perform_redo(&st);
                cb();
                return gtk::glib::Propagation::Stop;
            }
            if lower == gtk::gdk::Key::c && !entry_has_focus(&st) {
                copy_selection_to_clipboard(&st);
                return gtk::glib::Propagation::Stop;
            }
            if lower == gtk::gdk::Key::x && !entry_has_focus(&st) {
                copy_selection_to_clipboard(&st);
                canvas::clear_selection(&st);
                cb();
                return gtk::glib::Propagation::Stop;
            }
            if lower == gtk::gdk::Key::v && !entry_has_focus(&st) {
                paste_from_clipboard(st.clone(), cb.clone());
                return gtk::glib::Propagation::Stop;
            }
            if lower == gtk::gdk::Key::a && !entry_has_focus(&st) {
                let mut s = st.borrow_mut();
                let lr = s.wb.active().display_row_count().saturating_sub(1);
                let lc = s.wb.active().display_col_count().saturating_sub(1);
                s.view.selection = RangeAddr::new(
                    crate::model::CellAddr::new(0, 0),
                    crate::model::CellAddr::new(lr, lc),
                );
                drop(s);
                cb();
                return gtk::glib::Propagation::Stop;
            }
            if lower == gtk::gdk::Key::b {
                apply_style_toggle(&st, |cs| cs.bold = !cs.bold);
                cb();
                return gtk::glib::Propagation::Stop;
            }
            if lower == gtk::gdk::Key::i {
                apply_style_toggle(&st, |cs| cs.italic = !cs.italic);
                cb();
                return gtk::glib::Propagation::Stop;
            }
            if lower == gtk::gdk::Key::u {
                apply_style_toggle(&st, |cs| cs.underline = !cs.underline);
                cb();
                return gtk::glib::Propagation::Stop;
            }
            if key == gtk::gdk::Key::plus || key == gtk::gdk::Key::equal {
                let mut s = st.borrow_mut();
                s.view.zoom = (s.view.zoom + 0.1).clamp(0.5, 2.5);
                drop(s);
                cb();
                return gtk::glib::Propagation::Stop;
            }
            if key == gtk::gdk::Key::minus {
                let mut s = st.borrow_mut();
                s.view.zoom = (s.view.zoom - 0.1).clamp(0.5, 2.5);
                drop(s);
                cb();
                return gtk::glib::Propagation::Stop;
            }
            if key == gtk::gdk::Key::_0 {
                st.borrow_mut().view.zoom = 1.0;
                cb();
                return gtk::glib::Propagation::Stop;
            }
            gtk::glib::Propagation::Proceed
        });
    }
    window.add_controller(key_ctrl);

    // Drag-and-drop files straight onto the window!
    let drop_target = gtk::DropTarget::new(gtk::gio::File::static_type(), gtk::gdk::DragAction::COPY);
    {
        let st = state.clone();
        let cb = on_sync.clone();
        drop_target.connect_drop(move |_, value, _, _| {
            if let Ok(file) = value.get::<gtk::gio::File>()
                && let Some(path) = file.path()
            {
                load_path_into_state(&st, &path);
                cb();
                return true;
            }
            false
        });
    }
    window.add_controller(drop_target);

    let root_overlay = gtk::Overlay::new();
    root_overlay.set_child(Some(&root));
    state.borrow_mut().widgets.root_overlay = Some(root_overlay.clone());

    // Unsaved changes guard on window close (in-window overlay -> ZERO X11 WM jitter!)
    {
        let st = state.clone();
        let cb = on_sync.clone();
        let ov = root_overlay.clone();
        let force_close = Rc::new(Cell::new(false));
        window.connect_close_request(move |win| {
            if force_close.get() || !st.borrow().wb.dirty {
                return gtk::glib::Propagation::Proceed;
            }
            let title = st.borrow().wb.title.clone();
            let st_save = st.clone();
            let cb_save = cb.clone();
            let fc_save = force_close.clone();
            let win_save = win.clone();
            let fc_disc = force_close.clone();
            let win_disc = win.clone();
            confirm_discard_changes(
                &ov,
                &title,
                Rc::new(move || {
                    let fc_done = fc_save.clone();
                    let win_done = win_save.clone();
                    save_file_then(
                        st_save.clone(),
                        cb_save.clone(),
                        Some(Rc::new(move || {
                            fc_done.set(true);
                            win_done.close();
                        })),
                    );
                }),
                Rc::new(move || {
                    fc_disc.set(true);
                    win_disc.close();
                }),
            );
            gtk::glib::Propagation::Stop
        });
    }

    if let Some(err) = initial_error {
        show_error_banner(&banner_box, &banner_lbl, &err);
    }

    window.set_child(Some(&root_overlay));
    on_sync();
    canvas.grab_focus();
    window
}

fn entry_has_focus(state: &SharedState) -> bool {
    let s = state.borrow();
    let check = |e: &Option<gtk::Entry>| e.as_ref().is_some_and(|w| w.has_focus());
    check(&s.widgets.title_entry)
        || check(&s.widgets.name_box)
        || check(&s.widgets.formula_entry)
        || check(&s.widgets.inline_editor)
        || check(&s.widgets.find_entry)
        || check(&s.widgets.quick_filter_entry)
        || check(&s.widgets.font_size_entry)
}

fn build_app_logo() -> gtk::DrawingArea {
    let da = gtk::DrawingArea::new();
    da.set_content_width(36);
    da.set_content_height(36);
    da.set_valign(gtk::Align::Center);
    da.set_draw_func(|_, cr, w, h| {
        let s = (w.min(h) as f64) * 0.92;
        let ox = (w as f64 - s) * 0.5;
        let oy = (h as f64 - s) * 0.5;
        let r = 5.0;
        // Green rounded sheet icon
        cr.new_sub_path();
        cr.arc(ox + s - r, oy + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
        cr.arc(ox + s - r, oy + s - r, r, 0.0, std::f64::consts::FRAC_PI_2);
        cr.arc(ox + r, oy + s - r, r, std::f64::consts::FRAC_PI_2, std::f64::consts::PI);
        cr.arc(ox + r, oy + r, r, std::f64::consts::PI, 3.0 * std::f64::consts::FRAC_PI_2);
        cr.close_path();
        cr.set_source_rgb(0.059, 0.616, 0.345); // #0f9d58
        let _ = cr.fill();

        // Crisp white 3x2 grid inside
        let gx = ox + s * 0.22;
        let gy = oy + s * 0.30;
        let gw = s * 0.56;
        let gh = s * 0.48;
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.rectangle(gx, gy, gw, gh);
        let _ = cr.fill();

        cr.set_source_rgb(0.059, 0.616, 0.345);
        cr.set_line_width(1.6);
        cr.move_to(gx, gy + gh * 0.33);
        cr.line_to(gx + gw, gy + gh * 0.33);
        cr.move_to(gx, gy + gh * 0.66);
        cr.line_to(gx + gw, gy + gh * 0.66);
        cr.move_to(gx + gw * 0.42, gy);
        cr.line_to(gx + gw * 0.42, gy + gh);
        let _ = cr.stroke();
    });
    da
}

fn build_menu_strip(
    state: SharedState,
    on_sync: Rc<dyn Fn()>,
    window: &gtk::ApplicationWindow,
) -> gtk::Box {
    let strip = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    strip.add_css_class("menu-strip");

    let make_menu = |label: &str, builder: Box<dyn Fn(&gtk::Box, &gtk::Popover)>| {
        let mb = gtk::MenuButton::new();
        let lbl = gtk::Label::new(Some(label));
        mb.set_child(Some(&lbl));
        mb.add_css_class("menu-btn");
        mb.set_has_frame(false);
        let pop = gtk::Popover::new();
        pop.set_has_arrow(false);
        let vbox = gtk::Box::new(gtk::Orientation::Vertical, 1);
        vbox.set_margin_top(4);
        vbox.set_margin_bottom(4);
        vbox.set_margin_start(4);
        vbox.set_margin_end(4);
        let vbox_clone = vbox.clone();
        let pop_clone = pop.clone();
        mb.connect_active_notify(move |b| {
            if b.is_active() {
                while let Some(c) = vbox_clone.first_child() {
                    vbox_clone.remove(&c);
                }
                builder(&vbox_clone, &pop_clone);
            }
        });
        pop.set_child(Some(&vbox));
        mb.set_popover(Some(&pop));
        mb
    };

    let add_entry = |vbox: &gtk::Box, pop: &gtk::Popover, text: &str, f: Box<dyn Fn()>| {
        let b = gtk::Button::with_label(text);
        b.add_css_class("menu-btn");
        b.set_halign(gtk::Align::Fill);
        if let Some(l) = b.child().and_then(|c| c.downcast::<gtk::Label>().ok()) {
            l.set_halign(gtk::Align::Start);
        }
        let p = pop.clone();
        b.connect_clicked(move |_| {
            p.popdown();
            f();
        });
        vbox.append(&b);
    };

    // File
    {
        let st = state.clone();
        let cb = on_sync.clone();
        strip.append(&make_menu("File", Box::new(move |vb, pop| {
            let s1 = st.clone(); let c1 = cb.clone();
            add_entry(vb, pop, "New spreadsheet (Ctrl+N)", Box::new(move || new_file_flow(s1.clone(), c1.clone())));
            let s2 = st.clone(); let c2 = cb.clone();
            add_entry(vb, pop, "Open… (Ctrl+O)", Box::new(move || open_file_flow(s2.clone(), c2.clone())));
            vb.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            let s3 = st.clone(); let c3 = cb.clone();
            add_entry(vb, pop, "Save (Ctrl+S)", Box::new(move || save_file(s3.clone(), c3.clone())));
            let s4 = st.clone(); let c4 = cb.clone();
            add_entry(vb, pop, "Save as… (Ctrl+Shift+S)", Box::new(move || save_file_as(s4.clone(), c4.clone())));
            let s5 = st.clone(); let c5 = cb.clone();
            add_entry(vb, pop, "Export filtered rows as…", Box::new(move || export_filtered_as(s5.clone(), c5.clone())));

            let recents = recent::load_recent_files();
            if !recents.is_empty() {
                vb.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
                let hdr = gtk::Label::new(Some("Recent files"));
                hdr.set_halign(gtk::Align::Start);
                hdr.add_css_class("muted-label");
                hdr.set_margin_start(8);
                vb.append(&hdr);
                for p in recents.into_iter().take(6) {
                    let name = p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("file")
                        .to_string();
                    let sr = st.clone();
                    let cr = cb.clone();
                    add_entry(vb, pop, &name, Box::new(move || {
                        load_path_into_state(&sr, &p);
                        cr();
                    }));
                }
            }
        })));
    }

    // Edit
    {
        let st = state.clone();
        let cb = on_sync.clone();
        strip.append(&make_menu("Edit", Box::new(move |vb, pop| {
            let s1 = st.clone(); let c1 = cb.clone();
            add_entry(vb, pop, "Undo (Ctrl+Z)", Box::new(move || { perform_undo(&s1); c1(); }));
            let s2 = st.clone(); let c2 = cb.clone();
            add_entry(vb, pop, "Redo (Ctrl+Y)", Box::new(move || { perform_redo(&s2); c2(); }));
            vb.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            let s3 = st.clone(); let c3 = cb.clone();
            add_entry(vb, pop, "Cut (Ctrl+X)", Box::new(move || { copy_selection_to_clipboard(&s3); canvas::clear_selection(&s3); c3(); }));
            let s4 = st.clone();
            add_entry(vb, pop, "Copy visible (Ctrl+C)", Box::new(move || copy_selection_to_clipboard(&s4)));
            let s5 = st.clone(); let c5 = cb.clone();
            add_entry(vb, pop, "Paste (Ctrl+V)", Box::new(move || paste_from_clipboard(s5.clone(), c5.clone())));
            let s6 = st.clone(); let c6 = cb.clone();
            add_entry(vb, pop, "Clear contents (Del)", Box::new(move || { canvas::clear_selection(&s6); c6(); }));
            vb.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            let s7 = st.clone(); let c7 = cb.clone();
            add_entry(vb, pop, "Find… (Ctrl+F)", Box::new(move || open_find_modal(s7.clone(), c7.clone())));
            let s8 = st.clone(); let c8 = cb.clone();
            add_entry(vb, pop, "Find and replace… (Ctrl+H)", Box::new(move || show_find_replace_dialog(s8.clone(), c8.clone())));
        })));
    }

    // View
    {
        let st = state.clone();
        let cb = on_sync.clone();
        strip.append(&make_menu("View", Box::new(move |vb, pop| {
            let s1 = st.clone(); let c1 = cb.clone();
            add_entry(vb, pop, "Toggle freeze header row", Box::new(move || {
                let mut s = s1.borrow_mut();
                let cur = s.wb.active().frozen_rows;
                s.wb.active_mut().frozen_rows = if cur > 0 { 0 } else { 1 };
                s.wb.dirty = true;
                drop(s);
                c1();
            }));
            let s2 = st.clone(); let c2 = cb.clone();
            add_entry(vb, pop, "Toggle freeze column A", Box::new(move || {
                let mut s = s2.borrow_mut();
                let cur = s.wb.active().frozen_cols;
                s.wb.active_mut().frozen_cols = if cur > 0 { 0 } else { 1 };
                s.wb.dirty = true;
                drop(s);
                c2();
            }));
            vb.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            let s3 = st.clone(); let c3 = cb.clone();
            add_entry(vb, pop, "Zoom in (Ctrl++)", Box::new(move || {
                let mut s = s3.borrow_mut();
                s.view.zoom = (s.view.zoom + 0.1).clamp(0.5, 2.5);
                drop(s);
                c3();
            }));
            let s4 = st.clone(); let c4 = cb.clone();
            add_entry(vb, pop, "Zoom out (Ctrl+-)", Box::new(move || {
                let mut s = s4.borrow_mut();
                s.view.zoom = (s.view.zoom - 0.1).clamp(0.5, 2.5);
                drop(s);
                c4();
            }));
            let s5 = st.clone(); let c5 = cb.clone();
            add_entry(vb, pop, "Reset zoom 100% (Ctrl+0)", Box::new(move || {
                s5.borrow_mut().view.zoom = 1.0;
                c5();
            }));
        })));
    }

    // Insert
    {
        let st = state.clone();
        let cb = on_sync.clone();
        strip.append(&make_menu("Insert", Box::new(move |vb, pop| {
            let s1 = st.clone(); let c1 = cb.clone();
            add_entry(vb, pop, "Row above", Box::new(move || { structural_op(&s1, "Insert row", |sh, r, _| ops::insert_row(sh, r)); c1(); }));
            let s2 = st.clone(); let c2 = cb.clone();
            add_entry(vb, pop, "Row below", Box::new(move || { structural_op(&s2, "Insert row", |sh, r, _| ops::insert_row(sh, r + 1)); c2(); }));
            let s3 = st.clone(); let c3 = cb.clone();
            add_entry(vb, pop, "Column left", Box::new(move || { structural_op(&s3, "Insert column", |sh, _, c| ops::insert_col(sh, c)); c3(); }));
            let s4 = st.clone(); let c4 = cb.clone();
            add_entry(vb, pop, "Column right", Box::new(move || { structural_op(&s4, "Insert column", |sh, _, c| ops::insert_col(sh, c + 1)); c4(); }));
            vb.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            let s5 = st.clone(); let c5 = cb.clone();
            add_entry(vb, pop, "New sheet", Box::new(move || { add_sheet(&s5); c5(); }));
        })));
    }

    // Format
    {
        let st = state.clone();
        let cb = on_sync.clone();
        strip.append(&make_menu("Format", Box::new(move |vb, pop| {
            let s1 = st.clone(); let c1 = cb.clone();
            add_entry(vb, pop, "General", Box::new(move || { apply_style_toggle(&s1, |cs| cs.num_fmt = NumberFormat::General); c1(); }));
            let s2 = st.clone(); let c2 = cb.clone();
            add_entry(vb, pop, "Number (1,000.12)", Box::new(move || { apply_style_toggle(&s2, |cs| cs.num_fmt = NumberFormat::Number { decimals: 2, thousands: true }); c2(); }));
            let s3 = st.clone(); let c3 = cb.clone();
            add_entry(vb, pop, "Currency ($1,000.12)", Box::new(move || { apply_style_toggle(&s3, |cs| cs.num_fmt = NumberFormat::Currency { symbol: "$".into(), decimals: 2 }); c3(); }));
            let s4 = st.clone(); let c4 = cb.clone();
            add_entry(vb, pop, "Percent (10.12%)", Box::new(move || { apply_style_toggle(&s4, |cs| cs.num_fmt = NumberFormat::Percent { decimals: 2 }); c4(); }));
            let s5 = st.clone(); let c5 = cb.clone();
            add_entry(vb, pop, "Date (YYYY-MM-DD)", Box::new(move || { apply_style_toggle(&s5, |cs| cs.num_fmt = NumberFormat::Date); c5(); }));
            let s6 = st.clone(); let c6 = cb.clone();
            add_entry(vb, pop, "Plain text", Box::new(move || { apply_style_toggle(&s6, |cs| cs.num_fmt = NumberFormat::Text); c6(); }));
            vb.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            let s7 = st.clone(); let c7 = cb.clone();
            add_entry(vb, pop, "Toggle text wrap", Box::new(move || { apply_style_toggle(&s7, |cs| cs.wrap = !cs.wrap); c7(); }));
            let s8 = st.clone(); let c8 = cb.clone();
            add_entry(vb, pop, "Clear formatting", Box::new(move || { apply_style_toggle(&s8, |cs| *cs = CellStyle::default()); c8(); }));
        })));
    }

    // Data
    {
        let st = state.clone();
        let cb = on_sync.clone();
        strip.append(&make_menu("Data", Box::new(move |vb, pop| {
            let s1 = st.clone(); let c1 = cb.clone();
            add_entry(vb, pop, "Toggle auto-filter (Ctrl+Shift+L)", Box::new(move || { toggle_auto_filter(&s1); c1(); }));
            let s2 = st.clone();
            add_entry(vb, pop, "Quick filter bar (Ctrl+Shift+F)", Box::new(move || toggle_quick_filter_bar(&s2)));
            let s3 = st.clone(); let c3 = cb.clone();
            add_entry(vb, pop, "Clear all filters", Box::new(move || { clear_all_filters(&s3); c3(); }));
            vb.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            let s4 = st.clone(); let c4 = cb.clone();
            add_entry(vb, pop, "Sort column A → Z", Box::new(move || {
                let col = s4.borrow().view.active_col;
                perform_sort(&s4, col, SortOrder::Ascending);
                c4();
            }));
            let s5 = st.clone(); let c5 = cb.clone();
            add_entry(vb, pop, "Sort column Z → A", Box::new(move || {
                let col = s5.borrow().view.active_col;
                perform_sort(&s5, col, SortOrder::Descending);
                c5();
            }));
            vb.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            let s6 = st.clone(); let c6 = cb.clone();
            add_entry(vb, pop, "Auto-fit active column", Box::new(move || {
                let col = s6.borrow().view.active_col;
                canvas::auto_fit_column(&s6, col);
                c6();
            }));
        })));
    }

    // Help
    {
        let w = window.clone();
        strip.append(&make_menu("Help", Box::new(move |vb, pop| {
            let w1 = w.clone();
            add_entry(vb, pop, "Keyboard shortcuts", Box::new(move || show_shortcuts_dialog(&w1)));
            let w2 = w.clone();
            add_entry(vb, pop, "About Gridlet", Box::new(move || show_about_dialog(&w2)));
        })));
    }

    strip
}

fn build_toolbar(state: SharedState, on_sync: Rc<dyn Fn()>) -> gtk::Box {
    let tb = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    tb.add_css_class("sheets-toolbar");

    let sep = || {
        let s = gtk::Separator::new(gtk::Orientation::Vertical);
        s.add_css_class("tb-sep");
        s
    };

    let make_dyn_toggle = |kind: IconKind, tip: &str| {
        let tint = Rc::new(Cell::new(false));
        let da = icons::make_dynamic_icon(kind, 18, Rc::new(Cell::new(None)), tint.clone());
        let b = gtk::ToggleButton::new();
        b.set_child(Some(&da));
        b.add_css_class("tb-icon-btn");
        b.set_tooltip_text(Some(tip));
        (b, tint, da)
    };

    // Quick File Access (Excel / Sheets feel)
    let open_btn = icons::icon_button(IconKind::Open, "Open spreadsheet (Ctrl+O)");
    {
        let st = state.clone(); let cb = on_sync.clone();
        open_btn.connect_clicked(move |_| open_file_flow(st.clone(), cb.clone()));
    }
    let save_btn = icons::icon_button(IconKind::Save, "Save (Ctrl+S)");
    {
        let st = state.clone(); let cb = on_sync.clone();
        save_btn.connect_clicked(move |_| save_file(st.clone(), cb.clone()));
    }
    tb.append(&open_btn);
    tb.append(&save_btn);
    tb.append(&sep());

    // Undo / Redo
    let undo_btn = icons::icon_button(IconKind::Undo, "Undo (Ctrl+Z)");
    {
        let st = state.clone(); let cb = on_sync.clone();
        undo_btn.connect_clicked(move |_| { perform_undo(&st); cb(); });
    }
    let redo_btn = icons::icon_button(IconKind::Redo, "Redo (Ctrl+Y)");
    {
        let st = state.clone(); let cb = on_sync.clone();
        redo_btn.connect_clicked(move |_| { perform_redo(&st); cb(); });
    }
    tb.append(&undo_btn);
    tb.append(&redo_btn);

    // Zoom selector
    let zoom_btn = gtk::MenuButton::builder().label("100%").build();
    zoom_btn.add_css_class("tb-menu-btn");
    zoom_btn.set_has_frame(false);
    zoom_btn.set_tooltip_text(Some("Zoom level"));
    let zoom_pop = gtk::Popover::new();
    let zoom_list = gtk::Box::new(gtk::Orientation::Vertical, 1);
    for pct in [75, 90, 100, 115, 125, 150, 200] {
        let zb = gtk::Button::with_label(&format!("{pct}%"));
        zb.add_css_class("menu-btn");
        let st = state.clone();
        let cb = on_sync.clone();
        let zp = zoom_pop.clone();
        zb.connect_clicked(move |_| {
            st.borrow_mut().view.zoom = pct as f64 / 100.0;
            zp.popdown();
            cb();
        });
        zoom_list.append(&zb);
    }
    zoom_pop.set_child(Some(&zoom_list));
    zoom_btn.set_popover(Some(&zoom_pop));
    tb.append(&zoom_btn);
    tb.append(&sep());

    // Number format group ($, %, .0←, .00→, 123▾)
    let curr_btn = gtk::Button::with_label("$");
    curr_btn.add_css_class("tb-btn");
    curr_btn.set_tooltip_text(Some("Format as currency ($1,000.00)"));
    {
        let st = state.clone(); let cb = on_sync.clone();
        curr_btn.connect_clicked(move |_| {
            apply_style_toggle(&st, |cs| cs.num_fmt = NumberFormat::Currency { symbol: "$".into(), decimals: 2 });
            cb();
        });
    }
    let pct_btn = gtk::Button::with_label("%");
    pct_btn.add_css_class("tb-btn");
    pct_btn.set_tooltip_text(Some("Format as percent (12.5%)"));
    {
        let st = state.clone(); let cb = on_sync.clone();
        pct_btn.connect_clicked(move |_| {
            apply_style_toggle(&st, |cs| cs.num_fmt = NumberFormat::Percent { decimals: 1 });
            cb();
        });
    }
    let dec_down = icons::icon_button(IconKind::DecDown, "Decrease decimal places");
    {
        let st = state.clone(); let cb = on_sync.clone();
        dec_down.connect_clicked(move |_| {
            apply_style_toggle(&st, |cs| cs.num_fmt = ops::adjust_decimal_places(&cs.num_fmt, -1));
            cb();
        });
    }
    let dec_up = icons::icon_button(IconKind::DecUp, "Increase decimal places");
    {
        let st = state.clone(); let cb = on_sync.clone();
        dec_up.connect_clicked(move |_| {
            apply_style_toggle(&st, |cs| cs.num_fmt = ops::adjust_decimal_places(&cs.num_fmt, 1));
            cb();
        });
    }
    let more_fmt_btn = gtk::MenuButton::builder().label("123").build();
    more_fmt_btn.add_css_class("tb-menu-btn");
    more_fmt_btn.set_has_frame(false);
    more_fmt_btn.set_tooltip_text(Some("More number formats"));
    let mf_pop = gtk::Popover::new();
    let mf_box = gtk::Box::new(gtk::Orientation::Vertical, 1);
    for (lbl, fmt) in [
        ("Automatic", NumberFormat::General),
        ("Plain text", NumberFormat::Text),
        ("Number (1,000.12)", NumberFormat::Number { decimals: 2, thousands: true }),
        ("Integer (1,000)", NumberFormat::Number { decimals: 0, thousands: true }),
        ("Currency ($1,000.12)", NumberFormat::Currency { symbol: "$".into(), decimals: 2 }),
        ("Percent (12.5%)", NumberFormat::Percent { decimals: 1 }),
        ("Date (YYYY-MM-DD)", NumberFormat::Date),
        ("Date & Time", NumberFormat::DateTime),
    ] {
        let b = gtk::Button::with_label(lbl);
        b.add_css_class("menu-btn");
        b.set_halign(gtk::Align::Fill);
        if let Some(l) = b.child().and_then(|c| c.downcast::<gtk::Label>().ok()) {
            l.set_halign(gtk::Align::Start);
        }
        let st = state.clone(); let cb = on_sync.clone(); let p = mf_pop.clone();
        b.connect_clicked(move |_| {
            let nf = fmt.clone();
            apply_style_toggle(&st, |cs| cs.num_fmt = nf.clone());
            p.popdown();
            cb();
        });
        mf_box.append(&b);
    }
    mf_pop.set_child(Some(&mf_box));
    more_fmt_btn.set_popover(Some(&mf_pop));

    tb.append(&curr_btn);
    tb.append(&pct_btn);
    tb.append(&dec_down);
    tb.append(&dec_up);
    tb.append(&more_fmt_btn);
    tb.append(&sep());

    // Editable Font Size combo (Google Sheets − [10▾] +)
    let fs_minus = gtk::Button::with_label("−");
    fs_minus.add_css_class("stepper-btn");
    fs_minus.set_tooltip_text(Some("Decrease font size"));

    let font_size_entry = gtk::Entry::new();
    font_size_entry.add_css_class("font-size-entry");
    font_size_entry.set_width_chars(3);
    font_size_entry.set_max_width_chars(3);
    gtk::prelude::EntryExt::set_alignment(&font_size_entry, 0.5);
    font_size_entry.set_text(&crate::model::DEFAULT_FONT_SIZE.to_string());
    font_size_entry.set_tooltip_text(Some("Type a font size (6–72) and press Enter"));

    let fs_preset_btn = gtk::MenuButton::new();
    fs_preset_btn.add_css_class("font-size-arrow");
    fs_preset_btn.set_has_frame(false);
    fs_preset_btn.set_tooltip_text(Some("Choose font size"));
    let fs_pop = gtk::Popover::new();
    let fs_list = gtk::Box::new(gtk::Orientation::Vertical, 1);
    for sz in [8u16, 9, 10, 11, 12, 14, 16, 18, 20, 24, 28, 36, 48] {
        let b = gtk::Button::with_label(&sz.to_string());
        b.add_css_class("menu-btn");
        let st = state.clone(); let cb = on_sync.clone(); let p = fs_pop.clone();
        b.connect_clicked(move |_| {
            apply_font_size(&st, sz);
            p.popdown();
            cb();
        });
        fs_list.append(&b);
    }
    fs_pop.set_child(Some(&fs_list));
    fs_preset_btn.set_popover(Some(&fs_pop));

    let fs_plus = gtk::Button::with_label("+");
    fs_plus.add_css_class("stepper-btn");
    fs_plus.set_tooltip_text(Some("Increase font size"));

    {
        let st = state.clone(); let cb = on_sync.clone();
        fs_minus.connect_clicked(move |_| {
            step_font_size(&st, -1);
            cb();
        });
    }
    {
        let st = state.clone(); let cb = on_sync.clone();
        fs_plus.connect_clicked(move |_| {
            step_font_size(&st, 1);
            cb();
        });
    }
    {
        let st = state.clone(); let cb = on_sync.clone();
        font_size_entry.connect_activate(move |e| {
            if let Ok(sz) = e.text().trim().parse::<u16>() {
                apply_font_size(&st, sz.clamp(6, 72));
            }
            let cv = st.borrow().widgets.canvas.clone();
            cb();
            if let Some(c) = cv { c.grab_focus(); }
        });
    }
    // Also apply typed font size if user clicks away without hitting Enter!
    let fs_focus = gtk::EventControllerFocus::new();
    {
        let st = state.clone(); let cb = on_sync.clone();
        let fse = font_size_entry.clone();
        fs_focus.connect_leave(move |_| {
            if st.borrow().syncing_ui { return; }
            if let Ok(sz) = fse.text().trim().parse::<u16>() {
                let cur = {
                    let s = st.borrow();
                    let st_c = s.wb.active().get_style(s.view.active_row, s.view.active_col);
                    if st_c.font_size == 0 { crate::model::DEFAULT_FONT_SIZE } else { st_c.font_size }
                };
                let clamped = sz.clamp(6, 72);
                if clamped != cur {
                    apply_font_size(&st, clamped);
                    cb();
                }
            }
        });
    }
    font_size_entry.add_controller(fs_focus);
    tb.append(&fs_minus);
    tb.append(&font_size_entry);
    tb.append(&fs_preset_btn);
    tb.append(&fs_plus);
    tb.append(&sep());

    // Bold / Italic / Underline / Strikethrough (crisp Cairo icons!)
    let (bold_btn, bold_tint, bold_da) = make_dyn_toggle(IconKind::Bold, "Bold (Ctrl+B)");
    {
        let st = state.clone(); let cb = on_sync.clone();
        bold_btn.connect_toggled(move |b| {
            if st.borrow().syncing_ui { return; }
            let on = b.is_active();
            apply_style_toggle(&st, |cs| cs.bold = on);
            cb();
        });
    }
    let (italic_btn, italic_tint, italic_da) = make_dyn_toggle(IconKind::Italic, "Italic (Ctrl+I)");
    {
        let st = state.clone(); let cb = on_sync.clone();
        italic_btn.connect_toggled(move |b| {
            if st.borrow().syncing_ui { return; }
            let on = b.is_active();
            apply_style_toggle(&st, |cs| cs.italic = on);
            cb();
        });
    }
    let (underline_btn, underline_tint, underline_da) = make_dyn_toggle(IconKind::Underline, "Underline (Ctrl+U)");
    {
        let st = state.clone(); let cb = on_sync.clone();
        underline_btn.connect_toggled(move |b| {
            if st.borrow().syncing_ui { return; }
            let on = b.is_active();
            apply_style_toggle(&st, |cs| cs.underline = on);
            cb();
        });
    }
    let (strike_btn, strike_tint, strike_da) = make_dyn_toggle(IconKind::Strike, "Strikethrough");
    {
        let st = state.clone(); let cb = on_sync.clone();
        strike_btn.connect_toggled(move |b| {
            if st.borrow().syncing_ui { return; }
            let on = b.is_active();
            apply_style_toggle(&st, |cs| cs.strikethrough = on);
            cb();
        });
    }
    tb.append(&bold_btn);
    tb.append(&italic_btn);
    tb.append(&underline_btn);
    tb.append(&strike_btn);

    // Text color & Fill bucket pickers with live color bars!
    let fg_accent: Rc<Cell<Option<Rgb>>> = Rc::new(Cell::new(None));
    let fg_da = icons::make_dynamic_icon(IconKind::TextColor, 18, fg_accent.clone(), Rc::new(Cell::new(false)));
    let fg_btn = gtk::MenuButton::new();
    fg_btn.set_child(Some(&fg_da));
    fg_btn.add_css_class("tb-menu-btn");
    fg_btn.set_has_frame(false);
    fg_btn.set_tooltip_text(Some("Text color"));
    {
        let st = state.clone(); let cb = on_sync.clone();
        build_color_popover(&fg_btn, move |rgb| {
            apply_style_toggle(&st, |cs| cs.fg_color = rgb);
            cb();
        });
    }

    let bg_accent: Rc<Cell<Option<Rgb>>> = Rc::new(Cell::new(None));
    let bg_da = icons::make_dynamic_icon(IconKind::FillBucket, 18, bg_accent.clone(), Rc::new(Cell::new(false)));
    let bg_btn = gtk::MenuButton::new();
    bg_btn.set_child(Some(&bg_da));
    bg_btn.add_css_class("tb-menu-btn");
    bg_btn.set_has_frame(false);
    bg_btn.set_tooltip_text(Some("Fill color"));
    {
        let st = state.clone(); let cb = on_sync.clone();
        build_color_popover(&bg_btn, move |rgb| {
            apply_style_toggle(&st, |cs| cs.bg_color = rgb);
            cb();
        });
    }

    // Borders dropdown with crisp 2x2 grid icon
    let border_btn = gtk::MenuButton::new();
    border_btn.set_child(Some(&icons::make_icon(IconKind::Borders, 18)));
    border_btn.add_css_class("tb-menu-btn");
    border_btn.set_has_frame(false);
    border_btn.set_tooltip_text(Some("Borders"));
    let bp = gtk::Popover::new();
    let bv = gtk::Box::new(gtk::Orientation::Vertical, 1);
    for (lbl, bval) in [
        ("All borders", Borders::all()),
        ("Top border", Borders { top: true, ..Borders::none() }),
        ("Bottom border", Borders { bottom: true, ..Borders::none() }),
        ("Left border", Borders { left: true, ..Borders::none() }),
        ("Right border", Borders { right: true, ..Borders::none() }),
        ("Clear borders", Borders::none()),
    ] {
        let bb = gtk::Button::with_label(lbl);
        bb.add_css_class("menu-btn");
        bb.set_halign(gtk::Align::Fill);
        if let Some(l) = bb.child().and_then(|c| c.downcast::<gtk::Label>().ok()) {
            l.set_halign(gtk::Align::Start);
        }
        let st = state.clone(); let cb = on_sync.clone(); let p = bp.clone();
        bb.connect_clicked(move |_| {
            apply_style_toggle(&st, |cs| cs.borders = bval);
            p.popdown();
            cb();
        });
        bv.append(&bb);
    }
    bp.set_child(Some(&bv));
    border_btn.set_popover(Some(&bp));

    tb.append(&fg_btn);
    tb.append(&bg_btn);
    tb.append(&border_btn);
    tb.append(&sep());

    // Alignment toggle buttons (Left / Center / Right) + Text wrap + Freeze header row
    let align_left_btn = gtk::ToggleButton::new();
    align_left_btn.set_child(Some(&icons::make_icon(IconKind::AlignLeft, 18)));
    align_left_btn.add_css_class("tb-icon-btn");
    align_left_btn.set_tooltip_text(Some("Align left"));
    {
        let st = state.clone(); let cb = on_sync.clone();
        align_left_btn.connect_toggled(move |b| {
            if st.borrow().syncing_ui { return; }
            if b.is_active() { apply_style_toggle(&st, |cs| cs.h_align = HAlign::Left); cb(); }
        });
    }
    let align_center_btn = gtk::ToggleButton::new();
    align_center_btn.set_child(Some(&icons::make_icon(IconKind::AlignCenter, 18)));
    align_center_btn.add_css_class("tb-icon-btn");
    align_center_btn.set_tooltip_text(Some("Align center"));
    {
        let st = state.clone(); let cb = on_sync.clone();
        align_center_btn.connect_toggled(move |b| {
            if st.borrow().syncing_ui { return; }
            if b.is_active() { apply_style_toggle(&st, |cs| cs.h_align = HAlign::Center); cb(); }
        });
    }
    let align_right_btn = gtk::ToggleButton::new();
    align_right_btn.set_child(Some(&icons::make_icon(IconKind::AlignRight, 18)));
    align_right_btn.add_css_class("tb-icon-btn");
    align_right_btn.set_tooltip_text(Some("Align right"));
    {
        let st = state.clone(); let cb = on_sync.clone();
        align_right_btn.connect_toggled(move |b| {
            if st.borrow().syncing_ui { return; }
            if b.is_active() { apply_style_toggle(&st, |cs| cs.h_align = HAlign::Right); cb(); }
        });
    }
    let (wrap_btn, wrap_tint, wrap_da) = make_dyn_toggle(IconKind::Wrap, "Text wrapping");
    {
        let st = state.clone(); let cb = on_sync.clone();
        wrap_btn.connect_toggled(move |b| {
            if st.borrow().syncing_ui { return; }
            let on = b.is_active();
            apply_style_toggle(&st, |cs| cs.wrap = on);
            cb();
        });
    }
    let (freeze_btn, freeze_tint, freeze_da) = make_dyn_toggle(IconKind::Freeze, "Freeze top header row");
    {
        let st = state.clone(); let cb = on_sync.clone();
        freeze_btn.connect_toggled(move |b| {
            if st.borrow().syncing_ui { return; }
            let on = b.is_active();
            let mut s = st.borrow_mut();
            s.wb.active_mut().frozen_rows = if on { 1 } else { 0 };
            s.wb.dirty = true;
            drop(s);
            cb();
        });
    }
    tb.append(&align_left_btn);
    tb.append(&align_center_btn);
    tb.append(&align_right_btn);
    tb.append(&wrap_btn);
    tb.append(&freeze_btn);
    tb.append(&sep());

    // Prominent Data Group: Filter toggle (icon + label!) & Sort A→Z / Z→A vector icons!
    let filter_tint = Rc::new(Cell::new(false));
    let filter_da = icons::make_dynamic_icon(IconKind::Filter, 16, Rc::new(Cell::new(None)), filter_tint.clone());
    let filter_row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    filter_row.set_valign(gtk::Align::Center);
    filter_row.append(&filter_da);
    filter_row.append(&gtk::Label::new(Some("Filter")));
    let filter_toggle_btn = gtk::ToggleButton::new();
    filter_toggle_btn.set_child(Some(&filter_row));
    filter_toggle_btn.add_css_class("tb-btn");
    filter_toggle_btn.set_tooltip_text(Some("Toggle column Auto-Filter (Ctrl+Shift+L)"));
    {
        let st = state.clone(); let cb = on_sync.clone();
        filter_toggle_btn.connect_toggled(move |_| {
            if st.borrow().syncing_ui { return; }
            toggle_auto_filter(&st);
            cb();
        });
    }
    let sort_az_btn = icons::icon_button(IconKind::SortAz, "Sort column A → Z");
    {
        let st = state.clone(); let cb = on_sync.clone();
        sort_az_btn.connect_clicked(move |_| {
            let col = st.borrow().view.active_col;
            perform_sort(&st, col, SortOrder::Ascending);
            cb();
        });
    }
    let sort_za_btn = icons::icon_button(IconKind::SortZa, "Sort column Z → A");
    {
        let st = state.clone(); let cb = on_sync.clone();
        sort_za_btn.connect_clicked(move |_| {
            let col = st.borrow().view.active_col;
            perform_sort(&st, col, SortOrder::Descending);
            cb();
        });
    }
    let reset_filter_btn = gtk::Button::with_label("↺ Reset filter");
    reset_filter_btn.add_css_class("reset-filter-btn");
    reset_filter_btn.set_tooltip_text(Some("Clear all filters, quick filter, and restore original row order"));
    reset_filter_btn.set_visible(false);
    {
        let st = state.clone(); let cb = on_sync.clone();
        reset_filter_btn.connect_clicked(move |_| {
            clear_all_filters(&st);
            cb();
        });
    }
    tb.append(&filter_toggle_btn);
    tb.append(&sort_az_btn);
    tb.append(&sort_za_btn);
    tb.append(&reset_filter_btn);

    {
        let mut s = state.borrow_mut();
        s.widgets.undo_btn = Some(undo_btn);
        s.widgets.redo_btn = Some(redo_btn);
        s.widgets.zoom_btn = Some(zoom_btn);
        s.widgets.font_size_entry = Some(font_size_entry);
        s.widgets.bold_btn = Some(bold_btn);
        s.widgets.bold_tint = Some((bold_tint, bold_da));
        s.widgets.italic_btn = Some(italic_btn);
        s.widgets.italic_tint = Some((italic_tint, italic_da));
        s.widgets.underline_btn = Some(underline_btn);
        s.widgets.underline_tint = Some((underline_tint, underline_da));
        s.widgets.strike_btn = Some(strike_btn);
        s.widgets.strike_tint = Some((strike_tint, strike_da));
        s.widgets.fg_icon = Some((fg_accent, fg_da));
        s.widgets.bg_icon = Some((bg_accent, bg_da));
        s.widgets.align_left_btn = Some(align_left_btn);
        s.widgets.align_center_btn = Some(align_center_btn);
        s.widgets.align_right_btn = Some(align_right_btn);
        s.widgets.wrap_btn = Some(wrap_btn);
        s.widgets.wrap_tint = Some((wrap_tint, wrap_da));
        s.widgets.freeze_btn = Some(freeze_btn);
        s.widgets.freeze_tint = Some((freeze_tint, freeze_da));
        s.widgets.filter_toggle_btn = Some(filter_toggle_btn);
        s.widgets.reset_filter_btn = Some(reset_filter_btn);
        s.widgets.filter_tint = Some((filter_tint, filter_da));
    }

    tb
}

fn build_formula_bar(state: SharedState, on_sync: Rc<dyn Fn()>) -> gtk::Box {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    bar.add_css_class("formula-bar");

    let name_box = gtk::Entry::new();
    name_box.add_css_class("name-box");
    name_box.set_width_chars(9);
    name_box.set_max_width_chars(14);
    name_box.set_tooltip_text(Some("Cell reference or range — press Enter to jump"));

    let sep1 = gtk::Separator::new(gtk::Orientation::Vertical);
    let fx_lbl = gtk::Label::new(Some("fx"));
    fx_lbl.add_css_class("fx-label");

    let formula_entry = gtk::Entry::new();
    formula_entry.add_css_class("formula-entry");
    formula_entry.set_hexpand(true);
    formula_entry.set_placeholder_text(Some("Value or formula (e.g. =SUM(A1:A10))"));

    bar.append(&name_box);
    bar.append(&sep1);
    bar.append(&fx_lbl);
    bar.append(&formula_entry);

    // Jump to cell/range via Name Box
    {
        let st = state.clone(); let cb = on_sync.clone();
        name_box.connect_activate(move |nb| {
            let txt = nb.text().trim().to_string();
            if let Some(range) = RangeAddr::parse_a1(&txt) {
                let mut s = st.borrow_mut();
                s.view.active_row = range.start.row;
                s.view.active_col = range.start.col;
                s.view.selection = range;
                s.ensure_cell_visible(range.start.row, range.start.col);
                let cv = s.widgets.canvas.clone();
                drop(s);
                cb();
                if let Some(c) = cv { c.grab_focus(); }
            }
        });
    }

    // Commit formula bar edit on Enter
    {
        let st = state.clone(); let cb = on_sync.clone();
        formula_entry.connect_activate(move |fe| {
            let raw = fe.text().to_string();
            let cv = {
                let mut s = st.borrow_mut();
                let si = s.wb.active_sheet;
                let (r, c) = s.editing.take().unwrap_or((s.view.active_row, s.view.active_col));
                if let Some(ed) = &s.widgets.inline_editor {
                    ed.set_visible(false);
                }
                let before = crate::model::history::History::snapshot_cell(s.wb.active(), r, c);
                s.wb.set_cell_input(si, r, c, &raw);
                let after = crate::model::history::History::snapshot_cell(s.wb.active(), r, c);
                s.history.push(UndoEntry::Cells {
                    sheet_idx: si,
                    before: vec![before],
                    after: vec![after],
                    label: "Edit cell".into(),
                });
                let ds = s.wb.date_system;
                filter::recompute_visible_rows(s.wb.active_mut(), ds);
                s.refresh_view_rows();
                s.refresh_search();
                s.widgets.canvas.clone()
            };
            canvas::step_selection(&st, 1, 0, false);
            cb();
            if let Some(c) = cv { c.grab_focus(); }
        });
    }

    {
        let mut s = state.borrow_mut();
        s.widgets.name_box = Some(name_box);
        s.widgets.formula_entry = Some(formula_entry);
    }

    bar
}

fn build_quick_filter_bar(state: SharedState, on_sync: Rc<dyn Fn()>) -> gtk::Box {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bar.add_css_class("quick-filter-bar");
    bar.set_visible(false);

    let lbl = gtk::Label::new(Some("Quick filter rows:"));
    lbl.add_css_class("filter-section-label");
    let entry = gtk::Entry::new();
    entry.add_css_class("quick-filter-entry");
    entry.set_hexpand(true);
    entry.set_placeholder_text(Some("Type words to filter rows across all columns (e.g. \"acme\" paid)..."));

    let clear_btn = gtk::Button::with_label("Clear");
    clear_btn.add_css_class("tb-btn");
    let close_btn = gtk::Button::with_label("×");
    close_btn.add_css_class("tb-btn");

    bar.append(&lbl);
    bar.append(&entry);
    bar.append(&clear_btn);
    bar.append(&close_btn);

    {
        let st = state.clone(); let cb = on_sync.clone();
        entry.connect_changed(move |e| {
            let txt = e.text().to_string();
            {
                let mut s = st.borrow_mut();
                if s.syncing_ui { return; }
                let ds = s.wb.date_system;
                s.wb.active_mut().quick_filter = txt;
                filter::recompute_visible_rows(s.wb.active_mut(), ds);
                s.refresh_view_rows();
                s.refresh_search();
            }
            cb();
        });
    }
    {
        let e = entry.clone();
        clear_btn.connect_clicked(move |_| e.set_text(""));
    }
    {
        let b = bar.clone();
        let e = entry.clone();
        close_btn.connect_clicked(move |_| {
            e.set_text("");
            b.set_visible(false);
        });
    }

    let key_ctrl = gtk::EventControllerKey::new();
    {
        let b = bar.clone();
        let e = entry.clone();
        let st = state.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                e.set_text("");
                b.set_visible(false);
                if let Some(cv) = st.borrow().widgets.canvas.clone() {
                    cv.grab_focus();
                }
                return gtk::glib::Propagation::Stop;
            }
            gtk::glib::Propagation::Proceed
        });
    }
    entry.add_controller(key_ctrl);

    let mut s = state.borrow_mut();
    s.widgets.quick_filter_bar = Some(bar.clone());
    s.widgets.quick_filter_entry = Some(entry);
    bar
}

fn build_bottom_bar(
    state: SharedState,
    on_sync: Rc<dyn Fn()>,
) -> (gtk::Box, gtk::Box, gtk::Label, gtk::Button) {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bar.add_css_class("bottom-bar");

    let add_btn = icons::icon_button(IconKind::AddSheet, "Add sheet");
    {
        let st = state.clone(); let cb = on_sync.clone();
        add_btn.connect_clicked(move |_| {
            add_sheet(&st);
            cb();
        });
    }
    bar.append(&add_btn);

    let tabs_scroll = gtk::ScrolledWindow::new();
    tabs_scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
    tabs_scroll.set_hexpand(true);
    let tabs_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    tabs_scroll.set_child(Some(&tabs_box));
    bar.append(&tabs_scroll);

    let filter_status_btn = gtk::Button::new();
    filter_status_btn.add_css_class("status-chip");
    filter_status_btn.set_tooltip_text(Some("Click to clear all active filters"));
    filter_status_btn.set_visible(false);
    {
        let st = state.clone(); let cb = on_sync.clone();
        filter_status_btn.connect_clicked(move |_| {
            clear_all_filters(&st);
            cb();
        });
    }
    bar.append(&filter_status_btn);

    let stats_lbl = gtk::Label::new(None);
    stats_lbl.add_css_class("stats-pill");
    stats_lbl.set_visible(false);
    bar.append(&stats_lbl);

    (bar, tabs_box, stats_lbl, filter_status_btn)
}

fn rebuild_sheet_tabs(state: &SharedState, on_sync: Rc<dyn Fn()>) {
    let (tabs_box_opt, names, active_idx, win_opt) = {
        let s = state.borrow();
        (
            s.widgets.tabs_box.clone(),
            s.wb.sheets.iter().map(|sh| sh.name.clone()).collect::<Vec<_>>(),
            s.wb.active_sheet,
            s.widgets.window.clone(),
        )
    };
    let Some(tabs_box) = tabs_box_opt else {
        return;
    };
    while let Some(c) = tabs_box.first_child() {
        tabs_box.remove(&c);
    }
    for (idx, name) in names.iter().enumerate() {
        let btn = gtk::Button::with_label(name);
        btn.add_css_class("sheet-tab-btn");
        if idx == active_idx {
            btn.add_css_class("active-tab");
        }
        {
            let st = state.clone();
            let cb = on_sync.clone();
            btn.connect_clicked(move |_| {
                switch_sheet(&st, idx);
                cb();
            });
        }
        // Right-click tab context menu (Rename / Duplicate / Delete)
        let rc = gtk::GestureClick::new();
        rc.set_button(3);
        {
            let st = state.clone();
            let cb = on_sync.clone();
            let b = btn.clone();
            let n = name.clone();
            let w = win_opt.clone();
            rc.connect_pressed(move |_, _, px, py| {
                let pop = gtk::Popover::new();
                pop.set_parent(&b);
                pop.set_pointing_to(Some(&gtk::gdk::Rectangle::new(px as i32, py as i32, 1, 1)));
                let pc = pop.clone();
                pop.connect_closed(move |_| {
                    let p = pc.clone();
                    gtk::glib::idle_add_local_once(move || p.unparent());
                });
                let vb = gtk::Box::new(gtk::Orientation::Vertical, 1);

                let ren = gtk::Button::with_label("Rename");
                ren.add_css_class("menu-btn");
                {
                    let p = pop.clone(); let st2 = st.clone(); let cb2 = cb.clone();
                    let w2 = w.clone(); let n2 = n.clone();
                    ren.connect_clicked(move |_| {
                        p.popdown();
                        if let Some(win) = &w2 {
                            let st3 = st2.clone(); let cb3 = cb2.clone();
                            show_rename_sheet_dialog(win, &n2, move |new_name| {
                                let mut s = st3.borrow_mut();
                                if let Some(sh) = s.wb.sheets.get_mut(idx) {
                                    sh.name = new_name;
                                    s.wb.dirty = true;
                                }
                                drop(s);
                                cb3();
                            });
                        }
                    });
                }
                let dup = gtk::Button::with_label("Duplicate");
                dup.add_css_class("menu-btn");
                {
                    let p = pop.clone(); let st2 = st.clone(); let cb2 = cb.clone();
                    dup.connect_clicked(move |_| {
                        p.popdown();
                        let mut s = st2.borrow_mut();
                        if let Some(orig) = s.wb.sheets.get(idx).cloned() {
                            let new_name = s.wb.unique_sheet_name(&format!("{} Copy", orig.name));
                            let mut copy = orig;
                            copy.name = new_name;
                            copy.rebuild_style_lookup();
                            s.wb.sheets.insert(idx + 1, copy);
                            s.sheet_views.insert(idx + 1, ViewState::default());
                            s.wb.dirty = true;
                        }
                        drop(s);
                        switch_sheet(&st2, idx + 1);
                        cb2();
                    });
                }
                let del = gtk::Button::with_label("Delete");
                del.add_css_class("menu-btn");
                {
                    let p = pop.clone(); let st2 = st.clone(); let cb2 = cb.clone();
                    del.connect_clicked(move |_| {
                        p.popdown();
                        let mut s = st2.borrow_mut();
                        if s.wb.sheets.len() <= 1 {
                            return;
                        }
                        s.wb.sheets.remove(idx);
                        if idx < s.sheet_views.len() {
                            s.sheet_views.remove(idx);
                        }
                        let new_idx = idx.min(s.wb.sheets.len() - 1);
                        s.wb.active_sheet = new_idx;
                        s.view = s.sheet_views.get(new_idx).cloned().unwrap_or_default();
                        s.wb.dirty = true;
                        s.refresh_view_rows();
                        s.refresh_search();
                        drop(s);
                        cb2();
                    });
                }
                vb.append(&ren);
                vb.append(&dup);
                vb.append(&del);
                pop.set_child(Some(&vb));
                pop.popup();
            });
        }
        btn.add_controller(rc);
        tabs_box.append(&btn);
    }
}

fn switch_sheet(state: &SharedState, idx: usize) {
    let (qf, qf_entry) = {
        let mut s = state.borrow_mut();
        if idx >= s.wb.sheets.len() || idx == s.wb.active_sheet {
            return;
        }
        let cur = s.wb.active_sheet;
        while s.sheet_views.len() < s.wb.sheets.len() {
            s.sheet_views.push(ViewState::default());
        }
        s.sheet_views[cur] = s.view.clone();
        s.wb.active_sheet = idx;
        s.view = s.sheet_views[idx].clone();
        let qf = s.wb.active().quick_filter.clone();
        s.refresh_view_rows();
        s.refresh_search();
        s.syncing_ui = true;
        (qf, s.widgets.quick_filter_entry.clone())
    };
    if let Some(e) = qf_entry {
        e.set_text(&qf);
    }
    state.borrow_mut().syncing_ui = false;
}

fn add_sheet(state: &SharedState) {
    let mut s = state.borrow_mut();
    let name = s.wb.unique_sheet_name(&format!("Sheet{}", s.wb.sheets.len() + 1));
    s.wb.sheets.push(crate::model::Sheet::new(name));
    s.sheet_views.push(ViewState::default());
    let idx = s.wb.sheets.len() - 1;
    let cur = s.wb.active_sheet;
    s.sheet_views[cur] = s.view.clone();
    s.wb.active_sheet = idx;
    s.view = ViewState::default();
    s.wb.dirty = true;
    s.refresh_view_rows();
    s.refresh_search();
}

fn toggle_auto_filter(state: &SharedState) {
    let mut s = state.borrow_mut();
    let ds = s.wb.date_system;
    filter::toggle_filter(s.wb.active_mut(), None, ds);
    s.refresh_view_rows();
    s.refresh_search();
}

fn toggle_quick_filter_bar(state: &SharedState) {
    let (bar_opt, entry_opt) = {
        let s = state.borrow();
        (s.widgets.quick_filter_bar.clone(), s.widgets.quick_filter_entry.clone())
    };
    if let Some(bar) = bar_opt {
        let vis = !bar.is_visible();
        bar.set_visible(vis);
        if vis {
            if let Some(e) = entry_opt {
                e.grab_focus();
            }
        } else if let Some(e) = entry_opt {
            e.set_text("");
        }
    }
}

fn clear_all_filters(state: &SharedState) {
    let qf_entry = {
        let mut s = state.borrow_mut();
        let ds = s.wb.date_system;
        ops::reset_filters_and_order(s.wb.active_mut(), ds);
        s.refresh_view_rows();
        s.refresh_search();
        s.syncing_ui = true;
        s.widgets.quick_filter_entry.clone()
    };
    if let Some(e) = qf_entry {
        e.set_text("");
    }
    state.borrow_mut().syncing_ui = false;
}

pub fn apply_font_size(state: &SharedState, new_size: u16) {
    let clamped = new_size.clamp(6, 72);
    apply_style_toggle(state, |cs| cs.font_size = clamped);
    // Auto-grow touched row heights so larger text never clips vertically!
    let mut s = state.borrow_mut();
    let sel = s.view.selection;
    let needed_h = (clamped as f64 * 1.9 + 6.0).max(crate::model::DEFAULT_ROW_HEIGHT);
    let r_end = sel.end.row.min(sel.start.row + 500);
    for r in sel.start.row..=r_end {
        let cur_h = s.wb.active().row_height(r);
        if cur_h < needed_h {
            s.wb.active_mut().row_heights.insert(r, needed_h);
        }
    }
}

pub fn step_font_size(state: &SharedState, delta: i16) {
    let cur = {
        let s = state.borrow();
        let st = s.wb.active().get_style(s.view.active_row, s.view.active_col);
        if st.font_size == 0 { crate::model::DEFAULT_FONT_SIZE } else { st.font_size }
    };
    let next = (cur as i16 + delta).clamp(6, 72) as u16;
    apply_font_size(state, next);
}

fn apply_style_toggle(state: &SharedState, mut f: impl FnMut(&mut CellStyle)) {
    let mut s = state.borrow_mut();
    let si = s.wb.active_sheet;
    let sel = s.view.selection;
    let max_cells = 10_000usize;
    let mut coords = Vec::new();
    let r_end = sel.end.row.min(sel.start.row + 500);
    let c_end = sel.end.col.min(sel.start.col + 100);
    for r in sel.start.row..=r_end {
        for c in sel.start.col..=c_end {
            if coords.len() >= max_cells {
                break;
            }
            coords.push((r, c));
        }
    }
    let (before, after) = make_style_patch(s.wb.active_mut(), &coords, |cs| f(cs));
    s.wb.dirty = true;
    s.history.push(UndoEntry::Cells {
        sheet_idx: si,
        before,
        after,
        label: "Format".into(),
    });
}

fn perform_undo(state: &SharedState) {
    let mut s = state.borrow_mut();
    let s_ref = &mut *s;
    if let Some(si) = s_ref.history.undo(&mut s_ref.wb.sheets) {
        s_ref.wb.active_sheet = si.min(s_ref.wb.sheets.len() - 1);
        let ds = s_ref.wb.date_system;
        crate::formula::recalculate_workbook(&mut s_ref.wb);
        filter::recompute_visible_rows(s_ref.wb.active_mut(), ds);
        s_ref.wb.dirty = true;
        s_ref.refresh_view_rows();
        s_ref.refresh_search();
    }
}

fn perform_redo(state: &SharedState) {
    let mut s = state.borrow_mut();
    let s_ref = &mut *s;
    if let Some(si) = s_ref.history.redo(&mut s_ref.wb.sheets) {
        s_ref.wb.active_sheet = si.min(s_ref.wb.sheets.len() - 1);
        let ds = s_ref.wb.date_system;
        crate::formula::recalculate_workbook(&mut s_ref.wb);
        filter::recompute_visible_rows(s_ref.wb.active_mut(), ds);
        s_ref.wb.dirty = true;
        s_ref.refresh_view_rows();
        s_ref.refresh_search();
    }
}

fn load_path_into_state(state: &SharedState, path: &Path) {
    match io::load_workbook(path) {
        Ok(wb) => {
            recent::record_recent_file(path);
            let (banners, qf_entry, find_entry) = {
                let mut s = state.borrow_mut();
                let banners = (s.widgets.banner_box.clone(), s.widgets.banner_label.clone());
                s.sheet_views = vec![ViewState::default(); wb.sheets.len().max(1)];
                s.view = ViewState::default();
                s.wb = wb;
                s.history.clear();
                s.editing = None;
                s.search_results.clear();
                s.search_cursor = None;
                s.search_opts.query.clear();
                s.refresh_view_rows();
                s.syncing_ui = true;
                (banners, s.widgets.quick_filter_entry.clone(), s.widgets.find_entry.clone())
            };
            if let Some(e) = qf_entry {
                e.set_text("");
            }
            if let Some(e) = find_entry {
                e.set_text("");
            }
            state.borrow_mut().syncing_ui = false;
            if let (Some(bb), Some(_)) = banners {
                bb.set_visible(false);
            }
        }
        Err(e) => {
            let s = state.borrow();
            if let (Some(bb), Some(bl)) = (&s.widgets.banner_box, &s.widgets.banner_label) {
                show_error_banner(bb, bl, &e.to_string());
            }
        }
    }
}

fn new_file_flow(state: SharedState, on_sync: Rc<dyn Fn()>) {
    let do_new = {
        let st = state.clone(); let cb = on_sync.clone();
        Rc::new(move || {
            let mut s = st.borrow_mut();
            s.wb = Workbook::new_blank();
            s.history.clear();
            s.view = ViewState::default();
            s.sheet_views = vec![ViewState::default()];
            s.search_results.clear();
            s.search_opts.query.clear();
            s.refresh_view_rows();
            drop(s);
            cb();
        })
    };
    let (dirty, ov_opt, title) = {
        let s = state.borrow();
        (s.wb.dirty, s.widgets.root_overlay.clone(), s.wb.title.clone())
    };
    if dirty && let Some(ov) = ov_opt {
        let st_s = state.clone(); let cb_s = on_sync.clone(); let dn = do_new.clone();
        confirm_discard_changes(&ov, &title, Rc::new(move || {
            save_file_then(st_s.clone(), cb_s.clone(), Some(dn.clone()));
        }), do_new);
    } else {
        do_new();
    }
}

fn open_file_flow(state: SharedState, on_sync: Rc<dyn Fn()>) {
    let Some(win) = state.borrow().widgets.window.clone() else {
        return;
    };
    let do_open = {
        let st = state.clone(); let cb = on_sync.clone(); let w = win.clone();
        Rc::new(move || {
            let st2 = st.clone(); let cb2 = cb.clone();
            show_open_dialog(&w, move |path| {
                load_path_into_state(&st2, &path);
                cb2();
            });
        })
    };
    let (dirty, ov_opt, title) = {
        let s = state.borrow();
        (s.wb.dirty, s.widgets.root_overlay.clone(), s.wb.title.clone())
    };
    if dirty && let Some(ov) = ov_opt {
        let st_s = state.clone(); let cb_s = on_sync.clone(); let dop = do_open.clone();
        confirm_discard_changes(&ov, &title, Rc::new(move || {
            save_file_then(st_s.clone(), cb_s.clone(), Some(dop.clone()));
        }), do_open);
    } else {
        do_open();
    }
}

fn save_file(state: SharedState, on_sync: Rc<dyn Fn()>) {
    save_file_then(state, on_sync, None);
}

fn save_file_then(state: SharedState, on_sync: Rc<dyn Fn()>, on_saved: Option<Rc<dyn Fn()>>) {
    let existing = state.borrow().wb.path.clone();
    match existing {
        Some(path) if io::FileFormat::from_path(&path) != Some(io::FileFormat::Xls) => {
            if save_to_path(&state, &path, false) {
                on_sync();
                if let Some(cb) = on_saved {
                    cb();
                }
            } else {
                on_sync();
            }
        }
        _ => save_file_as_then(state, on_sync, on_saved),
    }
}

fn save_file_as(state: SharedState, on_sync: Rc<dyn Fn()>) {
    save_file_as_then(state, on_sync, None);
}

fn save_file_as_then(state: SharedState, on_sync: Rc<dyn Fn()>, on_saved: Option<Rc<dyn Fn()>>) {
    let Some(win) = state.borrow().widgets.window.clone() else {
        return;
    };
    let suggested = {
        let s = state.borrow();
        let base = s.wb.title.replace('/', "_");
        if base.contains('.') { base } else { format!("{base}.xlsx") }
    };
    show_save_dialog(&win, "Save spreadsheet as", &suggested, move |path| {
        let ok = save_to_path(&state, &path, false);
        on_sync();
        if ok && let Some(ref cb) = on_saved {
            cb();
        }
    });
}

fn export_filtered_as(state: SharedState, on_sync: Rc<dyn Fn()>) {
    let Some(win) = state.borrow().widgets.window.clone() else {
        return;
    };
    let suggested = format!("{}_filtered.csv", state.borrow().wb.title.replace('/', "_"));
    show_save_dialog(&win, "Export visible/filtered rows", &suggested, move |path| {
        save_to_path(&state, &path, true);
        on_sync();
    });
}

fn save_to_path(state: &SharedState, path: &Path, visible_only: bool) -> bool {
    let res = {
        let s = state.borrow();
        io::save_workbook(&s.wb, path, visible_only)
    };
    match res {
        Ok(()) => {
            if !visible_only {
                let mut s = state.borrow_mut();
                s.wb.path = Some(path.to_path_buf());
                if let Some(stem) = path.file_stem().and_then(|x| x.to_str()) {
                    s.wb.title = stem.to_string();
                }
                s.wb.dirty = false;
                if let Some(bb) = &s.widgets.banner_box {
                    bb.set_visible(false);
                }
                recent::record_recent_file(path);
            }
            true
        }
        Err(e) => {
            let s = state.borrow();
            if let (Some(bb), Some(bl)) = (&s.widgets.banner_box, &s.widgets.banner_label) {
                show_error_banner(bb, bl, &e.to_string());
            }
            false
        }
    }
}
