use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::filter::{
    ColumnFilter, ColumnKind, ConditionOp, FilterCondition, ValueCount, ValueSortOrder,
    collect_column_colors, collect_column_values, detect_column_kind, sort_value_counts,
};
use crate::model::address::col_to_letters;
use crate::model::history::{History, UndoEntry};
use crate::model::ops::SortOrder;
use crate::model::Rgb;
use crate::ui::state::SharedState;

const MAX_RENDERED_VALUES: usize = 300;

/// Open the Google Sheets+ column filter popover anchored right below header cell `(bx, by, bw, bh)`.
pub fn show_column_filter_popover(
    state: SharedState,
    col: usize,
    anchor_x: f64,
    anchor_y: f64,
    anchor_w: f64,
    anchor_h: f64,
    on_changed: Rc<dyn Fn()>,
) {
    let (canvas, col_title, kind, values, colors, existing_cond, existing_colors, date_sys) = {
        let st = state.borrow();
        let Some(canvas) = st.widgets.canvas.clone() else {
            return;
        };
        let sheet = st.wb.active();
        let hdr_row = sheet.filter.as_ref().map(|f| f.header_row).unwrap_or(0);
        let hdr_text = sheet.display_text(hdr_row, col, st.wb.date_system);
        let title = if hdr_text.trim().is_empty() {
            format!("Column {}", col_to_letters(col))
        } else {
            format!("{} ({})", hdr_text.trim(), col_to_letters(col))
        };
        let kind = detect_column_kind(sheet, col, st.wb.date_system);
        let vals = collect_column_values(sheet, col, st.wb.date_system);
        let colors = collect_column_colors(sheet, col);
        let cf = sheet.filter.as_ref().and_then(|f| f.columns.get(&col));
        let cond = cf.and_then(|c| c.condition.clone());
        let sel_colors = cf.and_then(|c| c.selected_colors.clone());
        (canvas, title, kind, vals, colors, cond, sel_colors, st.wb.date_system)
    };

    let popover = gtk::Popover::new();
    popover.set_parent(&canvas);
    popover.set_position(gtk::PositionType::Bottom);
    popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(
        anchor_x.round() as i32,
        anchor_y.round() as i32,
        anchor_w.round().max(1.0) as i32,
        anchor_h.round().max(1.0) as i32,
    )));
    popover.set_has_arrow(true);
    popover.set_autohide(true);

    let pop_cleanup = popover.clone();
    popover.connect_closed(move |_| {
        let p = pop_cleanup.clone();
        gtk::glib::idle_add_local_once(move || {
            p.unparent();
        });
    });

    let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
    root.add_css_class("filter-popover-box");

    // Title + detected type pill
    let title_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let title_lbl = gtk::Label::new(Some(&col_title));
    title_lbl.set_halign(gtk::Align::Start);
    title_lbl.set_hexpand(true);
    title_lbl.add_css_class("filter-section-label");
    title_lbl.set_ellipsize(pango::EllipsizeMode::End);
    title_lbl.set_max_width_chars(24);
    let type_badge = gtk::Label::new(Some(match kind {
        ColumnKind::Numeric => "123",
        ColumnKind::Date => "DATE",
        ColumnKind::Text => "ABC",
    }));
    type_badge.add_css_class("format-badge");
    title_row.append(&title_lbl);
    title_row.append(&type_badge);
    root.append(&title_row);

    // Smart type-aware Sort buttons!
    let (asc_lbl, desc_lbl) = kind.sort_labels();
    let sort_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let sort_asc_btn = gtk::Button::with_label(asc_lbl);
    sort_asc_btn.set_hexpand(true);
    let sort_desc_btn = gtk::Button::with_label(desc_lbl);
    sort_desc_btn.set_hexpand(true);
    sort_row.append(&sort_asc_btn);
    sort_row.append(&sort_desc_btn);
    root.append(&sort_row);

    {
        let st = state.clone();
        let pop = popover.clone();
        let cb = on_changed.clone();
        sort_asc_btn.connect_clicked(move |_| {
            perform_sort(&st, col, SortOrder::Ascending);
            cb();
            pop.popdown();
        });
    }
    {
        let st = state.clone();
        let pop = popover.clone();
        let cb = on_changed.clone();
        sort_desc_btn.connect_clicked(move |_| {
            perform_sort(&st, col, SortOrder::Descending);
            cb();
            pop.popdown();
        });
    }

    // One-click smart filter preset chips!
    let presets_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let add_preset = |label: &str, cond: FilterCondition| {
        let b = gtk::Button::with_label(label);
        b.add_css_class("preset-chip");
        let st = state.clone();
        let pop = popover.clone();
        let cb = on_changed.clone();
        b.connect_clicked(move |_| {
            {
                let mut s = st.borrow_mut();
                if let Some(f) = &mut s.wb.active_mut().filter {
                    f.set_column_filter(
                        col,
                        ColumnFilter {
                            selected_values: None,
                            condition: Some(cond.clone()),
                            selected_colors: None,
                        },
                    );
                }
                crate::filter::recompute_visible_rows(s.wb.active_mut(), date_sys);
                s.refresh_view_rows();
                s.refresh_search();
            }
            cb();
            pop.popdown();
        });
        presets_row.append(&b);
    };
    if kind == ColumnKind::Numeric {
        add_preset("Top 10", FilterCondition { op: ConditionOp::TopN, value1: "10".into(), value2: String::new(), case_sensitive: false });
        add_preset("Bottom 10", FilterCondition { op: ConditionOp::BottomN, value1: "10".into(), value2: String::new(), case_sensitive: false });
        add_preset("Above avg", FilterCondition { op: ConditionOp::AboveAverage, value1: String::new(), value2: String::new(), case_sensitive: false });
    } else {
        add_preset("Duplicates", FilterCondition { op: ConditionOp::IsDuplicate, value1: String::new(), value2: String::new(), case_sensitive: false });
        add_preset("Unique", FilterCondition { op: ConditionOp::IsUnique, value1: String::new(), value2: String::new(), case_sensitive: false });
        add_preset("Non-empty", FilterCondition { op: ConditionOp::IsNotEmpty, value1: String::new(), value2: String::new(), case_sensitive: false });
    }
    root.append(&presets_row);

    // ---- Optional Filter by fill color ----
    let selected_colors_state: Rc<RefCell<Option<HashSet<Option<Rgb>>>>> =
        Rc::new(RefCell::new(existing_colors));
    if !colors.is_empty() {
        let color_exp = gtk::Expander::new(Some("Filter by color"));
        color_exp.set_expanded(selected_colors_state.borrow().is_some());
        let cbox = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        cbox.set_margin_top(4);
        cbox.set_margin_bottom(2);

        let all_color_keys: Vec<Option<Rgb>> = colors.iter().map(|&(c, _)| c).collect();
        let checked_colors: Rc<RefCell<HashSet<Option<Rgb>>>> = Rc::new(RefCell::new(
            selected_colors_state
                .borrow()
                .clone()
                .unwrap_or_else(|| all_color_keys.iter().copied().collect()),
        ));

        for (color_opt, cnt) in &colors {
            let btn = gtk::ToggleButton::new();
            btn.set_active(checked_colors.borrow().contains(color_opt));
            let inner = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            let sw = gtk::DrawingArea::new();
            sw.set_content_width(14);
            sw.set_content_height(14);
            let co = *color_opt;
            sw.set_draw_func(move |_, cr, w, h| {
                if let Some(rgb) = co {
                    let (r, g, b) = rgb.f64_tuple();
                    cr.set_source_rgb(r, g, b);
                } else {
                    cr.set_source_rgb(1.0, 1.0, 1.0);
                }
                cr.rectangle(0.5, 0.5, w as f64 - 1.0, h as f64 - 1.0);
                let _ = cr.fill_preserve();
                cr.set_source_rgb(0.65, 0.67, 0.70);
                cr.set_line_width(1.0);
                let _ = cr.stroke();
            });
            inner.append(&sw);
            inner.append(&gtk::Label::new(Some(&format!("{cnt}"))));
            btn.set_child(Some(&inner));
            btn.add_css_class("preset-chip");
            btn.set_tooltip_text(Some(if color_opt.is_some() {
                "Include cells with this fill color"
            } else {
                "Include cells with no fill color"
            }));

            let cc = checked_colors.clone();
            let scs = selected_colors_state.clone();
            let total_c = all_color_keys.len();
            let key = *color_opt;
            btn.connect_toggled(move |b| {
                let mut set = cc.borrow_mut();
                if b.is_active() {
                    set.insert(key);
                } else {
                    set.remove(&key);
                }
                *scs.borrow_mut() = if set.len() == total_c {
                    None
                } else {
                    Some(set.clone())
                };
            });
            cbox.append(&btn);
        }
        color_exp.set_child(Some(&cbox));
        root.append(&color_exp);
    }

    root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    // ---- Filter by condition (21 operators!) ----
    let cond_expander = gtk::Expander::new(Some("Filter by condition"));
    cond_expander.set_expanded(existing_cond.is_some());
    let cond_box = gtk::Box::new(gtk::Orientation::Vertical, 5);
    cond_box.set_margin_top(4);

    let mut op_labels: Vec<&'static str> = vec!["None"];
    for op in ConditionOp::ALL {
        op_labels.push(op.label());
    }
    let op_dropdown = gtk::DropDown::from_strings(&op_labels);
    if let Some(ref c) = existing_cond
        && let Some(pos) = ConditionOp::ALL.iter().position(|o| o == &c.op)
    {
        op_dropdown.set_selected((pos + 1) as u32);
    }
    cond_box.append(&op_dropdown);

    let val1_entry = gtk::Entry::new();
    val1_entry.set_placeholder_text(Some(match kind {
        ColumnKind::Date => "e.g. 2026-06-01",
        ColumnKind::Numeric => "e.g. 100 or 10",
        ColumnKind::Text => "Value...",
    }));
    let val2_entry = gtk::Entry::new();
    val2_entry.set_placeholder_text(Some("And value..."));
    let cond_case_chk = gtk::CheckButton::with_label("Case sensitive");
    if let Some(ref c) = existing_cond {
        val1_entry.set_text(&c.value1);
        val2_entry.set_text(&c.value2);
        cond_case_chk.set_active(c.case_sensitive);
    }

    let update_cond_visibility = {
        let v1 = val1_entry.clone();
        let v2 = val2_entry.clone();
        let cs = cond_case_chk.clone();
        let dd = op_dropdown.clone();
        move || {
            let sel = dd.selected() as usize;
            if sel == 0 {
                v1.set_visible(false);
                v2.set_visible(false);
                cs.set_visible(false);
            } else {
                let op = &ConditionOp::ALL[sel - 1];
                let argc = op.arg_count();
                v1.set_visible(argc >= 1);
                v2.set_visible(argc >= 2);
                cs.set_visible(op.supports_case_sensitive());
                if matches!(op, ConditionOp::TopN | ConditionOp::BottomN) && v1.text().is_empty() {
                    v1.set_text("10");
                }
            }
        }
    };
    update_cond_visibility();
    {
        let u = update_cond_visibility.clone();
        op_dropdown.connect_selected_notify(move |_| u());
    }

    cond_box.append(&val1_entry);
    cond_box.append(&val2_entry);
    cond_box.append(&cond_case_chk);
    cond_expander.set_child(Some(&cond_box));
    root.append(&cond_expander);

    root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    // ---- Filter by values ----
    let val_hdr = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let val_lbl = gtk::Label::new(Some("Filter by values"));
    val_lbl.add_css_class("filter-section-label");
    val_lbl.set_hexpand(true);
    val_lbl.set_halign(gtk::Align::Start);

    let sel_all_btn = gtk::Button::with_label("All");
    sel_all_btn.add_css_class("filter-link-btn");
    let inv_btn = gtk::Button::with_label("Invert");
    inv_btn.add_css_class("filter-link-btn");
    let clear_btn = gtk::Button::with_label("Clear");
    clear_btn.add_css_class("filter-link-btn");

    // Value list sort switcher: A→Z / Z→A / Freq ↓
    let vsort_btn = gtk::Button::with_label("A→Z");
    vsort_btn.add_css_class("preset-chip");
    vsort_btn.set_tooltip_text(Some("Cycle value list sort (Asc / Desc / Most frequent)"));

    val_hdr.append(&val_lbl);
    val_hdr.append(&vsort_btn);
    val_hdr.append(&sel_all_btn);
    val_hdr.append(&inv_btn);
    val_hdr.append(&clear_btn);
    root.append(&val_hdr);

    let search_entry = gtk::SearchEntry::new();
    search_entry.set_placeholder_text(Some("Search values..."));
    root.append(&search_entry);

    let count_info_lbl = gtk::Label::new(None);
    count_info_lbl.set_halign(gtk::Align::Start);
    count_info_lbl.add_css_class("muted-label");
    root.append(&count_info_lbl);

    let scroll = gtk::ScrolledWindow::new();
    scroll.set_min_content_height(190);
    scroll.set_max_content_height(250);
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.add_css_class("filter-values-scroll");

    let list_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    list_box.set_margin_start(6);
    list_box.set_margin_end(6);
    list_box.set_margin_top(4);
    list_box.set_margin_bottom(4);
    scroll.set_child(Some(&list_box));
    root.append(&scroll);

    let all_values: Rc<RefCell<Vec<ValueCount>>> = Rc::new(RefCell::new(values));
    let val_sort_mode: Rc<Cell<ValueSortOrder>> = Rc::new(Cell::new(ValueSortOrder::NaturalAsc));
    let checked_set: Rc<RefCell<HashSet<String>>> = Rc::new(RefCell::new(
        all_values
            .borrow()
            .iter()
            .filter(|v| v.selected)
            .map(|v| v.key.clone())
            .collect(),
    ));
    let suppress_toggles = Rc::new(RefCell::new(false));

    let rebuild_list: Rc<dyn Fn()> = {
        let lb = list_box.clone();
        let se = search_entry.clone();
        let vals = all_values.clone();
        let checked = checked_set.clone();
        let info = count_info_lbl.clone();
        let sup = suppress_toggles.clone();
        Rc::new(move || {
            while let Some(child) = lb.first_child() {
                lb.remove(&child);
            }
            let vals_ref = vals.borrow();
            let needle = se.text().to_string().to_lowercase();
            let matching: Vec<&ValueCount> = vals_ref
                .iter()
                .filter(|v| needle.is_empty() || v.display.to_lowercase().contains(&needle))
                .collect();
            let selected_total = checked.borrow().len();
            let matched_rows: usize = vals_ref
                .iter()
                .filter(|v| checked.borrow().contains(&v.key))
                .map(|v| v.count)
                .sum();
            let total_rows: usize = vals_ref.iter().map(|v| v.count).sum();

            if matching.len() > MAX_RENDERED_VALUES {
                info.set_text(&format!(
                    "Showing {MAX_RENDERED_VALUES}/{} values • {matched_rows}/{total_rows} rows",
                    matching.len(),
                ));
            } else {
                info.set_text(&format!(
                    "{} values ({} sel.) • {matched_rows}/{total_rows} rows",
                    matching.len(),
                    selected_total,
                ));
            }

            if matching.is_empty() {
                let empty_lbl = gtk::Label::new(Some("No matching values"));
                empty_lbl.add_css_class("muted-label");
                empty_lbl.set_margin_top(12);
                empty_lbl.set_margin_bottom(12);
                lb.append(&empty_lbl);
                return;
            }

            *sup.borrow_mut() = true;
            let checked_ref = checked.borrow();
            for item in matching.into_iter().take(MAX_RENDERED_VALUES) {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                let chk = gtk::CheckButton::new();
                chk.set_active(checked_ref.contains(&item.key));

                let name_lbl = gtk::Label::new(Some(&item.display));
                name_lbl.set_halign(gtk::Align::Start);
                name_lbl.set_hexpand(true);
                name_lbl.set_ellipsize(pango::EllipsizeMode::End);
                name_lbl.set_max_width_chars(24);
                if item.is_blank {
                    name_lbl.add_css_class("muted-label");
                }
                chk.set_child(Some(&name_lbl));
                chk.set_hexpand(true);

                let cnt_lbl = gtk::Label::new(Some(&format!("({})", item.count)));
                cnt_lbl.add_css_class("filter-value-count");

                let key_owned = item.key.clone();
                let chk_set = checked.clone();
                let sup_inner = sup.clone();
                let info_inner = count_info_lbl.clone();
                let vals_inner = vals.clone();
                chk.connect_toggled(move |b| {
                    if *sup_inner.borrow() {
                        return;
                    }
                    let mut set = chk_set.borrow_mut();
                    if b.is_active() {
                        set.insert(key_owned.clone());
                    } else {
                        set.remove(&key_owned);
                    }
                    let vr = vals_inner.borrow();
                    let mrows: usize = vr.iter().filter(|v| set.contains(&v.key)).map(|v| v.count).sum();
                    let trows: usize = vr.iter().map(|v| v.count).sum();
                    info_inner.set_text(&format!("{} values ({} sel.) • {mrows}/{trows} rows", vr.len(), set.len()));
                });

                row.append(&chk);
                row.append(&cnt_lbl);
                lb.append(&row);
            }
            *sup.borrow_mut() = false;
        })
    };

    rebuild_list();

    {
        let rb = rebuild_list.clone();
        search_entry.connect_search_changed(move |_| rb());
    }
    {
        let vals = all_values.clone();
        let mode = val_sort_mode.clone();
        let rb = rebuild_list.clone();
        vsort_btn.connect_clicked(move |b| {
            let next = match mode.get() {
                ValueSortOrder::NaturalAsc => ValueSortOrder::NaturalDesc,
                ValueSortOrder::NaturalDesc => ValueSortOrder::CountDesc,
                ValueSortOrder::CountDesc => ValueSortOrder::NaturalAsc,
            };
            mode.set(next);
            b.set_label(match next {
                ValueSortOrder::NaturalAsc => "A→Z",
                ValueSortOrder::NaturalDesc => "Z→A",
                ValueSortOrder::CountDesc => "Freq ↓",
            });
            sort_value_counts(&mut vals.borrow_mut(), next);
            rb();
        });
    }
    {
        let se = search_entry.clone();
        let vals = all_values.clone();
        let checked = checked_set.clone();
        let rb = rebuild_list.clone();
        sel_all_btn.connect_clicked(move |_| {
            let needle = se.text().to_string().to_lowercase();
            let mut set = checked.borrow_mut();
            for v in vals.borrow().iter() {
                if needle.is_empty() || v.display.to_lowercase().contains(&needle) {
                    set.insert(v.key.clone());
                }
            }
            drop(set);
            rb();
        });
    }
    {
        let se = search_entry.clone();
        let vals = all_values.clone();
        let checked = checked_set.clone();
        let rb = rebuild_list.clone();
        inv_btn.connect_clicked(move |_| {
            let needle = se.text().to_string().to_lowercase();
            let mut set = checked.borrow_mut();
            for v in vals.borrow().iter() {
                if needle.is_empty() || v.display.to_lowercase().contains(&needle) {
                    if set.contains(&v.key) {
                        set.remove(&v.key);
                    } else {
                        set.insert(v.key.clone());
                    }
                }
            }
            drop(set);
            rb();
        });
    }
    {
        let se = search_entry.clone();
        let vals = all_values.clone();
        let checked = checked_set.clone();
        let rb = rebuild_list.clone();
        clear_btn.connect_clicked(move |_| {
            let needle = se.text().to_string().to_lowercase();
            if needle.is_empty() {
                checked.borrow_mut().clear();
            } else {
                let mut set = checked.borrow_mut();
                for v in vals.borrow().iter() {
                    if v.display.to_lowercase().contains(&needle) {
                        set.remove(&v.key);
                    }
                }
            }
            rb();
        });
    }

    // Footer buttons
    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    footer.set_margin_top(4);
    let clear_col_btn = gtk::Button::with_label("Clear filter");
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    let cancel_btn = gtk::Button::with_label("Cancel");
    let ok_btn = gtk::Button::with_label("OK");
    ok_btn.add_css_class("primary-btn");
    footer.append(&clear_col_btn);
    footer.append(&spacer);
    footer.append(&cancel_btn);
    footer.append(&ok_btn);
    root.append(&footer);

    {
        let st = state.clone();
        let pop = popover.clone();
        let cb = on_changed.clone();
        clear_col_btn.connect_clicked(move |_| {
            {
                let mut s = st.borrow_mut();
                if let Some(f) = &mut s.wb.active_mut().filter {
                    f.clear_column(col);
                }
                let ds = s.wb.date_system;
                crate::filter::recompute_visible_rows(s.wb.active_mut(), ds);
                s.refresh_view_rows();
                s.refresh_search();
            }
            cb();
            pop.popdown();
        });
    }
    {
        let pop = popover.clone();
        cancel_btn.connect_clicked(move |_| pop.popdown());
    }
    {
        let st = state.clone();
        let pop = popover.clone();
        let cb = on_changed.clone();
        let vals = all_values.clone();
        let checked = checked_set.clone();
        let scs = selected_colors_state.clone();
        let dd = op_dropdown.clone();
        let v1 = val1_entry.clone();
        let v2 = val2_entry.clone();
        let cs = cond_case_chk.clone();
        ok_btn.connect_clicked(move |_| {
            let set = checked.borrow().clone();
            let all_selected = set.len() == vals.borrow().len();
            let selected_values = if all_selected { None } else { Some(set) };
            let selected_colors = scs.borrow().clone();
            let cond_idx = dd.selected() as usize;
            let condition = if cond_idx == 0 {
                None
            } else {
                Some(FilterCondition {
                    op: ConditionOp::ALL[cond_idx - 1].clone(),
                    value1: v1.text().to_string(),
                    value2: v2.text().to_string(),
                    case_sensitive: cs.is_active(),
                })
            };
            {
                let mut s = st.borrow_mut();
                if let Some(f) = &mut s.wb.active_mut().filter {
                    f.set_column_filter(
                        col,
                        ColumnFilter {
                            selected_values,
                            condition,
                            selected_colors,
                        },
                    );
                }
                crate::filter::recompute_visible_rows(s.wb.active_mut(), date_sys);
                s.refresh_view_rows();
                s.refresh_search();
            }
            cb();
            pop.popdown();
        });
    }

    popover.set_child(Some(&root));
    popover.popup();
    search_entry.grab_focus();
}

pub fn perform_sort(state: &SharedState, col: usize, order: SortOrder) {
    let mut s = state.borrow_mut();
    let si = s.wb.active_sheet;
    let ds = s.wb.date_system;
    let can_snap = History::can_snapshot_sheet(s.wb.active());
    let before = if can_snap {
        Some(Box::new(s.wb.active().clone()))
    } else {
        None
    };
    let has_header = s.wb.active().filter.is_some() || s.wb.active().used_bounds().0 > 1;
    crate::model::ops::sort_sheet_by_col(s.wb.active_mut(), col, order, ds, has_header);
    crate::formula::recalculate_workbook(&mut s.wb);
    crate::filter::recompute_visible_rows(s.wb.active_mut(), ds);
    s.wb.dirty = true;
    if let Some(b) = before {
        let after = Box::new(s.wb.active().clone());
        s.history.push(UndoEntry::SheetSnapshot {
            sheet_idx: si,
            before: b,
            after,
            label: if order == SortOrder::Ascending {
                "Sort ascending".into()
            } else {
                "Sort descending".into()
            },
        });
    }
    s.refresh_view_rows();
    s.refresh_search();
}
