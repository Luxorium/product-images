//! Common interface for existing transparency, local and Hub ONNX models, and an
//! explicitly selected local executable that implements the mask protocol.
mod onnx;
use crate::{hub, imaging, preset::Format};
use anyhow::{Context, Result, bail, ensure};
use clap::ValueEnum;
use image::{GrayImage, RgbaImage};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub const GENERAL: &str = "hf://onnx-community/BiRefNet_lite-ONNX@de15b22ba131738a16dff04aab8bdf8dc32e3ac1/onnx/model.onnx";
pub const PORTRAIT: &str =
    "hf://Xenova/modnet@fa2fa546052fba4c08921230a26cc69a333fca12/onnx/model.onnx";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Device {
    #[default]
    Cpu,
    Cuda,
    Coreml,
    Vitis,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Activation {
    #[default]
    Auto,
    Probability,
    Sigmoid,
    Softmax,
    Byte,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Resize {
    #[default]
    Stretch,
    Letterbox,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    #[default]
    Nchw,
    Nhwc,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Transform {
    pub size: Option<[u32; 2]>,
    pub resize: Resize,
    pub layout: Layout,
    pub mean: [f32; 3],
    pub std: [f32; 3],
    pub bgr: bool,
    pub output: Option<String>,
    pub output_layout: Layout,
    pub channel: usize,
    pub activation: Activation,
    pub invert: bool,
    pub floor: u8,
}
impl Default for Transform {
    fn default() -> Self {
        Self {
            size: None,
            resize: Resize::Stretch,
            layout: Layout::Nchw,
            mean: [0.485, 0.456, 0.406],
            std: [0.229, 0.224, 0.225],
            bgr: false,
            output: None,
            output_layout: Layout::Nchw,
            channel: 0,
            activation: Activation::Auto,
            invert: false,
            floor: 0,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Card {
    name: String,
    model: String,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    transform: Option<Transform>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Options {
    pub model: String,
    pub adapter: Option<PathBuf>,
    pub device: Device,
    pub threads: usize,
    pub sha256: Option<String>,
    #[serde(default)]
    pub keep_alpha: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            model: "alpha".into(),
            adapter: None,
            device: Device::Cpu,
            threads: 4,
            sha256: None,
            keep_alpha: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Identity {
    pub name: String,
    pub sha256: Option<String>,
    pub device: Option<Device>,
}

enum Source {
    Alpha,
    Frame,
    Onnx(Box<onnx::Network>),
    Adapter(PathBuf),
}

pub struct Engine {
    inner: Source,
    pub identity: Identity,
}

impl Engine {
    pub fn load(options: &Options, progress: &mut dyn FnMut(String)) -> Result<Self> {
        ensure!(
            (1..=64).contains(&options.threads),
            "Use 1–64 inference threads"
        );
        if let Some(program) = &options.adapter {
            let path =
                fs::canonicalize(program).context("Select a trusted local adapter executable")?;
            ensure!(path.is_file(), "Adapter must be an executable file");
            ensure!(
                options.device == Device::Cpu && options.sha256.is_none(),
                "Configure the backend within your adapter"
            );
            let identity = Identity {
                name: format!(
                    "Adapter: {}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ),
                sha256: Some(hub::digest(&path)?),
                device: None,
            };
            return Ok(Self {
                inner: Source::Adapter(path),
                identity,
            });
        }
        let source = options.model.trim();
        if matches!(source, "alpha" | "frame") {
            ensure!(
                options.device == Device::Cpu && options.sha256.is_none(),
                "Normalization alone does not need an inference device or checksum"
            );
            let (inner, name) = if source == "alpha" {
                (Source::Alpha, "Existing transparency")
            } else {
                (Source::Frame, "Keep background")
            };
            return Ok(Self {
                inner,
                identity: Identity {
                    name: name.into(),
                    sha256: None,
                    device: None,
                },
            });
        }
        ensure!(!source.is_empty(), "Select a model first");
        let path = Path::new(source);
        let mut card = match source {
            "birefnet" => Card {
                name: "BiRefNet Lite".into(),
                model: GENERAL.into(),
                sha256: Some(
                    "5600024376f572a557870a5eb0afb1e5961636bef4e1e22132025467d0f03333".into(),
                ),
                transform: Some(Transform {
                    activation: Activation::Sigmoid,
                    size: Some([1024, 1024]),
                    ..Default::default()
                }),
            },
            "modnet" => Card {
                name: "MODNet".into(),
                model: PORTRAIT.into(),
                sha256: Some(
                    "07c308cf0fc7e6e8b2065a12ed7fc07e1de8febb7dc7839d7b7f15dd66584df9".into(),
                ),
                transform: Some(Transform {
                    activation: Activation::Probability,
                    mean: [0.5; 3],
                    std: [0.5; 3],
                    size: Some([512, 512]),
                    ..Default::default()
                }),
            },
            _ if path.is_dir() || source.ends_with(".json") => {
                let p = if path.is_dir() {
                    path.join("model.json")
                } else {
                    path.to_path_buf()
                };
                ensure!(
                    p.metadata()?.len() < 128 * 1024,
                    "Model descriptor is too large"
                );
                let mut c: Card =
                    serde_json::from_slice(&fs::read(&p)?).context("Invalid model descriptor")?;
                if !is_hub(&c.model) {
                    let local = p
                        .parent()
                        .context("Missing descriptor directory")?
                        .join(c.model);
                    c.model = local
                        .to_str()
                        .context("Model path must be UTF-8")?
                        .to_owned();
                }
                c
            }
            _ => Card {
                name: if is_hub(source) {
                    hub::Reference::parse(source)?.repo
                } else {
                    path.file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                },
                model: source.into(),
                sha256: None,
                transform: None,
            },
        };
        if let Some(pin) = &options.sha256 {
            if let Some(s) = &card.sha256 {
                ensure!(pin.eq_ignore_ascii_case(s), "Conflicting model checksums");
            }
            card.sha256 = Some(pin.clone());
        }
        if let Some(h) = &card.sha256 {
            hub::check_sha(h)?;
        }
        let location = if is_hub(&card.model) {
            hub::fetch(&card.model, card.sha256.as_deref(), progress)?
        } else {
            ensure!(
                card.model.to_ascii_lowercase().ends_with(".onnx"),
                "Choose an ONNX file, a model.json descriptor, or a Hugging Face ONNX URL"
            );
            PathBuf::from(card.model)
        };
        progress(format!("Loading {}…", card.name));
        let actual =
            hub::digest(&location).with_context(|| format!("Reading {}", location.display()))?;
        if let Some(h) = &card.sha256 {
            ensure!(
                h.eq_ignore_ascii_case(&actual),
                "The model does not match the expected SHA-256"
            );
        }
        let network = onnx::Network::open(&location, card.transform, options)?;
        Ok(Self {
            inner: Source::Onnx(Box::new(network)),
            identity: Identity {
                name: card.name,
                sha256: Some(actual),
                device: Some(options.device),
            },
        })
    }

    pub fn cutout(&mut self, mut photo: RgbaImage) -> Result<RgbaImage> {
        let mask = match &mut self.inner {
            Source::Frame => return Ok(photo),
            Source::Alpha => {
                ensure!(
                    photo.pixels().any(|p| p[3] < 255),
                    "Opaque image: choose a background removal model"
                );
                return Ok(photo);
            }
            Source::Onnx(net) => net.mask(&photo)?,
            Source::Adapter(path) => run_adapter(path, &photo)?,
        };
        ensure!(mask.pixels().any(|p| p[0] > 0), "No subject detected");
        ensure!(
            mask.pixels().any(|p| p[0] == 0),
            "No transparent background detected. Check the mask settings or use another model"
        );
        imaging::apply_mask(&mut photo, &mask)?;
        Ok(photo)
    }
}

fn is_hub(text: &str) -> bool {
    text.starts_with("hf://") || text.starts_with("https://huggingface.co/")
}

fn run_adapter(program: &Path, photo: &RgbaImage) -> Result<GrayImage> {
    let dir = tempfile::tempdir()?;
    let input = dir.path().join("input.png");
    let output = dir.path().join("mask.png");
    imaging::encode(photo, Format::Png, 100, File::create(&input)?)?;
    let mut child = Command::new(program)
        .arg(&input)
        .arg(&output)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_remove("SHOPIFY_ACCESS_TOKEN")
        .env_remove("SHOPIFY_CLIENT_SECRET")
        .env_remove("HF_TOKEN")
        .spawn()
        .context("Launching local adapter")?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "Adapter exited with {status}");
            break;
        }
        if start.elapsed() > Duration::from_secs(300) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Adapter exceeded five minutes");
        }
        thread::sleep(Duration::from_millis(30));
    }
    ensure!(
        fs::symlink_metadata(&output)?.is_file(),
        "Expected a regular mask.png file"
    );
    imaging::read_mask(&output, photo.dimensions())
}
