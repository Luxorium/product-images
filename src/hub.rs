//! Explicit downloads of ONNX weights only. Never import or execute Hub repository code.
use crate::batch::Controls;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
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
    fetch_controlled(source, expected, &Controls::default(), progress)
}

// A socket read can block even after Stop. Keep the network thread separate
// from the file owner so cancellation drops the temporary file immediately.
// A paused consumer applies backpressure after at most four buffered chunks.
fn stream(
    agent: &ureq::Agent,
    url: String,
    limit: u64,
    ctrl: &Controls,
    mut consume: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    ensure!(ctrl.ready(), "Stopped");
    enum Packet {
        Bytes(Vec<u8>),
        Done(Result<()>),
    }
    let (tx, rx) = mpsc::sync_channel(4);
    let client = agent.clone();
    thread::Builder::new()
        .name("model download".into())
        .spawn(move || {
            let result = (|| -> Result<()> {
                let mut data = client.get(&url).call()?;
                let mut reader = data.body_mut().with_config().limit(limit).reader();
                let mut buf = [0; 65536];
                loop {
                    let n = reader.read(&mut buf)?;
                    if n == 0 || tx.send(Packet::Bytes(buf[..n].to_vec())).is_err() {
                        return Ok(());
                    }
                }
            })();
            let _ = tx.send(Packet::Done(result));
        })?;
    loop {
        ensure!(ctrl.ready(), "Stopped");
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Packet::Bytes(bytes)) => consume(&bytes)?,
            Ok(Packet::Done(result)) => return result,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => bail!("Model download interrupted"),
        }
    }
}

pub(crate) fn fetch_controlled(
    source: &str,
    expected: Option<&str>,
    ctrl: &Controls,
    progress: &mut dyn FnMut(String),
) -> Result<PathBuf> {
    ensure!(ctrl.ready(), "Stopped");
    let reference = Reference::parse(source)?;
    let Reference {
        repo,
        revision,
        path,
    } = reference;
    let dir = crate::app_data()?.join("hub");
    crate::create_private_dir(&dir, true)?;
    let key = hex(format!("{repo}@{revision}/{path}").as_bytes());
    let target = dir.join(format!("{key}.onnx"));
    let sidecar = dir.join(format!("{key}.sha256"));
    if let Some(s) = expected {
        check_sha(s)?;
    }
    if target.try_exists()? {
        ensure!(
            fs::symlink_metadata(&target)?.is_file(),
            "Invalid model cache entry"
        );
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
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(format!("{key}.lock")))?;
    lock.try_lock()
        .context("Another window is downloading this model. Retry when it finishes.")?;
    ensure!(
        !target.try_exists()?,
        "Another download just completed. Try again to use the cached model."
    );
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(1200)))
        .timeout_connect(Some(Duration::from_secs(25)))
        .timeout_recv_response(Some(Duration::from_secs(45)))
        .user_agent(concat!(
            env!("CARGO_PKG_NAME"),
            "/",
            env!("CARGO_PKG_VERSION")
        ))
        .build()
        .into();
    progress(format!("Checking {repo} · {path}"));
    let url = format!("https://huggingface.co/api/models/{repo}/revision/{revision}?blobs=true");
    let mut info = Vec::new();
    stream(&agent, url, 12 * 1024 * 1024, ctrl, |bytes| {
        info.extend_from_slice(bytes);
        Ok(())
    })
    .context("Cannot read public model metadata; for gated models, download locally first")?;
    let meta: Meta = serde_json::from_slice(&info)?;
    ensure!(
        meta.sha.len() == 40 && meta.sha.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid Hub revision"
    );
    if revision.len() == 40 && revision.bytes().all(|b| b.is_ascii_hexdigit()) {
        ensure!(
            meta.sha.eq_ignore_ascii_case(&revision),
            "Unexpected Hub revision"
        );
    }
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
    let mut total = 0u64;
    let mut next = 0;
    let mut h = Sha256::new();
    stream(
        &agent,
        data_url,
        file.size.unwrap_or(MAX_BYTES),
        ctrl,
        |bytes| {
            h.update(bytes);
            tmp.write_all(bytes)?;
            total += bytes.len() as u64;
            if total >= next {
                let size = file
                    .size
                    .map(|n| format!(" / {}", n.div_ceil(1 << 20)))
                    .unwrap_or_default();
                progress(format!(
                    "Downloading {repo} · {}{size} MiB",
                    total.div_ceil(1 << 20)
                ));
                next = total + (4 << 20);
            }
            Ok(())
        },
    )
    .context("Downloading Hugging Face weights")?;
    ensure!(ctrl.ready(), "Stopped");
    ensure!(
        total > 0 && file.size.is_none_or(|s| s == total),
        "Truncated model download"
    );
    ensure!(
        hash.eq_ignore_ascii_case(&hex::encode(h.finalize())),
        "Downloaded model checksum mismatch"
    );
    tmp.as_file().sync_all()?;
    let mut checksum = NamedTempFile::new_in(&dir)?;
    checksum.write_all(hash.as_bytes())?;
    checksum.as_file().sync_all()?;
    ensure!(ctrl.ready(), "Stopped");
    checksum.persist(sidecar)?;
    tmp.persist_noclobber(&target)?;
    progress(format!("Verified {repo} · {}", &meta.sha[..10]));
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
    };

    #[test]
    fn stopping_a_stalled_download_does_not_wait_for_the_network() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/model.onnx", listener.local_addr().unwrap());
        let (hold, release) = mpsc::channel::<()>();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            for line in BufReader::new(&socket).lines() {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 32768\r\n\r\n")
                .unwrap();
            socket.write_all(&[42; 8192]).unwrap();
            assert!(release.recv_timeout(Duration::from_secs(10)).is_ok());
        });
        let dir = tempfile::tempdir().unwrap();
        let ctrl = Controls::default();
        let client = ureq::Agent::config_builder().proxy(None).build().into();
        {
            let mut file = NamedTempFile::new_in(dir.path()).unwrap();
            let result = stream(&client, url, MAX_BYTES, &ctrl, |bytes| {
                file.write_all(bytes)?;
                ctrl.cancel();
                Ok(())
            });
            assert_eq!(result.unwrap_err().to_string(), "Stopped");
            assert!(file.as_file().metadata().unwrap().len() > 0);
        }
        assert!(dir.path().read_dir().unwrap().next().is_none());
        hold.send(()).unwrap();
        server.join().unwrap();
    }
}
