//! The speech models a user can pick from, and downloading them.
//!
//! All of them are OpenAI Whisper weights in whisper.cpp's quantised format:
//! about a third of the size of the originals on disk and in memory, for a
//! difference in accuracy that is hard to hear.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::event::{ErrorKind, UserError};
use crate::paths;
use crate::system::SystemInfo;

const REPO: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelId {
    LargeV3,
    Turbo,
    Medium,
    Small,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelSpec {
    pub id: ModelId,
    /// Name shown in the picker.
    pub name: &'static str,
    /// One plain sentence on when to choose it.
    pub tagline: &'static str,
    pub file: &'static str,
    /// Download size.
    pub bytes: u64,
    pub sha256: &'static str,
    /// Rough memory use while listening.
    pub ram_mb: u32,
    /// 1–5, for the picker's meters. Relative to the other models here.
    pub accuracy: u8,
    pub speed: u8,
}

static CATALOG: [ModelSpec; 4] = [
    ModelSpec {
        id: ModelId::LargeV3,
        name: "Large",
        tagline: "The most accurate. Worth the wait for anything you care about.",
        file: "ggml-large-v3-q5_0.bin",
        bytes: 1_081_140_203,
        sha256: "d75795ecff3f83b5faa89d1900604ad8c780abd5739fae406de19f23ecd98ad1",
        ram_mb: 1900,
        accuracy: 5,
        speed: 2,
    },
    ModelSpec {
        id: ModelId::Turbo,
        name: "Turbo",
        tagline: "Nearly as accurate as Large and several times faster.",
        file: "ggml-large-v3-turbo-q5_0.bin",
        bytes: 574_041_195,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
        ram_mb: 1100,
        accuracy: 4,
        speed: 4,
    },
    ModelSpec {
        id: ModelId::Medium,
        name: "Medium",
        tagline: "An older mid-size model. Turbo is usually the better pick.",
        file: "ggml-medium-q5_0.bin",
        bytes: 539_212_467,
        sha256: "19fea4b380c3a618ec4723c3eef2eb785ffba0d0538cf43f8f235e7b3b34220f",
        ram_mb: 1000,
        accuracy: 3,
        speed: 3,
    },
    ModelSpec {
        id: ModelId::Small,
        name: "Small",
        tagline: "A quick rough draft, or a Mac that is short on space.",
        file: "ggml-small-q5_1.bin",
        bytes: 190_085_487,
        sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
        ram_mb: 500,
        accuracy: 2,
        speed: 5,
    },
];

pub fn catalog() -> &'static [ModelSpec] {
    &CATALOG
}

impl ModelId {
    pub fn spec(self) -> &'static ModelSpec {
        CATALOG.iter().find(|m| m.id == self).expect("every ModelId is in the catalog")
    }

    pub fn path(self) -> PathBuf {
        paths::models_dir().join(self.spec().file)
    }

    pub fn is_installed(self) -> bool {
        // A finished download is renamed into place only after its checksum
        // matched, so the size check just guards against outside meddling.
        fs::metadata(self.path()).is_ok_and(|m| m.len() == self.spec().bytes)
    }

    pub fn remove(self) -> std::io::Result<()> {
        let _ = fs::remove_file(partial_path(&self.path()));
        match fs::remove_file(self.path()) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }
}

/// Large when there is memory to spare, Turbo on an 8 GB Mac.
pub fn recommended(system: &SystemInfo) -> ModelId {
    if system.ram_gb >= 12.0 {
        ModelId::LargeV3
    } else {
        ModelId::Turbo
    }
}

fn partial_path(path: &Path) -> PathBuf {
    path.with_extension("bin.part")
}

/// Progress of a model download.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Download {
    pub done: u64,
    pub total: u64,
    pub bytes_per_second: f64,
}

/// Download a model, resuming a partial file, and verify its checksum.
///
/// `on_progress` is called a few times a second. Setting `cancel` stops the
/// download and keeps what arrived so far for next time.
pub fn download(
    id: ModelId,
    cancel: &AtomicBool,
    on_progress: impl FnMut(Download),
) -> Result<PathBuf, UserError> {
    download_until(id, &|| cancel.load(Ordering::Relaxed), on_progress)
}

pub(crate) fn download_until(
    id: ModelId,
    cancelled: &dyn Fn() -> bool,
    on_progress: impl FnMut(Download),
) -> Result<PathBuf, UserError> {
    let spec = id.spec();
    let base = std::env::var("SUBLY_MODEL_BASE_URL").unwrap_or_else(|_| REPO.into());
    let url = format!("{base}/{}", spec.file);
    fetch(&url, &id.path(), spec.bytes, spec.sha256, cancelled, on_progress)
}

fn fetch(
    url: &str,
    dest: &Path,
    bytes: u64,
    sha256: &str,
    cancelled: &dyn Fn() -> bool,
    mut on_progress: impl FnMut(Download),
) -> Result<PathBuf, UserError> {
    let disk = |e: std::io::Error| UserError::disk("Couldn't save the speech model.", e);
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir).map_err(disk)?;
    }
    let part = partial_path(dest);

    // Re-hash what is already there so the final checksum covers every byte.
    let mut hasher = Sha256::new();
    let mut done = 0u64;
    if let Ok(mut existing) = File::open(&part) {
        if existing.metadata().map_err(disk)?.len() <= bytes {
            let mut buf = vec![0u8; 1 << 20];
            loop {
                if cancelled() {
                    return Err(UserError::cancelled());
                }
                let n = existing.read(&mut buf).map_err(disk)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
                done += n as u64;
            }
        }
    }

    let free = crate::system::free_disk_bytes(dest.parent().unwrap_or(dest));
    if free.is_some_and(|free| free < bytes - done + 200_000_000) {
        return Err(UserError::new(
            ErrorKind::Disk,
            "Not enough free space for this speech model.",
            format!(
                "It needs {:.1} GB. Free up some space, or choose a smaller model.",
                bytes as f64 / 1e9
            ),
        ));
    }

    let mut attempt = 0;
    while done < bytes {
        match fetch_from(url, &part, done, bytes, &mut hasher, cancelled, &mut on_progress) {
            Ok(total) => done = total,
            Err(Interrupted { at, error }) => {
                if cancelled() {
                    return Err(UserError::cancelled());
                }
                if let Some(fatal) = error.fatal {
                    return Err(fatal);
                }
                // Progress resets the patience: a flaky connection that keeps
                // moving should finish, a dead one should give up.
                attempt = if at > done { 0 } else { attempt + 1 };
                done = at;
                if attempt >= 5 {
                    return Err(UserError::new(
                        ErrorKind::Network,
                        "The speech model download stopped.",
                        "Check your internet connection and try again. It continues from where it left off.",
                    )
                    .with_detail(error.message));
                }
                if attempt > 0 {
                    std::thread::sleep(Duration::from_secs(1 << attempt));
                }
            }
        }
    }

    let actual = format!("{:x}", hasher.finalize());
    if actual != sha256 {
        let _ = fs::remove_file(&part);
        return Err(UserError::new(
            ErrorKind::Network,
            "The speech model arrived damaged.",
            "The incomplete file was removed. Please download it again.",
        )
        .with_detail(format!("sha256 {actual}, expected {sha256}")));
    }
    fs::rename(&part, dest).map_err(disk)?;
    Ok(dest.to_path_buf())
}

struct FetchError {
    message: String,
    fatal: Option<UserError>,
}

struct Interrupted {
    at: u64,
    error: FetchError,
}

fn fetch_from(
    url: &str,
    part: &Path,
    start: u64,
    total: u64,
    hasher: &mut Sha256,
    cancelled: &dyn Fn() -> bool,
    on_progress: &mut impl FnMut(Download),
) -> Result<u64, Interrupted> {
    let mut at = start;
    let soft = |at, message: String| Interrupted { at, error: FetchError { message, fatal: None } };
    let hard = |at, fatal: UserError| Interrupted {
        at,
        error: FetchError { message: String::new(), fatal: Some(fatal) },
    };

    // Without a limit, a connection that goes quiet would hang forever. A slow
    // but moving one just reconnects and carries on every half minute.
    let mut request = crate::net::agent()
        .get(url)
        .config()
        .timeout_recv_body(Some(Duration::from_secs(30)))
        .build();
    if start > 0 {
        request = request.header("Range", format!("bytes={start}-"));
    }
    let response = match request.call() {
        Ok(r) => r,
        Err(ureq::Error::StatusCode(code)) if (400..500).contains(&code) && code != 429 => {
            return Err(hard(
                at,
                UserError::new(
                    ErrorKind::Network,
                    "The speech model couldn't be downloaded.",
                    "The download server refused the request. Try again later.",
                )
                .with_detail(format!("HTTP {code} from {url}")),
            ));
        }
        Err(e) => return Err(soft(at, e.to_string())),
    };

    // A server that ignores Range starts over, so we have to as well.
    let resumed = response.status().as_u16() == 206;
    if start > 0 && !resumed {
        *hasher = Sha256::new();
        at = 0;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .append(at > 0)
        .truncate(at == 0)
        .open(part)
        .map_err(|e| hard(at, UserError::disk("Couldn't save the speech model.", e)))?;

    let mut body = response.into_body().into_reader();
    let mut buf = vec![0u8; 256 * 1024];
    let (begin, begin_at) = (Instant::now(), at);
    let mut last_report: Option<Instant> = None;
    loop {
        if cancelled() {
            return Err(soft(at, "cancelled".into()));
        }
        let n = body.read(&mut buf).map_err(|e| soft(at, e.to_string()))?;
        if n == 0 {
            break;
        }
        if at + n as u64 > total {
            return Err(hard(
                at,
                UserError::new(
                    ErrorKind::Network,
                    "The speech model has changed on the server.",
                    "Please update Subly to the latest version.",
                ),
            ));
        }
        file.write_all(&buf[..n])
            .map_err(|e| hard(at, UserError::disk("Couldn't save the speech model.", e)))?;
        hasher.update(&buf[..n]);
        at += n as u64;
        if last_report.is_none_or(|t| t.elapsed() > Duration::from_millis(200)) || at == total {
            last_report = Some(Instant::now());
            on_progress(Download {
                done: at,
                total,
                bytes_per_second: (at - begin_at) as f64 / begin.elapsed().as_secs_f64().max(0.05),
            });
        }
    }
    if at < total {
        return Err(soft(at, "the connection closed early".into()));
    }
    Ok(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::test_server::{serve, Reply};

    fn sha(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    fn run(url: &str, dest: &Path, body: &[u8]) -> Result<PathBuf, UserError> {
        fetch(url, dest, body.len() as u64, &sha(body), &|| false, |_| {})
    }

    #[test]
    fn an_interrupted_download_continues_where_it_stopped() {
        let body: Vec<u8> = (0..300_000u32).map(|i| (i * 7) as u8).collect();
        let all = body.clone();
        let server = serve(move |request, n| {
            let from: usize = request
                .header("range")
                .and_then(|r| r.strip_prefix("bytes=")?.strip_suffix('-')?.parse().ok())
                .unwrap_or(0);
            // The first connection drops half way through.
            let send = if n == 0 { &all[from..150_000] } else { &all[from..] };
            Reply {
                status: if from > 0 { 206 } else { 200 },
                headers: vec![],
                length: Some(all.len() - from),
                body: send.to_vec(),
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("model.bin");
        run(&server.url, &dest, &body).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), body);
        let requests = server.requests();
        assert!(requests.len() >= 2);
        let resumed_at = requests[1].header("range").unwrap();
        assert!(resumed_at.starts_with("bytes=") && resumed_at != "bytes=0-", "{resumed_at}");
        assert!(!partial_path(&dest).exists());
    }

    #[test]
    fn a_damaged_download_is_thrown_away() {
        let server = serve(|_, _| Reply::ok(vec![1u8; 1000]));
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("model.bin");
        let error = run(&server.url, &dest, &[2u8; 1000]).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Network);
        assert!(!dest.exists() && !partial_path(&dest).exists());
    }

    #[test]
    fn stopping_keeps_what_has_arrived() {
        let body = vec![3u8; 2_000_000];
        let all = body.clone();
        let server = serve(move |_, _| Reply::ok(all.clone()));
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("model.bin");
        let seen = std::cell::Cell::new(false);
        let error =
            fetch(&server.url, &dest, body.len() as u64, &sha(&body), &|| seen.get(), |_| {
                seen.set(true)
            })
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Cancelled);
        assert!(fs::metadata(partial_path(&dest)).unwrap().len() > 0);
        run(&server.url, &dest, &body).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), body);
    }

    #[test]
    fn a_missing_file_fails_at_once() {
        let server = serve(|_, _| Reply::status(404, "gone"));
        let dir = tempfile::tempdir().unwrap();
        let error = run(&server.url, &dir.path().join("model.bin"), &[0u8; 10]).unwrap_err();
        assert!(error.detail.contains("404"), "{error}");
        assert_eq!(server.requests().len(), 1);
    }
}
