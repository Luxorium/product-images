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

/// Keep new caches and job metadata private. Never change an existing
/// directory's permissions; the output location may be a shared folder.
pub(crate) fn create_private_dir(path: &std::path::Path, recursive: bool) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(recursive).create(path)
}

pub fn app_data() -> anyhow::Result<std::path::PathBuf> {
    directories::ProjectDirs::from("io", "Luxorium", "product-images")
        .map(|dirs| dirs.data_local_dir().to_path_buf())
        .ok_or_else(|| anyhow::anyhow!("Could not find the user data directory"))
}
