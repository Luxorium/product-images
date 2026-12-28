//! Explicit downloads of ONNX weights only. Never import or execute Hub repository code.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::NamedTempFile;

const MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub fn hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
pub fn digest(path: &Path) -> Result<String> {
    let mut h = Sha256::new();
    let mut f = File::open(path)?;
    let mut buf = [0; 65536];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

pub fn check_sha(value: &str) -> Result<()> {
    ensure!(
        value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()),
        "Expected a 64-digit SHA-256"
    );
    Ok(())
}

#[derive(Debug, PartialEq)]
pub struct Reference {
    pub repo: String,
    pub revision: String,
    pub path: String,
}

fn valid(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 220
        && !s.starts_with('.')
        && !s.ends_with('.')
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

impl Reference {
    pub fn parse(input: &str) -> Result<Self> {
        let input = input.trim();
        let (org, model, revision, path) =
            if let Some(url) = input.strip_prefix("https://huggingface.co/") {
                let parts = url
                    .trim_end_matches("?download=true")
                    .splitn(5, '/')
                    .collect::<Vec<_>>();
                ensure!(
                    parts.len() == 5 && matches!(parts[2], "resolve" | "blob"),
                    "Paste a Hugging Face file URL ending in .onnx"
                );
                (parts[0], parts[1], parts[3], parts[4])
            } else {
                let hf = input
                    .strip_prefix("hf://")
                    .context("Use hf://owner/model@revision/path.onnx")?;
                let (org, tail) = hf
                    .split_once('/')
                    .context("Missing Hugging Face model name")?;
                let (model, path) = tail
                    .split_once('/')
                    .context("Include the path to an ONNX file")?;
                let (model, revision) = model.split_once('@').unwrap_or((model, "main"));
                (org, model, revision, path)
            };
        ensure!(
            valid(org)
                && valid(model)
                && valid(revision)
                && path.split('/').all(valid)
                && path.ends_with(".onnx"),
            "Invalid Hugging Face model, revision or ONNX filename"
        );
        Ok(Self {
            repo: format!("{org}/{model}"),
            revision: revision.into(),
            path: path.into(),
        })
    }
}

#[derive(Deserialize)]
struct Meta {
    sha: String,
    siblings: Vec<HubFile>,
}
#[derive(Deserialize)]
struct HubFile {
    rfilename: String,
    lfs: Option<Lfs>,
    size: Option<u64>,
}
#[derive(Deserialize)]
struct Lfs {
    sha256: String,
}

pub fn fetch(
    source: &str,
    expected: Option<&str>,
    progress: &mut dyn FnMut(String),
) -> Result<PathBuf> {
    let reference = Reference::parse(source)?;
    let Reference {
        repo,
        revision,
        path,
    } = reference;
    let dir = crate::app_data()?.join("hub");
    fs::create_dir_all(&dir)?;
    let key = hex(format!("{repo}@{revision}/{path}").as_bytes());
    let target = dir.join(format!("{key}.onnx"));
    let sidecar = dir.join(format!("{key}.sha256"));
    if let Some(s) = expected {
        check_sha(s)?;
    }
    if target.is_file() {
        let stored = fs::read_to_string(&sidecar).unwrap_or_default();
        let hash = expected.unwrap_or(stored.trim());
        check_sha(hash)?;
        ensure!(
            digest(&target)?.eq_ignore_ascii_case(hash),
            "Cached model checksum mismatch. Remove {} and fetch again.",
            target.display()
        );
        progress(format!("Using verified cache: {repo}"));
        return Ok(target);
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(1200)))
        .timeout_connect(Some(Duration::from_secs(25)))
        .user_agent(concat!(
            env!("CARGO_PKG_NAME"),
            "/",
            env!("CARGO_PKG_VERSION")
        ))
        .build()
        .into();
    progress(format!("Checking {repo} · {path}"));
    let url = format!("https://huggingface.co/api/models/{repo}/revision/{revision}?blobs=true");
    let mut response = agent
        .get(&url)
        .call()
        .context("Cannot read public model metadata; for gated models, download locally first")?;
    let meta: Meta = serde_json::from_slice(
        &response
            .body_mut()
            .with_config()
            .limit(12 * 1024 * 1024)
            .read_to_vec()?,
    )?;
    ensure!(
        meta.sha.len() == 40 && meta.sha.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid Hub revision"
    );
    let Some(file) = meta.siblings.into_iter().find(|s| s.rfilename == path) else {
        bail!("No {path} in {repo} at {revision}")
    };
    let lfs = file.lfs.map(|v| v.sha256);
    let hash = expected
        .or(lfs.as_deref())
        .context("No Hub SHA-256 available: specify a trusted checksum or use a local model")?;
    check_sha(hash)?;
    if let Some(s) = lfs.as_deref() {
        ensure!(
            hash.eq_ignore_ascii_case(s),
            "Checksum conflicts with Hub metadata"
        );
    }
    ensure!(
        file.size.unwrap_or_default() <= MAX_BYTES,
        "Model exceeds 2 GiB; use a local adapter"
    );
    let mut tmp = NamedTempFile::new_in(&dir)?;
    let data_url = format!("https://huggingface.co/{repo}/resolve/{}/{path}", meta.sha);
    let mut data = agent
        .get(&data_url)
        .call()
        .context("Downloading Hugging Face weights")?;
    let mut reader = data.body_mut().with_config().limit(MAX_BYTES).reader();
    let mut total = 0u64;
    let mut next = 0;
    let mut h = Sha256::new();
    let mut buf = [0; 65536];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        tmp.write_all(&buf[..n])?;
        total += n as u64;
        if total >= next {
            progress(format!(
                "Downloading {repo} · {} / {} MiB",
                total.div_ceil(1 << 20),
                file.size.unwrap_or(0).div_ceil(1 << 20)
            ));
            next = total + (4 << 20);
        }
    }
    ensure!(
        total > 0 && file.size.is_none_or(|s| s == total),
        "Truncated model download"
    );
    ensure!(
        hash.eq_ignore_ascii_case(&hex::encode(h.finalize())),
        "Downloaded model checksum mismatch"
    );
    tmp.as_file().sync_all()?;
    fs::write(sidecar, hash)?;
    tmp.persist_noclobber(&target)?;
    progress(format!("Verified {repo} · {}", &meta.sha[..10]));
    Ok(target)
}
