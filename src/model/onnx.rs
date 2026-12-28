use super::{Activation, Device, Layout, Options, Resize, Transform};
use anyhow::{Context, Result, bail, ensure};
use image::{
    GrayImage, Rgb, RgbImage, RgbaImage,
    imageops::{self, FilterType},
};
use ort::{
    environment::Environment,
    ep,
    session::{Session, builder::AutoDevicePolicy},
    value::{Tensor, TensorElementType},
};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

pub(super) struct Network {
    session: Session,
    transform: Transform,
    size: [u32; 2],
}

/// ORT permits one environment for the life of this process. Sessions are
/// per batch and may use different models, thread counts and accelerators.
fn environment() -> Result<Environment> {
    static CURRENT: Mutex<Option<Environment>> = Mutex::new(None);
    let mut current = CURRENT
        .lock()
        .map_err(|_| anyhow::anyhow!("Restart Luxor to reinitialize ONNX Runtime"))?;
    if let Some(env) = current.as_ref() {
        return Ok(env.clone());
    }
    let env = ort::init_from(library()?)?.with_telemetry(false).build()?;
    *current = Some(env.clone());
    Ok(env)
}

fn library() -> Result<PathBuf> {
    if let Some(value) = std::env::var_os("ORT_DYLIB_PATH") {
        let lib = PathBuf::from(value);
        ensure!(
            lib.is_absolute() && lib.is_file(),
            "ORT_DYLIB_PATH must be the absolute path of an ONNX Runtime library"
        );
        return Ok(lib);
    }
    let filename = if cfg!(windows) {
        "onnxruntime.dll"
    } else if cfg!(target_os = "macos") {
        "libonnxruntime.dylib"
    } else {
        "libonnxruntime.so"
    };
    let exe = std::env::current_exe()?;
    let dir = exe.parent().context("Cannot locate app directory")?;
    let sibling = dir.join(filename);
    if sibling.is_file() {
        return Ok(sibling);
    }
    if cfg!(target_os = "macos") {
        let frameworks = dir.join("../Frameworks").join(filename);
        if frameworks.is_file() {
            return Ok(frameworks);
        }
    }
    bail!(
        "Missing {filename}. Keep the release files together or set ORT_DYLIB_PATH to a trusted ONNX Runtime library."
    )
}

fn size_for(shape: &[i64], cfg: &Transform) -> Result<[u32; 2]> {
    let (n, c, h, w) = match (shape, cfg.layout) {
        ([n, c, h, w], Layout::Nchw) | ([n, h, w, c], Layout::Nhwc) => (*n, *c, *h, *w),
        _ => bail!(
            "Expected one RGB image tensor (NCHW or NHWC); got {shape:?}. Use an adapter for other inputs."
        ),
    };
    ensure!(
        (n == 1 || n < 0) && (c == 3 || c < 0),
        "Expected a batch of one RGB image; got {shape:?}. Check layout in model.json"
    );
    let dims = cfg
        .size
        .unwrap_or([w.try_into().unwrap_or(512), h.try_into().unwrap_or(512)]);
    for (value, declared) in dims.into_iter().zip([w, h]) {
        ensure!(
            (1..=4096).contains(&value) && (declared < 0 || declared == i64::from(value)),
            "Model input {shape:?} and configured dimensions {dims:?} disagree, or exceed 4096 px"
        );
    }
    ensure!(
        cfg.mean.iter().all(|x| x.is_finite()) && cfg.std.iter().all(|x| x.is_finite() && *x > 0.),
        "Invalid input normalization"
    );
    Ok(dims)
}

impl Network {
    pub fn transform_hash(&self) -> Result<String> {
        Ok(crate::hub::hex(&serde_json::to_vec(&(
            &self.transform,
            self.size,
        ))?))
    }
    pub fn open(
        path: &Path,
        config: Option<Transform>,
        opt: &Options,
        trace: Option<&Path>,
    ) -> Result<Self> {
        let env = environment()?;
        let mut builder = Session::builder(&env)?
            .with_intra_threads(opt.threads)
            .map_err(|e| anyhow::anyhow!("Configuring threads: {e}"))?
            .with_intra_op_spinning(false)
            .map_err(|e| anyhow::anyhow!("Configuring CPU worker threads: {e}"))?;
        if let Some(prefix) = trace {
            builder = builder
                .with_profiling(prefix)
                .map_err(|e| anyhow::anyhow!("Enabling ONNX profiling: {e}"))?;
        }
        let provider = match opt.device {
            Device::Cpu => {
                // ort defaults to MaxEfficiency, which can select Core ML even
                // when the CPU allocator has been configured explicitly.
                builder = builder
                    .with_auto_device(AutoDevicePolicy::PreferCPU)
                    .map_err(|e| anyhow::anyhow!("Selecting CPU inference: {e}"))?;
                if path.metadata()?.len() >= 100 * 1024 * 1024 {
                    // Return large temporary tensors after each pass instead
                    // of retaining a multi-gigabyte pool between photos.
                    builder = builder
                        .with_memory_pattern(false)
                        .map_err(|e| anyhow::anyhow!("Configuring memory reuse: {e}"))?;
                    Some(ep::CPU::default().with_arena_allocator(false).build())
                } else {
                    None
                }
            }
            Device::Cuda => Some(ep::CUDA::default().build()),
            Device::Coreml => {
                ensure!(cfg!(target_os = "macos"), "Core ML requires macOS");
                Some(ep::CoreML::default().build())
            }
            Device::Vitis => {
                ensure!(
                    cfg!(target_os = "windows"),
                    "The Ryzen AI provider is supported here on Windows only"
                );
                let mut v = ep::Vitis::default();
                if let Some(bin) = std::env::var_os("LUXOR_VITIS_XCLBIN") {
                    let bin = PathBuf::from(bin);
                    ensure!(
                        bin.is_absolute() && bin.is_file(),
                        "Set LUXOR_VITIS_XCLBIN to a compatible local binary"
                    );
                    v = v
                        .with_target(ep::vitis::Target::X1)
                        .with_xclbin(bin.display());
                }
                Some(v.build())
            }
        };
        if let Some(ep) = provider {
            builder = builder
                .with_execution_providers([ep.error_on_failure()])
                .map_err(|e| {
                    anyhow::anyhow!(
                        "Cannot register {:?}. Use a compatible runtime or choose CPU. {e}",
                        opt.device
                    )
                })?;
        }
        let session = builder.commit_from_file(path).context(
            "Cannot load ONNX model. Use a single-file export supported by your runtime",
        )?;
        ensure!(
            session.inputs().len() == 1,
            "This model needs multiple inputs; choose a local adapter"
        );
        let input = session.inputs()[0].dtype();
        ensure!(
            input.tensor_type() == Some(TensorElementType::Float32),
            "Only float32 RGB inputs are native. Use a local adapter for other types"
        );
        let settings = match config {
            Some(t) => t,
            None => session
                .metadata()?
                .custom("product_images.transform")
                .map(|json| serde_json::from_str(&json))
                .transpose()
                .context("Bad embedded transform settings")?
                .unwrap_or_default(),
        };
        let size = size_for(
            input.tensor_shape().context("Expected a tensor")?,
            &settings,
        )?;
        ensure!(!session.outputs().is_empty(), "Model has no outputs");
        if let Some(key) = &settings.output {
            ensure!(
                session.outputs().iter().any(|x| x.name() == key),
                "No output named {key}"
            );
        }
        Ok(Self {
            session,
            transform: settings,
            size,
        })
    }
    pub fn end_profile(&mut self) -> Result<PathBuf> {
        Ok(self.session.end_profiling()?.into())
    }
    pub fn mask(&mut self, photo: &RgbaImage) -> Result<GrayImage> {
        let cfg = &self.transform;
        let [w, h] = self.size;
        let (pixels, region) = prepare(photo, self.size, cfg);
        let shape = match cfg.layout {
            Layout::Nchw => [1, 3, h as usize, w as usize],
            Layout::Nhwc => [1, h as usize, w as usize, 3],
        };
        let tensor = Tensor::from_array((shape, pixels))?;
        let outputs = self
            .session
            .run(ort::inputs![tensor])
            .context("ONNX inference failed")?;
        let mask = if let Some(key) = &cfg.output {
            outputs.get(key).context("Missing mask output")?
        } else {
            &outputs[0]
        };
        let (dims, values) = mask
            .try_extract_tensor::<f32>()
            .context("Expected float32 mask output. Use an adapter for other output types")?;
        let pred = unpack(dims, values, cfg)?;
        let [x, y, rw, rh] = region;
        let crop = if region == [0, 0, w, h] {
            pred
        } else {
            let scaled = imageops::resize(&pred, w, h, FilterType::Triangle);
            imageops::crop_imm(&scaled, x, y, rw, rh).to_image()
        };
        let mut native =
            imageops::resize(&crop, photo.width(), photo.height(), FilterType::Triangle);
        if cfg.floor > 0 {
            for pixel in native.as_mut() {
                if *pixel <= cfg.floor {
                    *pixel = 0;
                }
            }
        }
        Ok(native)
    }
}

fn prepare(photo: &RgbaImage, [w, h]: [u32; 2], cfg: &Transform) -> (Vec<f32>, [u32; 4]) {
    let (width, height) = photo.dimensions();
    let (rw, rh) = if cfg.resize == Resize::Letterbox {
        let s = (w as f64 / width as f64).min(h as f64 / height as f64);
        (
            ((width as f64 * s).round() as u32).max(1),
            ((height as f64 * s).round() as u32).max(1),
        )
    } else {
        (w, h)
    };
    let (x0, y0) = ((w - rw) / 2, (h - rh) / 2);
    let rgb = RgbImage::from_fn(width, height, |x, y| {
        let [r, g, b, a] = photo.get_pixel(x, y).0;
        Rgb([r, g, b].map(|v| {
            ((u32::from(v) * u32::from(a) + 255 * (255 - u32::from(a)) + 127) / 255) as u8
        }))
    });
    let content = imageops::resize(&rgb, rw, rh, FilterType::Triangle);
    let mut canvas = RgbImage::from_pixel(w, h, Rgb([127; 3]));
    imageops::replace(&mut canvas, &content, x0.into(), y0.into());
    let area = (w * h) as usize;
    let mut out = vec![0.; area * 3];
    for (i, pixel) in canvas.pixels().enumerate() {
        for c in 0..3 {
            let pos = match cfg.layout {
                Layout::Nchw => c * area + i,
                Layout::Nhwc => i * 3 + c,
            };
            let byte = pixel[if cfg.bgr { 2 - c } else { c }];
            out[pos] = (byte as f32 / 255. - cfg.mean[c]) / cfg.std[c];
        }
    }
    (out, [x0, y0, rw, rh])
}

fn unpack(dims: &[i64], values: &[f32], cfg: &Transform) -> Result<GrayImage> {
    let (channels, h, w) = match (dims, cfg.output_layout) {
        ([h, w], _) => (1, *h, *w),
        ([1, c, h, w] | [c, h, w], Layout::Nchw) | ([1, h, w, c] | [h, w, c], Layout::Nhwc) => {
            (*c, *h, *w)
        }
        _ => bail!(
            "Expected a single segmentation map; got {dims:?}. Use an adapter for this architecture"
        ),
    };
    ensure!(
        (1..=4096).contains(&channels)
            && (1..=16384).contains(&w)
            && (1..=16384).contains(&h)
            && w * h <= 64_000_000
            && (w * h * channels) as usize == values.len(),
        "Unsupported mask shape {dims:?}"
    );
    let channels = channels as usize;
    ensure!(
        cfg.channel < channels,
        "Channel {} is outside the output {dims:?}",
        cfg.channel
    );
    ensure!(
        values.iter().all(|p| p.is_finite()),
        "Model produced nonfinite output"
    );
    let area = (w * h) as usize;
    let at = |i, c| {
        values[match cfg.output_layout {
            Layout::Nchw => c * area + i,
            Layout::Nhwc => i * channels + c,
        }]
    };
    let mode = match cfg.activation {
        Activation::Auto if channels > 1 => bail!(
            "Multi-channel mask: set channel, output_layout and activation in a model.json descriptor"
        ),
        Activation::Auto if values.iter().all(|v| (0.0..=1.0).contains(v)) => {
            Activation::Probability
        }
        Activation::Auto => Activation::Sigmoid,
        other => other,
    };
    ensure!(
        mode != Activation::Softmax || channels > 1,
        "Softmax needs multiple channels"
    );
    let pixels = (0..area)
        .map(|i| {
            let v = at(i, cfg.channel);
            let p = match mode {
                Activation::Probability => v,
                Activation::Sigmoid => 1. / (1. + (-v).exp()),
                Activation::Byte => v / 255.,
                Activation::Softmax => {
                    let peak = (0..channels)
                        .map(|c| at(i, c))
                        .fold(f32::NEG_INFINITY, f32::max);
                    (v - peak).exp() / (0..channels).map(|c| (at(i, c) - peak).exp()).sum::<f32>()
                }
                Activation::Auto => unreachable!(),
            };
            let p = if cfg.invert { 1. - p } else { p };
            (p.clamp(0., 1.) * 255.).round() as u8
        })
        .collect();
    GrayImage::from_raw(w as u32, h as u32, pixels).context("Invalid mask dimensions")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn channels_and_activations() {
        let cfg = Transform {
            activation: Activation::Softmax,
            output_layout: Layout::Nhwc,
            channel: 1,
            ..Default::default()
        };
        assert_eq!(
            unpack(&[1, 1, 2, 2], &[50., 1., 1., 50.], &cfg)
                .unwrap()
                .as_raw(),
            &[0, 255]
        );
        let cfg = Transform {
            invert: true,
            ..Default::default()
        };
        assert_eq!(
            unpack(&[1, 1, 2], &[0., 1.], &cfg).unwrap().as_raw(),
            &[255, 0]
        );
        assert!(unpack(&[1, 2, 2, 2], &[0.; 8], &cfg).is_err());
        assert!(unpack(&[1, 1], &[f32::NAN], &cfg).is_err());
    }
    #[test]
    fn proportional_input() {
        let cfg = Transform {
            resize: Resize::Letterbox,
            layout: Layout::Nhwc,
            ..Default::default()
        };
        let im = RgbaImage::from_pixel(20, 10, image::Rgba([255; 4]));
        let (buf, r) = prepare(&im, [10, 10], &cfg);
        assert_eq!(r, [0, 2, 10, 5]);
        assert_eq!(buf.len(), 300);
        assert!(buf[0] < buf[60]);
        assert_eq!(size_for(&[-1, 64, 128, 3], &cfg).unwrap(), [128, 64]);
        assert!(size_for(&[1, 3, 224, 224], &cfg).is_err());
    }
}
