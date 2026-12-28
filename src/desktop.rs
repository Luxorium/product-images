//! Console-free launcher for the Windows package. The CLI remains a regular console app.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

fn main() {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|s| s == "--smoke-test")
    {
        if product_images::ui::launch(Vec::new(), None, true).is_err() {
            std::process::exit(1);
        }
        return;
    }
    let files = std::env::args_os()
        .skip(1)
        .map(std::path::PathBuf::from)
        .collect();
    if let Err(error) = product_images::ui::open(files, None) {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title(product_images::APP_NAME)
            .set_description(format!("{error:#}"))
            .show();
    }
}
