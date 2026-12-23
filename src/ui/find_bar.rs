use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::model::address::CellAddr;
use crate::model::history::UndoEntry;
use crate::model::RangeAddr;
use crate::search::{self, MatchKind, RankedMatch, SearchScope};
use crate::ui::icons::{self, IconKind};
use crate::ui::state::SharedState;

const MAX_LISTED_MATCHES: usize = 150;

/// Escape text safely for Pango markup.
fn markup_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// Build Pango markup highlighting `spans` inside `text` in Google Sheets green.
fn highlight_snippet_markup(text: &str, spans: &[(usize, usize)]) -> String {
    let cleaned = text.replace('\n', " ");
    if spans.is_empty() || text.contains('\n') {
        let preview = if cleaned.chars().count() > 110 {
            format!("{}…", cleaned.chars().take(110).collect::<String>())
        } else {
            cleaned
        };
        return markup_escape(&preview);
    }
    let mut out = String::with_capacity(text.len() + spans.len() * 64);
    let mut cursor = 0usize;
    for &(s, e) in spans {
        if s >= cursor && e <= text.len() && s < e {
            if text.is_char_boundary(s) && text.is_char_boundary(e) {
                out.push_str(&markup_escape(&text[cursor..s]));
                out.push_str("<span background=\"#ceead6\" foreground=\"#0d652d\" weight=\"bold\">");
                out.push_str(&markup_escape(&text[s..e]));
                out.push_str("</span>");
                cursor = e;
            }
        }
    }
    out.push_str(&markup_escape(&text[cursor..]));
    out
}

/// Stub kept for overlay layout compatibility (Find is now a centered Google-style modal!).
pub fn build_find_bar(_state: SharedState, _on_update: Rc<dyn Fn()>) -> gtk::Revealer {
    let rev = gtk::Revealer::new();
    rev.set_reveal_child(false);
    rev.set_visible(false);
    rev
}

pub fn update_find_bar_status(_state: &SharedState) {}

/// Open the centered, Spotlight/Google-style **Find Modal** (`Ctrl+F` and `Find` button)!
/// Lists ALL matching cells ranked **Best Match → Worst Match** with highlighted snippets!
pub fn open_find_modal(state: SharedState, on_update: Rc<dyn Fn()>) {
    // Prevent duplicate stacked modals
    let already_open = gtk::Window::list_toplevels().into_iter().any(|w| {
        w.downcast::<gtk::Window>()
            .is_ok_and(|ww| ww.widget_name().as_str() == "gridlet-find-modal" && ww.is_visible())
    });
    if already_open {
        return;
    }

    let parent = state.borrow().widgets.window.clone();
    let win = gtk::Window::builder()
        .title("Find")
        .default_width(680)
        .default_height(520)
        .resizable(true)
        .modal(true)
        .build();
    win.set_widget_name("gridlet-find-modal");
    win.add_css_class("gridlet-find-modal");
    if let Some(p) = &parent {
        win.set_transient_for(Some(p));
    }

    let root = gtk::Box::new(gtk::Orientation::Vertical, 10);
    root.set_margin_top(16);
    root.set_margin_bottom(14);
    root.set_margin_start(18);
    root.set_margin_end(18);

    // Big Spotlight / Google Search bar
    let search_shell = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    search_shell.add_css_class("google-search-bar");
    let glass = icons::make_icon(IconKind::Search, 22);
    glass.set_margin_start(4);
    let entry = gtk::Entry::new();
    entry.add_css_class("google-search-entry");
    entry.set_hexpand(true);
    entry.set_placeholder_text(Some("Search all cells, numbers, values… (best matches first)"));
    {
        let q = state.borrow().search_opts.query.clone();
        entry.set_text(&q);
    }
    let count_pill = gtk::Label::new(Some(""));
    count_pill.add_css_class("search-count-pill");
    count_pill.set_visible(false);
    let clear_q_btn = gtk::Button::with_label("×");
    clear_q_btn.add_css_class("tb-icon-btn");
    clear_q_btn.set_tooltip_text(Some("Clear search"));
    search_shell.append(&glass);
    search_shell.append(&entry);
    search_shell.append(&count_pill);
    search_shell.append(&clear_q_btn);
    root.append(&search_shell);

    // Compact filter/option chips row
    let opts_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let scope_this = gtk::ToggleButton::with_label("This sheet");
    let scope_all = gtk::ToggleButton::with_label("All sheets");
    scope_this.add_css_class("preset-chip");
    scope_all.add_css_class("preset-chip");
    {
        let is_all = state.borrow().search_opts.scope == SearchScope::AllSheets;
        scope_this.set_active(!is_all);
        scope_all.set_active(is_all);
    }
    let case_btn = gtk::ToggleButton::with_label("Aa Case");
    case_btn.add_css_class("preset-chip");
    let whole_btn = gtk::ToggleButton::with_label("Exact cell");
    whole_btn.add_css_class("preset-chip");
    let regex_btn = gtk::ToggleButton::with_label(".* Regex");
    regex_btn.add_css_class("preset-chip");
    let formulas_btn = gtk::ToggleButton::with_label("fx Formulas");
    formulas_btn.add_css_class("preset-chip");
    let hidden_btn = gtk::ToggleButton::with_label("Include hidden");
    hidden_btn.add_css_class("preset-chip");
    let fuzzy_btn = gtk::ToggleButton::with_label("Close matches");
    fuzzy_btn.add_css_class("preset-chip");
    fuzzy_btn.set_active(true);

    {
        let so = &state.borrow().search_opts;
        case_btn.set_active(so.match_case);
        whole_btn.set_active(so.entire_cell);
        regex_btn.set_active(so.use_regex);
        formulas_btn.set_active(so.search_formulas);
        hidden_btn.set_active(so.include_filtered);
    }

    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    let replace_link = gtk::Button::with_label("Find & Replace…");
    replace_link.add_css_class("filter-link-btn");

    opts_row.append(&scope_this);
    opts_row.append(&scope_all);
    opts_row.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    opts_row.append(&case_btn);
    opts_row.append(&whole_btn);
    opts_row.append(&regex_btn);
    opts_row.append(&formulas_btn);
    opts_row.append(&hidden_btn);
    opts_row.append(&fuzzy_btn);
    opts_row.append(&spacer);
    opts_row.append(&replace_link);
    root.append(&opts_row);

    // Status line
    let status_lbl = gtk::Label::new(Some("Start typing to search — results are ranked from best match to weakest."));
    status_lbl.set_halign(gtk::Align::Start);
    status_lbl.add_css_class("muted-label");
    root.append(&status_lbl);

    // Scrollable Best-to-Worst Results List
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_vexpand(true);
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.add_css_class("google-results-scroll");
    let list_box = gtk::ListBox::new();
    list_box.set_selection_mode(gtk::SelectionMode::Single);
    list_box.add_css_class("google-results-list");
    scroll.set_child(Some(&list_box));
    root.append(&scroll);

    // Footer hint
    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let hint = gtk::Label::new(Some("↑ ↓ to browse   •   Enter to jump to cell   •   Esc to close"));
    hint.add_css_class("muted-label");
    hint.set_hexpand(true);
    hint.set_halign(gtk::Align::Start);
    let clear_hl_btn = gtk::Button::with_label("Clear highlights");
    clear_hl_btn.add_css_class("menu-btn");
    let close_btn = gtk::Button::with_label("Close");
    close_btn.add_css_class("menu-btn");
    footer.append(&hint);
    footer.append(&clear_hl_btn);
    footer.append(&close_btn);
    root.append(&footer);

    let ranked_results: Rc<RefCell<Vec<RankedMatch>>> = Rc::new(RefCell::new(Vec::new()));
    let closing = Rc::new(Cell::new(false));
    let scope_sync = Rc::new(Cell::new(false));

    let jump_and_close: Rc<dyn Fn(usize, bool)> = {
        let st = state.clone();
        let rr = ranked_results.clone();
        let cb = on_update.clone();
        let w = win.clone();
        let cl = closing.clone();
        Rc::new(move |idx: usize, should_close: bool| {
            let picked = rr.borrow().get(idx).cloned();
            let Some(rm) = picked else {
                return;
            };
            {
                let mut s = st.borrow_mut();
                let all_items: Vec<_> = rr.borrow().iter().map(|x| x.item.clone()).collect();
                s.search_results = all_items;
                jump_to_match_inner(&mut s, idx);
                let _ = rm;
            }
            if should_close && !cl.replace(true) {
                w.close();
                let cb2 = cb.clone();
                gtk::glib::idle_add_local_once(move || cb2());
            } else {
                cb();
            }
        })
    };

    let run_ranked: Rc<dyn Fn()> = {
        let st = state.clone();
        let ent = entry.clone();
        let sa = scope_all.clone();
        let ca = case_btn.clone();
        let wh = whole_btn.clone();
        let rx = regex_btn.clone();
        let fm = formulas_btn.clone();
        let hd = hidden_btn.clone();
        let fz = fuzzy_btn.clone();
        let lb = list_box.clone();
        let cp = count_pill.clone();
        let sl = status_lbl.clone();
        let rr = ranked_results.clone();
        let cb = on_update.clone();
        Rc::new(move || {
            while let Some(c) = lb.first_child() {
                lb.remove(&c);
            }
            let query = ent.text().to_string();
            let (res, wb_snap_names, hdr_map) = {
                let mut s = st.borrow_mut();
                s.search_opts.query = query.clone();
                s.search_opts.scope = if sa.is_active() {
                    SearchScope::AllSheets
                } else {
                    SearchScope::CurrentSheet
                };
                s.search_opts.match_case = ca.is_active();
                s.search_opts.entire_cell = wh.is_active();
                s.search_opts.use_regex = rx.is_active();
                s.search_opts.search_formulas = fm.is_active();
                s.search_opts.include_filtered = hd.is_active();

                if query.trim().is_empty() {
                    s.search_results.clear();
                    s.search_cursor = None;
                    s.search_error = None;
                    s.view.search_matches.clear();
                    s.view.active_match = None;
                    drop(s);
                    cp.set_visible(false);
                    sl.remove_css_class("error-label");
                    sl.add_css_class("muted-label");
                    sl.set_text("Start typing to search — results are ranked from best match to weakest.");
                    rr.borrow_mut().clear();
                    cb();
                    return;
                }

                let res = search::find_all_ranked(&s.wb, &s.search_opts, fz.is_active());
                let names: Vec<String> = s.wb.sheets.iter().map(|sh| sh.name.clone()).collect();
                let ds = s.wb.date_system;
                let hdrs: Vec<Vec<String>> = s
                    .wb
                    .sheets
                    .iter()
                    .map(|sh| {
                        let hr = sh.filter.as_ref().map(|f| f.header_row).unwrap_or(0);
                        (0..sh.max_col.min(64))
                            .map(|c| sh.display_text(hr, c, ds))
                            .collect()
                    })
                    .collect();
                if let Ok(ref list) = res {
                    s.search_error = None;
                    s.search_results = list.iter().map(|x| x.item.clone()).collect();
                    s.search_cursor = if s.search_results.is_empty() { None } else { Some(0) };
                    s.rebuild_search_highlight_set();
                } else if let Err(ref e) = res {
                    s.search_error = Some(e.clone());
                    s.search_results.clear();
                    s.search_cursor = None;
                    s.view.search_matches.clear();
                    s.view.active_match = None;
                }
                (res, names, hdrs)
            };

            match res {
                Err(e) => {
                    rr.borrow_mut().clear();
                    cp.set_visible(true);
                    cp.set_text("Error");
                    sl.remove_css_class("muted-label");
                    sl.add_css_class("error-label");
                    sl.set_text(&e);
                }
                Ok(list) => {
                    let total = list.len();
                    cp.set_visible(true);
                    cp.set_text(&format!("{total}"));
                    sl.remove_css_class("error-label");
                    sl.add_css_class("muted-label");
                    if total == 0 {
                        sl.set_text(&format!("No matches found for \"{query}\"."));
                        let empty = gtk::Label::new(Some("Try enabling \"Close matches\" or \"All sheets\"."));
                        empty.add_css_class("muted-label");
                        empty.set_margin_top(28);
                        empty.set_margin_bottom(28);
                        lb.append(&empty);
                        rr.borrow_mut().clear();
                        cb();
                        return;
                    }
                    sl.set_text(&format!(
                        "{total} match(es) — sorted best to weakest{}",
                        if total > MAX_LISTED_MATCHES {
                            format!(" (showing top {MAX_LISTED_MATCHES})")
                        } else {
                            String::new()
                        }
                    ));

                    for rm in list.iter().take(MAX_LISTED_MATCHES) {
                        let card = gtk::Box::new(gtk::Orientation::Vertical, 3);
                        card.add_css_class("search-result-card");

                        let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                        let sname = wb_snap_names
                            .get(rm.item.sheet_idx)
                            .map(String::as_str)
                            .unwrap_or("Sheet");
                        let sheet_badge = gtk::Label::new(Some(sname));
                        sheet_badge.add_css_class("sr-sheet-badge");
                        let ref_badge = gtk::Label::new(Some(&CellAddr::new(rm.item.row, rm.item.col).to_a1()));
                        ref_badge.add_css_class("sr-ref-badge");

                        top.append(&sheet_badge);
                        top.append(&ref_badge);

                        if let Some(col_name) = hdr_map
                            .get(rm.item.sheet_idx)
                            .and_then(|v| v.get(rm.item.col))
                            .filter(|n| !n.trim().is_empty() && rm.item.row > 0)
                        {
                            let cl = gtk::Label::new(Some(col_name.trim()));
                            cl.add_css_class("muted-label");
                            cl.set_ellipsize(pango::EllipsizeMode::End);
                            top.append(&cl);
                        }

                        let sp = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                        sp.set_hexpand(true);
                        top.append(&sp);

                        let kind_lbl = gtk::Label::new(Some(rm.kind.label()));
                        kind_lbl.add_css_class(match rm.kind {
                            MatchKind::Exact => "sr-kind-exact",
                            MatchKind::StartsWith | MatchKind::WordMatch => "sr-kind-strong",
                            MatchKind::Formula => "sr-kind-formula",
                            MatchKind::Fuzzy => "sr-kind-fuzzy",
                            _ => "sr-kind-normal",
                        });
                        top.append(&kind_lbl);
                        card.append(&top);

                        let snippet_lbl = gtk::Label::new(None);
                        snippet_lbl.set_halign(gtk::Align::Start);
                        snippet_lbl.set_ellipsize(pango::EllipsizeMode::End);
                        snippet_lbl.add_css_class("sr-snippet");
                        let markup = if rm.kind == MatchKind::Formula {
                            if let Some(f) = &rm.item.formula {
                                format!("{}  <i>({})</i>", markup_escape(&rm.item.display_value), markup_escape(f))
                            } else {
                                highlight_snippet_markup(&rm.item.display_value, &rm.highlight_spans)
                            }
                        } else {
                            highlight_snippet_markup(&rm.item.display_value, &rm.highlight_spans)
                        };
                        snippet_lbl.set_markup(&markup);
                        card.append(&snippet_lbl);

                        lb.append(&card);
                    }
                    *rr.borrow_mut() = list;
                    if let Some(first_row) = lb.row_at_index(0) {
                        lb.select_row(Some(&first_row));
                    }
                }
            }
            cb();
        })
    };

    // Wire live updates
    {
        let r = run_ranked.clone();
        entry.connect_changed(move |_| r());
    }
    {
        let ent = entry.clone();
        clear_q_btn.connect_clicked(move |_| {
            ent.set_text("");
            ent.grab_focus();
        });
    }
    {
        let st_t = scope_this.clone();
        let sa_t = scope_all.clone();
        let ss = scope_sync.clone();
        let r = run_ranked.clone();
        scope_this.connect_toggled(move |b| {
            if ss.get() { return; }
            ss.set(true);
            sa_t.set_active(!b.is_active());
            if !b.is_active() { st_t.set_active(false); }
            ss.set(false);
            r();
        });
    }
    {
        let st_t = scope_this.clone();
        let sa_t = scope_all.clone();
        let ss = scope_sync.clone();
        let r = run_ranked.clone();
        scope_all.connect_toggled(move |b| {
            if ss.get() { return; }
            ss.set(true);
            st_t.set_active(!b.is_active());
            if !b.is_active() { sa_t.set_active(false); }
            ss.set(false);
            r();
        });
    }
    for b in [&case_btn, &whole_btn, &regex_btn, &formulas_btn, &hidden_btn, &fuzzy_btn] {
        let r = run_ranked.clone();
        b.connect_toggled(move |_| r());
    }
    {
        let jc = jump_and_close.clone();
        list_box.connect_row_activated(move |_, row| {
            jc(row.index() as usize, true);
        });
    }
    {
        let st = state.clone();
        let cb = on_update.clone();
        let w = win.clone();
        let cl = closing.clone();
        replace_link.connect_clicked(move |_| {
            if !cl.replace(true) {
                w.close();
            }
            let st2 = st.clone();
            let cb2 = cb.clone();
            gtk::glib::idle_add_local_once(move || {
                show_find_replace_dialog(st2, cb2);
            });
        });
    }
    {
        let st = state.clone();
        let cb = on_update.clone();
        let ent = entry.clone();
        clear_hl_btn.connect_clicked(move |_| {
            {
                let mut s = st.borrow_mut();
                s.search_opts.query.clear();
                s.search_results.clear();
                s.search_cursor = None;
                s.view.search_matches.clear();
                s.view.active_match = None;
            }
            ent.set_text("");
            cb();
        });
    }
    {
        let w = win.clone();
        let cl = closing.clone();
        close_btn.connect_clicked(move |_| {
            if !cl.replace(true) {
                w.close();
            }
        });
    }

    // Keyboard navigation right from the search entry: Up/Down moves list, Enter jumps & closes, Esc closes!
    let key_ctrl = gtk::EventControllerKey::new();
    key_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let lb = list_box.clone();
        let sc = scroll.clone();
        let jc = jump_and_close.clone();
        let w = win.clone();
        let cl = closing.clone();
        let rr = ranked_results.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, mods| {
            match key {
                gtk::gdk::Key::Escape => {
                    if !cl.replace(true) {
                        w.close();
                    }
                    gtk::glib::Propagation::Stop
                }
                gtk::gdk::Key::Down => {
                    let count = rr.borrow().len().min(MAX_LISTED_MATCHES);
                    if count > 0 {
                        let cur = lb.selected_row().map(|r| r.index()).unwrap_or(-1);
                        let next = ((cur + 1) as usize).min(count - 1) as i32;
                        if let Some(row) = lb.row_at_index(next) {
                            lb.select_row(Some(&row));
                            let adj = sc.vadjustment();
                            let approx_y = next as f64 * 52.0;
                            if approx_y + 52.0 > adj.value() + adj.page_size() {
                                adj.set_value((approx_y + 52.0 - adj.page_size()).max(0.0));
                            }
                        }
                    }
                    gtk::glib::Propagation::Stop
                }
                gtk::gdk::Key::Up => {
                    let count = rr.borrow().len().min(MAX_LISTED_MATCHES);
                    if count > 0 {
                        let cur = lb.selected_row().map(|r| r.index()).unwrap_or(0);
                        let prev = (cur - 1).max(0);
                        if let Some(row) = lb.row_at_index(prev) {
                            lb.select_row(Some(&row));
                            let adj = sc.vadjustment();
                            let approx_y = prev as f64 * 52.0;
                            if approx_y < adj.value() {
                                adj.set_value(approx_y.max(0.0));
                            }
                        }
                    }
                    gtk::glib::Propagation::Stop
                }
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                    let idx = lb.selected_row().map(|r| r.index() as usize).unwrap_or(0);
                    let keep_open = mods.contains(gtk::gdk::ModifierType::CONTROL_MASK);
                    if !rr.borrow().is_empty() {
                        jc(idx, !keep_open);
                    }
                    gtk::glib::Propagation::Stop
                }
                _ => gtk::glib::Propagation::Proceed,
            }
        });
    }
    win.add_controller(key_ctrl);

    // Populate initial results if a previous query was active
    run_ranked();

    win.set_child(Some(&root));
    win.present();
    entry.grab_focus();
    entry.select_region(0, -1);
}

pub fn step_match(state: &SharedState, delta: isize) {
    let mut s = state.borrow_mut();
    let len = s.search_results.len();
    if len == 0 {
        return;
    }
    let cur = s.search_cursor.unwrap_or(0) as isize;
    let next = (cur + delta).rem_euclid(len as isize) as usize;
    jump_to_match_inner(&mut s, next);
}

pub fn jump_to_match_inner(s: &mut crate::ui::state::AppState, idx: usize) {
    let Some(m) = s.search_results.get(idx).cloned() else {
        return;
    };
    s.search_cursor = Some(idx);
    if m.sheet_idx != s.wb.active_sheet && m.sheet_idx < s.wb.sheets.len() {
        let cur_si = s.wb.active_sheet;
        if cur_si < s.sheet_views.len() {
            s.sheet_views[cur_si] = s.view.clone();
        }
        s.wb.active_sheet = m.sheet_idx;
        while s.sheet_views.len() < s.wb.sheets.len() {
            s.sheet_views.push(crate::ui::render::ViewState::default());
        }
        s.view = s.sheet_views[m.sheet_idx].clone();
        s.refresh_view_rows();
    }
    s.view.active_row = m.row;
    s.view.active_col = m.col;
    s.view.selection = RangeAddr::single(CellAddr::new(m.row, m.col));
    s.rebuild_search_highlight_set();
    s.ensure_cell_visible(m.row, m.col);
}

/// Full Google Sheets-style Find & Replace dialog (`Ctrl+H`) with clickable results list!
pub fn show_find_replace_dialog(state: SharedState, on_update: Rc<dyn Fn()>) {
    let parent = state.borrow().widgets.window.clone();
    let win = gtk::Window::builder()
        .title("Find and replace")
        .default_width(540)
        .default_height(470)
        .resizable(true)
        .modal(true)
        .build();
    if let Some(p) = &parent {
        win.set_transient_for(Some(p));
    }

    let root = gtk::Box::new(gtk::Orientation::Vertical, 10);
    root.set_margin_top(14);
    root.set_margin_bottom(14);
    root.set_margin_start(16);
    root.set_margin_end(16);

    let grid = gtk::Grid::new();
    grid.set_row_spacing(8);
    grid.set_column_spacing(10);

    let find_lbl = gtk::Label::new(Some("Find"));
    find_lbl.set_halign(gtk::Align::End);
    let find_entry = gtk::Entry::new();
    find_entry.set_hexpand(true);
    find_entry.set_text(&state.borrow().search_opts.query);

    let repl_lbl = gtk::Label::new(Some("Replace with"));
    repl_lbl.set_halign(gtk::Align::End);
    let repl_entry = gtk::Entry::new();
    repl_entry.set_hexpand(true);

    let scope_lbl = gtk::Label::new(Some("Search"));
    scope_lbl.set_halign(gtk::Align::End);
    let scope_dd = gtk::DropDown::from_strings(&["This sheet", "All sheets", "Selected range"]);
    {
        let cur_scope = state.borrow().search_opts.scope;
        scope_dd.set_selected(match cur_scope {
            SearchScope::CurrentSheet => 0,
            SearchScope::AllSheets => 1,
            SearchScope::Selection(_) => 2,
        });
    }

    grid.attach(&find_lbl, 0, 0, 1, 1);
    grid.attach(&find_entry, 1, 0, 1, 1);
    grid.attach(&repl_lbl, 0, 1, 1, 1);
    grid.attach(&repl_entry, 1, 1, 1, 1);
    grid.attach(&scope_lbl, 0, 2, 1, 1);
    grid.attach(&scope_dd, 1, 2, 1, 1);
    root.append(&grid);

    let opts_grid = gtk::Grid::new();
    opts_grid.set_row_spacing(4);
    opts_grid.set_column_spacing(16);
    let chk_case = gtk::CheckButton::with_label("Match case");
    let chk_whole = gtk::CheckButton::with_label("Match entire cell contents");
    let chk_regex = gtk::CheckButton::with_label("Search using regular expressions");
    let chk_formulas = gtk::CheckButton::with_label("Also search within formulas");
    let chk_hidden = gtk::CheckButton::with_label("Include filtered-out / hidden rows");
    {
        let so = &state.borrow().search_opts;
        chk_case.set_active(so.match_case);
        chk_whole.set_active(so.entire_cell);
        chk_regex.set_active(so.use_regex);
        chk_formulas.set_active(so.search_formulas);
        chk_hidden.set_active(so.include_filtered);
    }
    opts_grid.attach(&chk_case, 0, 0, 1, 1);
    opts_grid.attach(&chk_whole, 1, 0, 1, 1);
    opts_grid.attach(&chk_regex, 0, 1, 1, 1);
    opts_grid.attach(&chk_formulas, 1, 1, 1, 1);
    opts_grid.attach(&chk_hidden, 0, 2, 2, 1);
    root.append(&opts_grid);

    let status_lbl = gtk::Label::new(Some("Enter text to search."));
    status_lbl.set_halign(gtk::Align::Start);
    status_lbl.add_css_class("muted-label");
    root.append(&status_lbl);

    let res_hdr = gtk::Label::new(Some("Matches (click to jump):"));
    res_hdr.set_halign(gtk::Align::Start);
    res_hdr.add_css_class("filter-section-label");
    root.append(&res_hdr);

    let scroll = gtk::ScrolledWindow::new();
    scroll.set_vexpand(true);
    scroll.set_min_content_height(150);
    scroll.add_css_class("filter-values-scroll");
    let list_box = gtk::ListBox::new();
    list_box.set_selection_mode(gtk::SelectionMode::Single);
    scroll.set_child(Some(&list_box));
    root.append(&scroll);

    let btn_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let find_btn = gtk::Button::with_label("Find");
    let next_btn = gtk::Button::with_label("Next");
    let repl_btn = gtk::Button::with_label("Replace");
    let repl_all_btn = gtk::Button::with_label("Replace all");
    repl_all_btn.add_css_class("blue-btn");
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    let done_btn = gtk::Button::with_label("Done");
    btn_row.append(&find_btn);
    btn_row.append(&next_btn);
    btn_row.append(&repl_btn);
    btn_row.append(&repl_all_btn);
    btn_row.append(&spacer);
    btn_row.append(&done_btn);
    root.append(&btn_row);

    let sync_opts = {
        let st = state.clone();
        let fe = find_entry.clone();
        let sd = scope_dd.clone();
        let cc = chk_case.clone();
        let cw = chk_whole.clone();
        let cr = chk_regex.clone();
        let cf = chk_formulas.clone();
        let ch = chk_hidden.clone();
        Rc::new(move || {
            let mut s = st.borrow_mut();
            let sel = s.view.selection;
            s.search_opts.query = fe.text().to_string();
            s.search_opts.match_case = cc.is_active();
            s.search_opts.entire_cell = cw.is_active();
            s.search_opts.use_regex = cr.is_active();
            s.search_opts.search_formulas = cf.is_active();
            s.search_opts.include_filtered = ch.is_active();
            s.search_opts.scope = match sd.selected() {
                1 => SearchScope::AllSheets,
                2 => SearchScope::Selection(sel),
                _ => SearchScope::CurrentSheet,
            };
        })
    };

    let populate_results = {
        let st = state.clone();
        let lb = list_box.clone();
        let sl = status_lbl.clone();
        Rc::new(move || {
            while let Some(child) = lb.first_child() {
                lb.remove(&child);
            }
            let s = st.borrow();
            if let Some(err) = &s.search_error {
                sl.set_text(err);
                sl.remove_css_class("muted-label");
                sl.add_css_class("error-label");
                return;
            }
            sl.remove_css_class("error-label");
            sl.add_css_class("muted-label");
            if s.search_opts.query.is_empty() {
                sl.set_text("Enter text to search.");
                return;
            }
            if s.search_results.is_empty() {
                sl.set_text("No matches found.");
                return;
            }
            let total = s.search_results.len();
            let cur = s.search_cursor.unwrap_or(0) + 1;
            sl.set_text(&format!(
                "Showing match {cur} of {total}{}",
                if total > 200 { " (listing first 200)" } else { "" }
            ));
            for m in s.search_results.iter().take(200) {
                let sname = s
                    .wb
                    .sheets
                    .get(m.sheet_idx)
                    .map(|sh| sh.name.as_str())
                    .unwrap_or("?");
                let ref_s = CellAddr::new(m.row, m.col).to_a1();
                let preview = if m.display_value.chars().count() > 60 {
                    format!("{}…", m.display_value.chars().take(60).collect::<String>())
                } else {
                    m.display_value.replace('\n', " ")
                };
                let row_lbl = gtk::Label::new(Some(&format!("{sname}  •  {ref_s}  •  {preview}")));
                row_lbl.set_halign(gtk::Align::Start);
                row_lbl.add_css_class("result-row");
                row_lbl.set_ellipsize(pango::EllipsizeMode::End);
                lb.append(&row_lbl);
            }
        })
    };

    {
        let st = state.clone();
        let cb = on_update.clone();
        let pr = populate_results.clone();
        list_box.connect_row_activated(move |_, row| {
            {
                let mut s = st.borrow_mut();
                jump_to_match_inner(&mut s, row.index() as usize);
            }
            pr();
            cb();
        });
    }

    let do_find = {
        let sync = sync_opts.clone();
        let st = state.clone();
        let pr = populate_results.clone();
        let cb = on_update.clone();
        Rc::new(move || {
            sync();
            {
                let mut s = st.borrow_mut();
                s.search_cursor = Some(0);
                s.refresh_search();
                if !s.search_results.is_empty() {
                    jump_to_match_inner(&mut s, 0);
                }
            }
            pr();
            cb();
        })
    };

    {
        let f = do_find.clone();
        find_btn.connect_clicked(move |_| f());
    }
    {
        let f = do_find.clone();
        find_entry.connect_activate(move |_| f());
    }
    {
        let sync = sync_opts.clone();
        let st = state.clone();
        let pr = populate_results.clone();
        let cb = on_update.clone();
        next_btn.connect_clicked(move |_| {
            sync();
            {
                let mut s = st.borrow_mut();
                if s.search_results.is_empty() {
                    s.refresh_search();
                }
            }
            step_match(&st, 1);
            pr();
            cb();
        });
    }
    {
        let sync = sync_opts.clone();
        let st = state.clone();
        let re = repl_entry.clone();
        let sl = status_lbl.clone();
        let pr = populate_results.clone();
        let cb = on_update.clone();
        repl_btn.connect_clicked(move |_| {
            sync();
            let repl = re.text().to_string();
            let mut msg = None;
            {
                let mut s = st.borrow_mut();
                if s.search_results.is_empty() {
                    s.refresh_search();
                }
                if let Some(cur) = s.search_cursor
                    && let Some(m) = s.search_results.get(cur).cloned()
                {
                    let opts = s.search_opts.clone();
                    match search::replace_one(&mut s.wb, &opts, &repl, &m) {
                        Ok(Some((si, before, after))) => {
                            s.history.push(UndoEntry::Cells {
                                sheet_idx: si,
                                before,
                                after,
                                label: "Replace".into(),
                            });
                            msg = Some("Replaced 1 cell.".to_string());
                        }
                        Ok(None) => msg = Some("Nothing replaced.".to_string()),
                        Err(e) => msg = Some(e),
                    }
                    s.refresh_view_rows();
                    s.refresh_search();
                }
            }
            pr();
            if let Some(m) = msg {
                sl.set_text(&m);
            }
            cb();
        });
    }
    {
        let sync = sync_opts.clone();
        let st = state.clone();
        let re = repl_entry.clone();
        let sl = status_lbl.clone();
        let pr = populate_results.clone();
        let cb = on_update.clone();
        repl_all_btn.connect_clicked(move |_| {
            sync();
            let repl = re.text().to_string();
            let res = {
                let mut s = st.borrow_mut();
                let opts = s.search_opts.clone();
                let r = search::replace_all(&mut s.wb, &opts, &repl);
                if let Ok((cnt, ref patches)) = r
                    && cnt > 0
                {
                    s.history.push(UndoEntry::MultiCells {
                        patches: patches.clone(),
                        label: format!("Replace all ({cnt})"),
                    });
                }
                s.refresh_view_rows();
                s.refresh_search();
                r.map(|(cnt, _)| cnt)
            };
            pr();
            match res {
                Ok(cnt) => {
                    sl.remove_css_class("error-label");
                    sl.add_css_class("muted-label");
                    sl.set_text(&format!("Replaced {cnt} cell(s)."));
                }
                Err(e) => {
                    sl.remove_css_class("muted-label");
                    sl.add_css_class("error-label");
                    sl.set_text(&e);
                }
            }
            cb();
        });
    }
    {
        let w = win.clone();
        done_btn.connect_clicked(move |_| w.close());
    }

    if !state.borrow().search_opts.query.is_empty() {
        do_find();
    }

    win.set_child(Some(&root));
    win.present();
    find_entry.grab_focus();
}
