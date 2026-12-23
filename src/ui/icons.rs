use std::cell::Cell;
use std::rc::Rc;

use cairo::Context;
use gtk4 as gtk;
use gtk::prelude::*;

use crate::model::Rgb;

/// All crisp Google Sheets / Excel-style vector toolbar icons (drawn in Cairo —
/// theme-independent, razor-sharp, uniform stroke weight).
#[derive(Clone, Copy)]
pub enum IconKind {
    Open,
    Save,
    Undo,
    Redo,
    DecDown,
    DecUp,
    Bold,
    Italic,
    Underline,
    Strike,
    TextColor,
    FillBucket,
    Borders,
    AlignLeft,
    AlignCenter,
    AlignRight,
    Wrap,
    Freeze,
    Filter,
    SortAz,
    SortZa,
    Search,
    QuickFilter,
    AddSheet,
}

/// Build a tiny crisp Cairo `DrawingArea` icon with default neutral Sheets gray (`#444746`).
pub fn make_icon(kind: IconKind, size: i32) -> gtk::DrawingArea {
    make_dynamic_icon(kind, size, Rc::new(Cell::new(None)), Rc::new(Cell::new(false)))
}

/// Build an icon whose color bar (for Text Color / Fill Color) and active tint (blue/green) update dynamically!
pub fn make_dynamic_icon(
    kind: IconKind,
    size: i32,
    accent: Rc<Cell<Option<Rgb>>>,
    active_tint: Rc<Cell<bool>>,
) -> gtk::DrawingArea {
    let da = gtk::DrawingArea::new();
    da.set_content_width(size);
    da.set_content_height(size);
    da.set_valign(gtk::Align::Center);
    da.set_halign(gtk::Align::Center);

    da.set_draw_func(move |_, cr, w, h| {
        let s = w.min(h) as f64;
        let ox = (w as f64 - s) * 0.5;
        let oy = (h as f64 - s) * 0.5;
        let _ = cr.save();
        cr.translate(ox, oy);
        let k = s / 20.0; // Normalized 20x20 icon grid!
        cr.scale(k, k);

        let fg = if active_tint.get() {
            if matches!(kind, IconKind::Filter | IconKind::QuickFilter) {
                (0.075, 0.451, 0.200) // Sheets green #137333
            } else {
                (0.043, 0.341, 0.816) // Sheets blue #0b57d0
            }
        } else {
            (0.267, 0.278, 0.275) // Sheets neutral #444746
        };
        draw_icon(cr, kind, fg, accent.get());
        let _ = cr.restore();
    });
    da
}

fn draw_icon(cr: &Context, kind: IconKind, fg: (f64, f64, f64), accent: Option<Rgb>) {
    cr.set_source_rgb(fg.0, fg.1, fg.2);
    cr.set_line_width(1.55);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);

    match kind {
        IconKind::Open => {
            cr.move_to(2.5, 6.0);
            cr.line_to(7.5, 6.0);
            cr.line_to(9.5, 8.0);
            cr.line_to(17.5, 8.0);
            cr.line_to(17.5, 16.0);
            cr.line_to(2.5, 16.0);
            cr.close_path();
            let _ = cr.stroke();
        }
        IconKind::Save => {
            // Classic crisp floppy disk
            cr.move_to(3.5, 3.0);
            cr.line_to(14.0, 3.0);
            cr.line_to(17.0, 6.0);
            cr.line_to(17.0, 17.0);
            cr.line_to(3.5, 17.0);
            cr.close_path();
            let _ = cr.stroke();
            cr.rectangle(6.5, 3.0, 6.0, 4.2);
            let _ = cr.stroke();
            cr.rectangle(6.0, 11.2, 8.0, 5.8);
            let _ = cr.stroke();
        }
        IconKind::Undo => {
            // Crisp Google Sheets curved undo arrow
            cr.move_to(7.2, 6.0);
            cr.line_to(3.5, 9.5);
            cr.line_to(7.2, 13.0);
            let _ = cr.stroke();
            cr.move_to(3.8, 9.5);
            cr.line_to(11.8, 9.5);
            cr.arc(11.8, 12.8, 3.3, -std::f64::consts::FRAC_PI_2, std::f64::consts::FRAC_PI_2);
            cr.line_to(9.2, 16.1);
            let _ = cr.stroke();
        }
        IconKind::Redo => {
            cr.move_to(12.8, 6.0);
            cr.line_to(16.5, 9.5);
            cr.line_to(12.8, 13.0);
            let _ = cr.stroke();
            cr.move_to(16.2, 9.5);
            cr.line_to(8.2, 9.5);
            cr.arc_negative(8.2, 12.8, 3.3, -std::f64::consts::FRAC_PI_2, std::f64::consts::FRAC_PI_2);
            cr.line_to(10.8, 16.1);
            let _ = cr.stroke();
        }
        IconKind::DecDown => {
            draw_text_glyph(cr, ".0", 9.0, 1.5, 1.5, true, false, fg);
            // Left arrow underneath
            cr.move_to(14.5, 14.5);
            cr.line_to(5.5, 14.5);
            cr.move_to(8.3, 12.2);
            cr.line_to(5.5, 14.5);
            cr.line_to(8.3, 16.8);
            let _ = cr.stroke();
        }
        IconKind::DecUp => {
            draw_text_glyph(cr, ".00", 8.2, 0.2, 1.5, true, false, fg);
            // Right arrow underneath
            cr.move_to(5.5, 14.5);
            cr.line_to(14.5, 14.5);
            cr.move_to(11.7, 12.2);
            cr.line_to(14.5, 14.5);
            cr.line_to(11.7, 16.8);
            let _ = cr.stroke();
        }
        IconKind::Bold => {
            draw_text_glyph(cr, "B", 13.0, 4.8, 2.8, true, false, fg);
        }
        IconKind::Italic => {
            draw_text_glyph(cr, "I", 13.0, 7.6, 2.8, false, true, fg);
        }
        IconKind::Underline => {
            draw_text_glyph(cr, "U", 12.0, 5.2, 2.0, false, false, fg);
            cr.set_line_width(1.6);
            cr.move_to(5.0, 16.4);
            cr.line_to(15.0, 16.4);
            let _ = cr.stroke();
        }
        IconKind::Strike => {
            draw_text_glyph(cr, "S", 12.0, 5.5, 2.4, false, false, fg);
            cr.set_line_width(1.55);
            cr.move_to(4.0, 10.2);
            cr.line_to(16.0, 10.2);
            let _ = cr.stroke();
        }
        IconKind::TextColor => {
            draw_text_glyph(cr, "A", 11.5, 5.5, 1.5, true, false, fg);
            let bar = accent.map(|c| c.f64_tuple()).unwrap_or((0.10, 0.10, 0.10));
            cr.set_source_rgb(bar.0, bar.1, bar.2);
            cr.rectangle(3.0, 14.6, 14.0, 3.2);
            let _ = cr.fill();
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.18);
            cr.set_line_width(0.6);
            cr.rectangle(3.0, 14.6, 14.0, 3.2);
            let _ = cr.stroke();
        }
        IconKind::FillBucket => {
            // Paint bucket diamond tilted
            cr.move_to(9.5, 3.0);
            cr.line_to(14.8, 8.3);
            cr.line_to(9.0, 13.6);
            cr.line_to(4.2, 8.8);
            cr.close_path();
            let _ = cr.stroke();
            // Paint drop on the right
            cr.move_to(16.3, 10.2);
            cr.curve_to(17.7, 12.0, 17.7, 13.4, 16.3, 13.4);
            cr.curve_to(14.9, 13.4, 14.9, 12.0, 16.3, 10.2);
            let _ = cr.fill();
            // Bottom active color swatch bar
            let bar = accent.map(|c| c.f64_tuple()).unwrap_or((0.85, 0.90, 0.96));
            cr.set_source_rgb(bar.0, bar.1, bar.2);
            cr.rectangle(3.0, 14.8, 14.0, 3.0);
            let _ = cr.fill();
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.22);
            cr.set_line_width(0.6);
            cr.rectangle(3.0, 14.8, 14.0, 3.0);
            let _ = cr.stroke();
        }
        IconKind::Borders => {
            cr.rectangle(3.5, 3.5, 13.0, 13.0);
            let _ = cr.stroke();
            cr.set_line_width(1.2);
            cr.move_to(10.0, 3.5);
            cr.line_to(10.0, 16.5);
            cr.move_to(3.5, 10.0);
            cr.line_to(16.5, 10.0);
            let _ = cr.stroke();
        }
        IconKind::AlignLeft => {
            for (y, w) in [(4.8, 14.0), (8.2, 9.5), (11.6, 13.5), (15.0, 8.5)] {
                cr.move_to(3.0, y);
                cr.line_to(3.0 + w, y);
            }
            let _ = cr.stroke();
        }
        IconKind::AlignCenter => {
            for (y, w) in [(4.8, 14.0), (8.2, 9.0), (11.6, 13.0), (15.0, 8.0)] {
                let x = (20.0 - w) * 0.5;
                cr.move_to(x, y);
                cr.line_to(x + w, y);
            }
            let _ = cr.stroke();
        }
        IconKind::AlignRight => {
            for (y, w) in [(4.8, 14.0), (8.2, 9.5), (11.6, 13.5), (15.0, 8.5)] {
                cr.move_to(17.0 - w, y);
                cr.line_to(17.0, y);
            }
            let _ = cr.stroke();
        }
        IconKind::Wrap => {
            cr.move_to(3.0, 5.2);
            cr.line_to(17.0, 5.2);
            cr.move_to(3.0, 10.0);
            cr.line_to(14.5, 10.0);
            cr.arc(14.5, 12.6, 2.6, -std::f64::consts::FRAC_PI_2, std::f64::consts::FRAC_PI_2);
            cr.line_to(10.0, 15.2);
            cr.move_to(12.2, 13.1);
            cr.line_to(9.8, 15.2);
            cr.line_to(12.2, 17.3);
            cr.move_to(3.0, 14.8);
            cr.line_to(6.8, 14.8);
            let _ = cr.stroke();
        }
        IconKind::Freeze => {
            cr.rectangle(3.2, 3.2, 13.6, 13.6);
            let _ = cr.stroke();
            cr.set_source_rgba(fg.0, fg.1, fg.2, 0.25);
            cr.rectangle(3.2, 3.2, 13.6, 4.6);
            let _ = cr.fill();
            cr.set_source_rgb(fg.0, fg.1, fg.2);
            cr.set_line_width(1.8);
            cr.move_to(3.2, 7.8);
            cr.line_to(16.8, 7.8);
            let _ = cr.stroke();
        }
        IconKind::Filter => {
            cr.move_to(3.0, 4.2);
            cr.line_to(17.0, 4.2);
            cr.line_to(11.6, 10.8);
            cr.line_to(11.6, 16.0);
            cr.line_to(8.4, 14.4);
            cr.line_to(8.4, 10.8);
            cr.close_path();
            let _ = cr.stroke();
        }
        IconKind::QuickFilter => {
            for (y, hw) in [(5.5, 6.8), (10.0, 4.6), (14.5, 2.4)] {
                cr.move_to(10.0 - hw, y);
                cr.line_to(10.0 + hw, y);
            }
            let _ = cr.stroke();
        }
        IconKind::SortAz => {
            // Down arrow on left + crisp A/Z indicator on right
            cr.move_to(5.6, 4.0);
            cr.line_to(5.6, 15.8);
            cr.move_to(3.0, 13.2);
            cr.line_to(5.6, 16.0);
            cr.line_to(8.2, 13.2);
            let _ = cr.stroke();
            draw_text_glyph(cr, "A", 7.8, 10.8, 1.8, true, false, fg);
            draw_text_glyph(cr, "Z", 7.8, 11.2, 10.0, true, false, fg);
        }
        IconKind::SortZa => {
            // Down arrow on left + crisp Z/A indicator on right
            cr.move_to(5.6, 4.0);
            cr.line_to(5.6, 15.8);
            cr.move_to(3.0, 13.2);
            cr.line_to(5.6, 16.0);
            cr.line_to(8.2, 13.2);
            let _ = cr.stroke();
            draw_text_glyph(cr, "Z", 7.8, 11.2, 1.8, true, false, fg);
            draw_text_glyph(cr, "A", 7.8, 10.8, 10.0, true, false, fg);
        }
        IconKind::Search => {
            cr.arc(8.8, 8.8, 5.2, 0.0, std::f64::consts::TAU);
            let _ = cr.stroke();
            cr.move_to(12.6, 12.6);
            cr.line_to(17.0, 17.0);
            let _ = cr.stroke();
        }
        IconKind::AddSheet => {
            cr.set_line_width(1.8);
            cr.move_to(10.0, 4.5);
            cr.line_to(10.0, 15.5);
            cr.move_to(4.5, 10.0);
            cr.line_to(15.5, 10.0);
            let _ = cr.stroke();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_text_glyph(
    cr: &Context,
    text: &str,
    size_px: f64,
    x: f64,
    y: f64,
    bold: bool,
    italic: bool,
    fg: (f64, f64, f64),
) {
    let slant = if italic { cairo::FontSlant::Italic } else { cairo::FontSlant::Normal };
    let weight = if bold { cairo::FontWeight::Bold } else { cairo::FontWeight::Normal };
    cr.select_font_face("Liberation Sans", slant, weight);
    cr.set_font_size(size_px);
    cr.set_source_rgb(fg.0, fg.1, fg.2);
    // Approximate top-left placement with baseline offset
    cr.move_to(x, y + size_px * 0.85);
    let _ = cr.show_text(text);
}

/// Helper: build a uniform icon-only toolbar Button (`28x28` hit area, crisp Sheets hover).
pub fn icon_button(kind: IconKind, tooltip: &str) -> gtk::Button {
    let b = gtk::Button::new();
    b.set_child(Some(&make_icon(kind, 18)));
    b.add_css_class("tb-icon-btn");
    b.set_tooltip_text(Some(tooltip));
    b
}

/// Helper: build a uniform icon + short label pill Button (e.g. `Find`, `Quick filter`, `Save`).
pub fn icon_label_button(kind: IconKind, label: &str, tooltip: &str, css_class: &str) -> gtk::Button {
    let b = gtk::Button::new();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    row.set_valign(gtk::Align::Center);
    row.append(&make_icon(kind, 15));
    let lbl = gtk::Label::new(Some(label));
    row.append(&lbl);
    b.set_child(Some(&row));
    b.add_css_class(css_class);
    b.set_tooltip_text(Some(tooltip));
    b
}
