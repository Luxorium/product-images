//! Explicit, single-photo device diagnostics. Provider registration alone
//! cannot tell us whether a graph was assigned entirely to the CPU.
use super::{Device, Engine, Options, Source};
use crate::{batch::Controls, imaging};
use anyhow::{Context, Result, bail, ensure};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io::BufReader, time::Instant};

#[derive(Debug, Default, Serialize)]
pub struct ProviderStats {
    pub kernel_events: usize,
    pub kernel_time_us: u64,
}

#[derive(Debug, Serialize)]
pub struct Profile {
    pub requested_provider: &'static str,
    pub requested_provider_observed: bool,
    pub trace_events: usize,
    pub node_events: usize,
    pub providers: BTreeMap<String, ProviderStats>,
    pub cutout_ms: f64,
    pub bounds: [u32; 4],
}

impl Profile {
    /// Accelerators may delegate unsupported operations to CPU. A CPU request
    /// should never opt the user into a different provider.
    pub fn verify_device(&self) -> Result<()> {
        ensure!(
            self.requested_provider_observed,
            "No compute kernels were reported for {}. Check the runtime, model and device.",
            self.requested_provider
        );
        ensure!(
            self.requested_provider != "CPUExecutionProvider" || self.providers.len() == 1,
            "CPU was selected, but another provider also executed part of the model."
        );
        Ok(())
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Arguments {
    provider: String,
    op_name: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Event {
    cat: String,
    name: String,
    dur: u64,
    args: Arguments,
}

fn summarize(events: Vec<Event>, device: Device, cutout_ms: f64, bounds: [u32; 4]) -> Profile {
    let requested_provider = match device {
        Device::Cpu => "CPUExecutionProvider",
        Device::Cuda => "CUDAExecutionProvider",
        Device::Coreml => "CoreMLExecutionProvider",
        Device::Vitis => "VitisAIExecutionProvider",
    };
    let mut providers = BTreeMap::<String, ProviderStats>::new();
    let trace_events = events.len();
    let node_events = events.iter().filter(|e| e.cat == "Node").count();
    for event in events {
        // Session creation, scheduling fences and copies to the accelerator
        // do not prove that a compute operator ran on that provider.
        if event.cat != "Node"
            || !event.name.ends_with("_kernel_time")
            || event.args.provider.is_empty()
            || event.args.op_name.is_empty()
            || event.args.op_name.starts_with("Memcpy")
        {
            continue;
        }
        let provider = providers.entry(event.args.provider).or_default();
        provider.kernel_events += 1;
        provider.kernel_time_us = provider.kernel_time_us.saturating_add(event.dur);
    }
    Profile {
        requested_provider,
        requested_provider_observed: providers.contains_key(requested_provider),
        trace_events,
        node_events,
        providers,
        cutout_ms,
        bounds,
    }
}

/// Use the same transform and mask checks as an opaque input in a normal
/// batch. Keep the raw ONNX trace local, returning only aggregate statistics.
pub fn profile(
    options: &Options,
    photo: RgbaImage,
    progress: &mut dyn FnMut(String),
) -> Result<Profile> {
    ensure!(
        options.adapter.is_none() && !matches!(options.model.trim(), "alpha" | "frame"),
        "Choose an ONNX model to check device placement"
    );
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let dir = builder.prefix("luxor-profile-").tempdir()?;
    let mut engine = Engine::load_inner(
        options,
        &Controls::default(),
        progress,
        Some(&dir.path().join("trace")),
    )?;
    let start = Instant::now();
    let result = engine.cutout(photo)?;
    let ms = start.elapsed().as_secs_f64() * 1000.;
    let Source::Onnx(mut net) = engine.inner else {
        bail!("No ONNX session to profile");
    };
    let path = net.end_profile()?;
    drop(net);
    ensure!(
        path.parent() == Some(dir.path()) && fs::symlink_metadata(&path)?.is_file(),
        "ONNX Runtime did not produce a local device trace"
    );
    let trace = fs::File::open(path)?;
    ensure!(
        trace.metadata()?.len() <= 128 * 1024 * 1024,
        "ONNX trace exceeds 128 MiB"
    );
    let events = serde_json::from_reader(BufReader::new(trace))
        .context("Cannot read this runtime's ONNX profiling events")?;
    let bounds = imaging::bounds(&result).context("The cutout was empty")?;
    Ok(summarize(events, options.device, ms, bounds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_registration_and_transfers_do_not_count_as_compute() {
        let events = r#"[
            {"cat":"Session","name":"model_run","args":{"provider":"VitisAIExecutionProvider"}},
            {"cat":"Node","name":"copy_kernel_time","args":{"provider":"CUDAExecutionProvider","op_name":"MemcpyFromHost"}},
            {"cat":"Node","name":"conv_fence_before","args":{"provider":"CUDAExecutionProvider","op_name":"Conv"}},
            {"cat":"Node","name":"conv_kernel_time","args":{"provider":"CPUExecutionProvider","op_name":"Conv"},"dur":42},
            {"cat":"Node","name":"relu_kernel_time","args":{"provider":"CPUExecutionProvider","op_name":"Relu"},"dur":8}
        ]"#;
        for device in [Device::Vitis, Device::Cuda, Device::Coreml] {
            let p = summarize(serde_json::from_str(events).unwrap(), device, 1., [0; 4]);
            assert!(!p.requested_provider_observed);
            assert_eq!((p.trace_events, p.node_events), (5, 4));
            assert_eq!(p.providers.len(), 1);
            assert_eq!(p.providers["CPUExecutionProvider"].kernel_events, 2);
            assert_eq!(p.providers["CPUExecutionProvider"].kernel_time_us, 50);
        }
        let mut mixed: Vec<Event> = serde_json::from_str(events).unwrap();
        mixed.push(serde_json::from_str(r#"{"cat":"Node","name":"VitisAI_0_kernel_time","args":{"provider":"VitisAIExecutionProvider","op_name":"VitisAI_0"}}"#).unwrap());
        let p = summarize(mixed, Device::Vitis, 1., [0; 4]);
        assert!(p.requested_provider_observed);
        assert_eq!(p.providers.len(), 2);
        p.verify_device().unwrap();
    }

    #[test]
    fn cpu_diagnostics_reject_missing_or_unrequested_compute() {
        let events = r#"[
            {"cat":"Node","name":"Gather_kernel_time","args":{"provider":"CoreMLExecutionProvider","op_name":"Gather"}},
            {"cat":"Node","name":"Add_kernel_time","args":{"provider":"CPUExecutionProvider","op_name":"Add"}}
        ]"#;
        let check = |events| summarize(events, Device::Cpu, 1., [0; 4]).verify_device();
        assert!(check(Vec::new()).is_err());
        assert!(check(serde_json::from_str(events).unwrap()).is_err());
        let mut only_coreml: Vec<Event> = serde_json::from_str(events).unwrap();
        let cpu = only_coreml.pop().unwrap();
        assert!(check(only_coreml).is_err());
        check(vec![cpu]).unwrap();
    }
}
