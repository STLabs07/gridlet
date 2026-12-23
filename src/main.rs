use std::path::PathBuf;

use gtk4 as gtk;
use gtk::prelude::*;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let initial_file = args.get(1).map(PathBuf::from);

    let app = gtk::Application::builder()
        .application_id(gridlet::ui::APP_ID)
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();

    app.connect_startup(|_| {
        gtk::Window::set_default_icon_name("gridlet");
        gridlet::ui::load_app_css();
    });

    app.connect_activate(move |app| {
        let win = gridlet::ui::build_window(app, initial_file.clone());
        win.present();
    });

    // Pass only argv[0] to GTK so file paths don't confuse GTK's option parser.
    let gtk_args: Vec<String> = args.into_iter().take(1).collect();
    app.run_with_args(&gtk_args);
}
