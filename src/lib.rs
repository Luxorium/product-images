//! Local image extraction and normalization shared by the GUI and command line.
pub mod audit;
pub mod batch;
pub mod brush;
pub mod hub;
pub mod imaging;
pub mod model;
pub mod preset;
pub mod review;
pub mod shopify;
#[cfg(feature = "desktop")]
pub mod ui;

pub const APP_NAME: &str = "Luxor Product Images";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn app_data() -> anyhow::Result<std::path::PathBuf> {
    directories::ProjectDirs::from("io", "Luxorium", "product-images")
        .map(|dirs| dirs.data_local_dir().to_path_buf())
        .ok_or_else(|| anyhow::anyhow!("Could not find the user data directory"))
}
