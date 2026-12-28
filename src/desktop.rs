//! Console-free launcher for the Windows package. The CLI remains a regular console app.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

fn main() {
    // SAFETY: run at single-threaded startup, before the GUI or runtime starts.
    // Match the command-line executable's ONNX Runtime privacy setting.
    unsafe { std::env::set_var("ORT_DISABLE_TELEMETRY", "1") };
    if std::env::args_os()
        .nth(1)
        .is_some_and(|s| s == "--smoke-test")
    {
        if product_images::ui::launch(Vec::new(), None, true).is_err() {
            std::process::exit(1);
        }
        return;
    }
    let mut args = std::env::args_os().skip(1).peekable();
    let model = if args.peek().is_some_and(|s| s == "--model") {
        args.next();
        let Some(path) = args.next().and_then(|v| v.into_string().ok()) else {
            rfd::MessageDialog::new()
                .set_title(product_images::APP_NAME)
                .set_description("Supply a model path after --model.")
                .show();
            std::process::exit(2);
        };
        Some(path)
    } else {
        None
    };
    let files = args.map(std::path::PathBuf::from).collect();
    if let Err(error) = product_images::ui::open(files, model) {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title(product_images::APP_NAME)
            .set_description(format!("{error:#}"))
            .show();
    }
}
