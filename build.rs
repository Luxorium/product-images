fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico")
            .set("ProductName", "Luxor Product Images")
            .set("CompanyName", "Luxorium")
            .set("FileDescription", "Luxor Product Images")
            .set("LegalCopyright", "Copyright (c) 2026 Luxorium");
        res.compile_for("product-images").expect("Windows icon");
        if std::env::var_os("CARGO_FEATURE_DESKTOP").is_some() {
            res.compile_for("luxor-desktop").expect("Desktop icon");
        }
    }
}
