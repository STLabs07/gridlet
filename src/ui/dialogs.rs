use std::path::PathBuf;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::model::Rgb;

pub fn show_error_banner(banner_box: &gtk::Box, banner_label: &gtk::Label, msg: &str) {
    banner_label.set_text(msg);
    banner_box.set_visible(true);
}

pub fn show_open_dialog(parent: &gtk::ApplicationWindow, on_chosen: impl Fn(PathBuf) + 'static) {
    let dialog = gtk::FileDialog::builder()
        .title("Open spreadsheet")
        .modal(true)
        .build();

    let all_spreadsheets = gtk::FileFilter::new();
    all_spreadsheets.set_name(Some("All spreadsheets (CSV, TSV, XLSX, ODS, XLS)"));
    for pat in ["*.csv", "*.tsv", "*.psv", "*.tab", "*.xlsx", "*.xlsm", "*.ods", "*.xls", "*.txt"] {
        all_spreadsheets.add_pattern(pat);
        all_spreadsheets.add_pattern(&pat.to_uppercase());
    }

    let csv_filter = gtk::FileFilter::new();
    csv_filter.set_name(Some("CSV / TSV delimited text"));
    for pat in ["*.csv", "*.tsv", "*.psv", "*.tab", "*.txt"] {
        csv_filter.add_pattern(pat);
    }

    let xlsx_filter = gtk::FileFilter::new();
    xlsx_filter.set_name(Some("Excel / Calc workbooks (.xlsx, .xlsm, .ods, .xls)"));
    for pat in ["*.xlsx", "*.xlsm", "*.ods", "*.xls"] {
        xlsx_filter.add_pattern(pat);
    }

    let any_filter = gtk::FileFilter::new();
    any_filter.set_name(Some("All files"));
    any_filter.add_pattern("*");

    let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&all_spreadsheets);
    filters.append(&xlsx_filter);
    filters.append(&csv_filter);
    filters.append(&any_filter);
    dialog.set_filters(Some(&filters));
    dialog.set_default_filter(Some(&all_spreadsheets));

    dialog.open(Some(parent), gtk::gio::Cancellable::NONE, move |res| {
        if let Ok(file) = res
            && let Some(path) = file.path()
        {
            on_chosen(path);
        }
    });
}

pub fn show_save_dialog(
    parent: &gtk::ApplicationWindow,
    title: &str,
    suggested_name: &str,
    on_chosen: impl Fn(PathBuf) + 'static,
) {
    let dialog = gtk::FileDialog::builder()
        .title(title)
        .initial_name(suggested_name)
        .modal(true)
        .build();

    let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
    let xlsx = gtk::FileFilter::new();
    xlsx.set_name(Some("Excel Workbook (*.xlsx)"));
    xlsx.add_pattern("*.xlsx");
    let csv = gtk::FileFilter::new();
    csv.set_name(Some("CSV UTF-8 (*.csv)"));
    csv.add_pattern("*.csv");
    let tsv = gtk::FileFilter::new();
    tsv.set_name(Some("TSV Tab-separated (*.tsv)"));
    tsv.add_pattern("*.tsv");
    let ods = gtk::FileFilter::new();
    ods.set_name(Some("OpenDocument Spreadsheet (*.ods)"));
    ods.add_pattern("*.ods");
    filters.append(&xlsx);
    filters.append(&csv);
    filters.append(&tsv);
    filters.append(&ods);
    dialog.set_filters(Some(&filters));

    dialog.save(Some(parent), gtk::gio::Cancellable::NONE, move |res| {
        if let Ok(file) = res
            && let Some(path) = file.path()
        {
            on_chosen(path);
        }
    });
}

/// In-window overlay confirmation dialog — ZERO separate X11 window creation,
/// so X-Cinnamon / Muffin never plays attach-modal bounce or jitter animations!
pub fn confirm_discard_changes(
    overlay: &gtk::Overlay,
    doc_title: &str,
    on_save: Rc<dyn Fn()>,
    on_discard: Rc<dyn Fn()>,
) {
    use std::cell::Cell;

    // Prevent stacking duplicate confirmation overlays
    if let Some(existing) = overlay.last_child()
        && existing.widget_name().as_str() == "gridlet-confirm-overlay"
    {
        return;
    }

    let backdrop = gtk::Box::new(gtk::Orientation::Vertical, 0);
    backdrop.set_widget_name("gridlet-confirm-overlay");
    backdrop.add_css_class("modal-backdrop");
    backdrop.set_hexpand(true);
    backdrop.set_vexpand(true);
    backdrop.set_halign(gtk::Align::Fill);
    backdrop.set_valign(gtk::Align::Fill);

    let card = gtk::Box::new(gtk::Orientation::Vertical, 12);
    card.add_css_class("modal-card");
    card.set_halign(gtk::Align::Center);
    card.set_valign(gtk::Align::Center);
    card.set_vexpand(true);

    let msg = gtk::Label::new(Some(&format!("Save changes to \"{doc_title}\"?")));
    msg.set_halign(gtk::Align::Start);
    msg.set_wrap(true);
    msg.set_max_width_chars(44);
    msg.add_css_class("modal-title");
    let detail = gtk::Label::new(Some("Your unsaved edits will be lost if you close without saving."));
    detail.set_halign(gtk::Align::Start);
    detail.set_wrap(true);
    detail.set_max_width_chars(48);
    detail.add_css_class("muted-label");

    let btns = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    btns.set_margin_top(8);
    let discard_btn = gtk::Button::with_label("Discard");
    discard_btn.add_css_class("danger-btn");
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    let cancel_btn = gtk::Button::with_label("Cancel");
    cancel_btn.add_css_class("menu-btn");
    let save_btn = gtk::Button::with_label("Save");
    save_btn.add_css_class("blue-btn");

    btns.append(&discard_btn);
    btns.append(&spacer);
    btns.append(&cancel_btn);
    btns.append(&save_btn);

    card.append(&msg);
    card.append(&detail);
    card.append(&btns);
    backdrop.append(&card);

    let acted = Rc::new(Cell::new(false));
    let dismiss = {
        let ov = overlay.clone();
        let bd = backdrop.clone();
        Rc::new(move || {
            ov.remove_overlay(&bd);
        })
    };

    {
        let a = acted.clone();
        let d = dismiss.clone();
        cancel_btn.connect_clicked(move |_| {
            if a.replace(true) { return; }
            d();
        });
    }
    {
        let a = acted.clone();
        let d = dismiss.clone();
        let cb = on_discard.clone();
        discard_btn.connect_clicked(move |_| {
            if a.replace(true) { return; }
            d();
            cb();
        });
    }
    {
        let a = acted.clone();
        let d = dismiss.clone();
        let cb = on_save.clone();
        save_btn.connect_clicked(move |_| {
            if a.replace(true) { return; }
            d();
            cb();
        });
    }

    // Escape cancels cleanly
    let key_ctrl = gtk::EventControllerKey::new();
    key_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let a = acted.clone();
        let d = dismiss.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                if !a.replace(true) {
                    d();
                }
                return gtk::glib::Propagation::Stop;
            }
            gtk::glib::Propagation::Proceed
        });
    }
    backdrop.add_controller(key_ctrl);

    overlay.add_overlay(&backdrop);
    save_btn.grab_focus();
}

pub fn show_rename_sheet_dialog(
    parent: &gtk::ApplicationWindow,
    current_name: &str,
    on_renamed: impl Fn(String) + 'static,
) {
    let win = gtk::Window::builder()
        .title("Rename sheet")
        .modal(true)
        .transient_for(parent)
        .default_width(320)
        .resizable(false)
        .build();

    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 10);
    vbox.set_margin_top(14);
    vbox.set_margin_bottom(14);
    vbox.set_margin_start(16);
    vbox.set_margin_end(16);

    let entry = gtk::Entry::new();
    entry.set_text(current_name);
    entry.select_region(0, -1);
    vbox.append(&entry);

    let btns = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    btns.set_halign(gtk::Align::End);
    let cancel = gtk::Button::with_label("Cancel");
    let ok = gtk::Button::with_label("Rename");
    ok.add_css_class("blue-btn");
    btns.append(&cancel);
    btns.append(&ok);
    vbox.append(&btns);

    let on_renamed = Rc::new(on_renamed);
    {
        let w = win.clone();
        cancel.connect_clicked(move |_| w.close());
    }
    {
        let w = win.clone();
        let e = entry.clone();
        let cb = on_renamed.clone();
        ok.connect_clicked(move |_| {
            let txt = e.text().trim().to_string();
            if !txt.is_empty() {
                cb(txt);
            }
            w.close();
        });
    }
    {
        let w = win.clone();
        let e = entry.clone();
        let cb = on_renamed.clone();
        entry.connect_activate(move |_| {
            let txt = e.text().trim().to_string();
            if !txt.is_empty() {
                cb(txt);
            }
            w.close();
        });
    }

    win.set_child(Some(&vbox));
    win.present();
    entry.grab_focus();
}

pub fn show_about_dialog(parent: &gtk::ApplicationWindow) {
    let about = gtk::AboutDialog::builder()
        .transient_for(parent)
        .modal(true)
        .program_name("Gridlet")
        .version(env!("CARGO_PKG_VERSION"))
        .comments("Fast, lightweight native Linux spreadsheet viewer & editor.\nReads and writes CSV, TSV, XLSX, ODS (and reads legacy XLS).")
        .website_label("Google Sheets-inspired — zero bloat")
        .license_type(gtk::License::MitX11)
        .build();
    about.present();
}

pub fn show_shortcuts_dialog(parent: &gtk::ApplicationWindow) {
    let win = gtk::Window::builder()
        .title("Keyboard shortcuts")
        .transient_for(parent)
        .modal(true)
        .default_width(420)
        .default_height(420)
        .build();

    let scroll = gtk::ScrolledWindow::new();
    let grid = gtk::Grid::new();
    grid.set_row_spacing(6);
    grid.set_column_spacing(18);
    grid.set_margin_top(14);
    grid.set_margin_bottom(14);
    grid.set_margin_start(18);
    grid.set_margin_end(18);

    let pairs = [
        ("Ctrl+N / Ctrl+O", "New / Open spreadsheet"),
        ("Ctrl+S / Ctrl+Shift+S", "Save / Save as"),
        ("Ctrl+Z / Ctrl+Y", "Undo / Redo"),
        ("Ctrl+C / Ctrl+X / Ctrl+V", "Copy / Cut / Paste (visible rows)"),
        ("Ctrl+F", "Floating Find bar"),
        ("Ctrl+H", "Find and replace dialog"),
        ("Ctrl+Shift+L", "Toggle Auto-Filter"),
        ("Ctrl+Shift+F", "Toggle Quick Filter bar"),
        ("Ctrl+B / Ctrl+I / Ctrl+U", "Bold / Italic / Underline"),
        ("Ctrl+A", "Select all cells"),
        ("F2 / Enter / Double-click", "Edit active cell"),
        ("Delete / Backspace", "Clear selected cells"),
        ("Ctrl+Arrow", "Jump to edge of data"),
        ("Shift+Arrow", "Extend selection"),
        ("Home / Ctrl+Home", "Row start / Top-left cell"),
        ("Ctrl++ / Ctrl+- / Ctrl+0", "Zoom in / out / reset 100%"),
    ];
    for (i, (k, d)) in pairs.iter().enumerate() {
        let kl = gtk::Label::new(Some(k));
        kl.set_halign(gtk::Align::Start);
        kl.add_css_class("filter-section-label");
        let dl = gtk::Label::new(Some(d));
        dl.set_halign(gtk::Align::Start);
        grid.attach(&kl, 0, i as i32, 1, 1);
        grid.attach(&dl, 1, i as i32, 1, 1);
    }

    scroll.set_child(Some(&grid));
    win.set_child(Some(&scroll));
    win.present();
}

/// Build a compact Google Sheets color-picker popover (text color or cell fill color).
pub fn build_color_popover(
    parent_btn: &gtk::MenuButton,
    on_pick: impl Fn(Option<Rgb>) + 'static,
) -> gtk::Popover {
    let pop = gtk::Popover::new();
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 6);
    vbox.set_margin_top(8);
    vbox.set_margin_bottom(8);
    vbox.set_margin_start(8);
    vbox.set_margin_end(8);

    let on_pick = Rc::new(on_pick);
    let reset_btn = gtk::Button::with_label("Reset / None");
    {
        let cb = on_pick.clone();
        let p = pop.clone();
        reset_btn.connect_clicked(move |_| {
            cb(None);
            p.popdown();
        });
    }
    vbox.append(&reset_btn);

    // Classic Google Sheets palette rows
    let colors: &[&[u32]] = &[
        &[0x000000, 0x434343, 0x666666, 0x999999, 0xB7B7B7, 0xCCCCCC, 0xEFEFEF, 0xFFFFFF],
        &[0xD93025, 0xE8710A, 0xF9AB00, 0x1E8E3E, 0x1A73E8, 0x9334E6, 0xE52592, 0x00ACC1],
        &[0xFCE8E6, 0xFEF0E1, 0xFEF7E0, 0xE6F4EA, 0xE8F0FE, 0xF3E8FD, 0xFCE4EC, 0xE4F7FB],
        &[0xF4CCCC, 0xFCE5CD, 0xFFF2CC, 0xD9EAD3, 0xCFE2F3, 0xD9D2E9, 0xEAD1DC, 0xD0E0E3],
    ];

    let grid = gtk::Grid::new();
    grid.set_row_spacing(3);
    grid.set_column_spacing(3);
    for (ri, row) in colors.iter().enumerate() {
        for (ci, &hex) in row.iter().enumerate() {
            let btn = gtk::Button::new();
            btn.add_css_class("color-swatch");
            let swatch = gtk::DrawingArea::new();
            swatch.set_content_width(18);
            swatch.set_content_height(18);
            let (r, g, b) = Rgb(hex).f64_tuple();
            swatch.set_draw_func(move |_, cr, w, h| {
                cr.set_source_rgb(r, g, b);
                cr.rectangle(0.0, 0.0, w as f64, h as f64);
                let _ = cr.fill();
            });
            btn.set_child(Some(&swatch));
            let cb = on_pick.clone();
            let p = pop.clone();
            btn.connect_clicked(move |_| {
                cb(Some(Rgb(hex)));
                p.popdown();
            });
            grid.attach(&btn, ci as i32, ri as i32, 1, 1);
        }
    }
    vbox.append(&grid);
    pop.set_child(Some(&vbox));
    parent_btn.set_popover(Some(&pop));
    pop
}
