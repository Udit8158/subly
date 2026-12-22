//! Keeping the app itself up to date.
//!
//! GitHub knows the newest release and the checksum of its `Subly.dmg`. The
//! file is downloaded, checked, and copied next to the running app; then the
//! two change places. If anything goes wrong before that last moment, the old
//! app is still there, untouched.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::event::{ErrorKind, UserError};
use crate::{net, paths};

const LATEST: &str = "https://api.github.com/repos/Udit8158/subly/releases/latest";
pub const DOWNLOAD_PAGE: &str = "https://github.com/Udit8158/subly/releases/latest";
const FILE: &str = "Subly.dmg";
const BUNDLE_ID: &str = "app.subly.desktop";

/// A release newer than this app.
#[derive(Debug, Clone, PartialEq)]
pub struct Update {
    pub version: String,
    url: String,
    bytes: u64,
    sha256: String,
}

/// This app's version. Tests pretend to be an older one.
pub fn current_version() -> String {
    std::env::var("SUBLY_PRETEND_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").into())
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
}

/// Ask GitHub whether there is something newer.
pub fn check() -> Result<Option<Update>, UserError> {
    let url = std::env::var("SUBLY_UPDATE_URL").unwrap_or_else(|_| LATEST.into());
    check_at(&url, &current_version())
}

fn check_at(url: &str, current: &str) -> Result<Option<Update>, UserError> {
    let failed = |detail: String| {
        UserError::new(
            ErrorKind::Network,
            "Couldn't check for a new version.",
            "Check your internet connection and try again.",
        )
        .with_detail(detail)
    };
    let text = net::agent()
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .and_then(|mut response| response.body_mut().read_to_string())
        .map_err(|e| failed(e.to_string()))?;
    let release: Release = serde_json::from_str(&text).map_err(|e| failed(e.to_string()))?;
    Ok(newer(release, current))
}

/// `None` as well while a new release is still being built and has no file yet.
fn newer(release: Release, current: &str) -> Option<Update> {
    let version = release.tag_name.trim_start_matches('v').to_string();
    if parts(&version)? <= parts(current)? {
        return None;
    }
    let asset = release.assets.into_iter().find(|a| a.name == FILE)?;
    let sha256 = asset.digest?.strip_prefix("sha256:")?.to_string();
    Some(Update { version, url: asset.browser_download_url, bytes: asset.size, sha256 })
}

/// "3.10.2" as numbers, so that 3.10 comes after 3.9.
fn parts(version: &str) -> Option<[u32; 3]> {
    let mut numbers = version.split('.').map(|n| n.parse().ok());
    let parts = [numbers.next()??, numbers.next()??, numbers.next()??];
    numbers.next().is_none().then_some(parts)
}

/// Where a downloaded release is kept.
pub fn downloaded_file() -> PathBuf {
    paths::cache_dir().join("update").join(FILE)
}

/// Download the release and make sure it arrived intact. `on_progress` gets
/// how much is there, from 0 to 1.
pub fn download(update: &Update, mut on_progress: impl FnMut(f32)) -> Result<PathBuf, UserError> {
    let file = downloaded_file();
    let disk = |e| UserError::disk("Couldn't save the update.", e);
    let network = |detail: String| {
        UserError::new(
            ErrorKind::Network,
            "The update couldn't be downloaded.",
            "Check your internet connection and try again.",
        )
        .with_detail(detail)
    };

    let response = net::agent().get(&update.url).call().map_err(|e| network(e.to_string()))?;
    // One byte more than expected is enough to notice that it's too long.
    let mut body = response.into_body().into_reader().take(update.bytes + 1);
    let mut data = Vec::with_capacity(update.bytes.min(100_000_000) as usize);
    let mut buffer = vec![0; 128 * 1024];
    loop {
        match body.read(&mut buffer).map_err(|e| network(e.to_string()))? {
            0 => break,
            n => data.extend_from_slice(&buffer[..n]),
        }
        on_progress((data.len() as f64 / update.bytes.max(1) as f64).min(1.0) as f32);
    }
    let actual = format!("{:x}", Sha256::digest(&data));
    if actual != update.sha256 {
        return Err(network(format!("sha256 {actual}, expected {}", update.sha256)));
    }
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder).map_err(disk)?;
    }
    fs::write(&file, &data).map_err(disk)?;
    Ok(file)
}

/// The `Subly.app` this program runs from. `None` during development.
pub fn running_app() -> Option<PathBuf> {
    let program = std::env::current_exe().ok()?;
    let app = program.ancestors().nth(3)?;
    app.extension().is_some_and(|e| e == "app").then(|| app.to_path_buf())
}

/// Put the downloaded version in the place of the app that is running.
pub fn install_over_this_app(dmg: &Path, update: &Update) -> Result<(), UserError> {
    let app =
        running_app().ok_or_else(|| couldnt_replace("this isn't running from an app".into()))?;
    install(dmg, &app, &update.version)?;
    let _ = fs::remove_file(dmg);
    Ok(())
}

/// Put the version in `dmg` in the place of `app`.
pub fn install(dmg: &Path, app: &Path, version: &str) -> Result<(), UserError> {
    replace(dmg, app, version).map_err(couldnt_replace)
}

fn couldnt_replace(detail: String) -> UserError {
    UserError::new(
        ErrorKind::Disk,
        "Subly couldn't replace itself.",
        "The new version is downloaded. Open it and drag Subly onto Applications to finish.",
    )
    .with_detail(detail)
}

fn replace(dmg: &Path, app: &Path, version: &str) -> Result<(), String> {
    // An app opened straight from a disk image or the Downloads folder runs
    // from a read-only place, and replacing that would achieve nothing.
    if app.components().any(|c| c.as_os_str() == "AppTranslocation") {
        return Err("Subly isn't in the Applications folder".into());
    }
    let folder = app.parent().ok_or("the app has no folder")?;
    let new = folder.join(".Subly-new.app");
    let old = folder.join(".Subly-old.app");
    for leftover in [&new, &old] {
        remove(leftover)?;
    }

    let result = unpack(dmg, &new, version).and_then(|()| {
        let step = |e: std::io::Error| e.to_string();
        fs::rename(app, &old).map_err(step)?;
        fs::rename(&new, app).map_err(|e| {
            let _ = fs::rename(&old, app);
            step(e)
        })
    });
    let _ = remove(&new);
    if app.exists() {
        let _ = remove(&old);
    }
    result
}

fn remove(app: &Path) -> Result<(), String> {
    match fs::remove_dir_all(app) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// Copy the app out of the disk image and make sure it is what we expect.
fn unpack(dmg: &Path, to: &Path, version: &str) -> Result<(), String> {
    let mount = dmg.with_extension("mount");
    fs::create_dir_all(&mount).map_err(|e| e.to_string())?;
    let _ = run(Command::new("/usr/bin/hdiutil").arg("detach").arg(&mount).arg("-force"));
    run(Command::new("/usr/bin/hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-mountpoint"])
        .arg(&mount)
        .arg(dmg))?;
    let copied = run(Command::new("/usr/bin/ditto").arg(mount.join("Subly.app")).arg(to));
    let _ = run(Command::new("/usr/bin/hdiutil").arg("detach").arg(&mount).arg("-force"));
    copied?;

    run(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(to))?;
    for (key, expected) in
        [("CFBundleIdentifier", BUNDLE_ID), ("CFBundleShortVersionString", version)]
    {
        let found = run(Command::new("/usr/bin/plutil")
            .args(["-extract", key, "raw", "-o", "-"])
            .arg(to.join("Contents/Info.plist")))?;
        if found.trim() != expected {
            return Err(format!("{key} is {}, not {expected}", found.trim()));
        }
    }
    Ok(())
}

fn run(command: &mut Command) -> Result<String, String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let out = command.output().map_err(|e| format!("{name}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!("{name}: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// Open `app` as soon as this program has ended.
pub fn reopen_after_exit(app: &Path) -> std::io::Result<()> {
    Command::new("/bin/sh")
        .args([
            "-c",
            r#"while kill -0 "$1" 2>/dev/null; do sleep 0.1; done; exec /usr/bin/open "$2""#,
            "sh",
        ])
        .arg(std::process::id().to_string())
        .arg(app)
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::test_server::{serve, Reply};

    fn release(tag: &str, asset: &str) -> Release {
        serde_json::from_str(&format!(r#"{{"tag_name": "{tag}", "assets": [{asset}]}}"#)).unwrap()
    }

    const DMG: &str = r#"{"name": "Subly.dmg", "size": 7, "digest": "sha256:abc", "browser_download_url": "https://x/Subly.dmg"}"#;

    #[test]
    fn only_a_newer_version_counts() {
        let offered = |tag, current| newer(release(tag, DMG), current).map(|u| u.version);
        assert_eq!(offered("v3.1.0", "3.0.0").as_deref(), Some("3.1.0"));
        assert_eq!(offered("v3.10.0", "3.9.4").as_deref(), Some("3.10.0"));
        assert_eq!(offered("v3.1.0", "3.1.0"), None);
        assert_eq!(offered("v3.0.9", "3.1.0"), None);
        assert_eq!(offered("nightly", "3.1.0"), None);
        assert_eq!(offered("v4.0.0-beta", "3.1.0"), None);
    }

    #[test]
    fn a_release_that_is_still_being_built_is_not_offered() {
        assert_eq!(newer(release("v9.0.0", ""), "3.0.0"), None);
        let unchecked = DMG.replace(r#""sha256:abc""#, "null");
        assert_eq!(newer(release("v9.0.0", &unchecked), "3.0.0"), None);
    }

    #[test]
    fn asks_and_downloads() {
        let data = b"the new Subly".to_vec();
        let sha256 = format!("{:x}", Sha256::digest(&data));
        let file = serve(move |_, _| Reply::ok(data.clone()));
        let answer = format!(
            r#"{{"tag_name": "v3.2.0", "assets": [{{"name": "Subly.dmg", "size": 13, "digest": "sha256:{sha256}", "browser_download_url": "{}/Subly.dmg"}}]}}"#,
            file.url
        );
        let github = serve(move |_, _| Reply::ok(answer.clone()));

        assert_eq!(check_at(&github.url, "3.2.0").unwrap(), None);
        let update = check_at(&github.url, "3.1.0").unwrap().unwrap();
        let mut last = 0.0;
        let saved = download(&update, |p| last = p).unwrap();
        assert_eq!(fs::read(saved).unwrap(), b"the new Subly");
        assert_eq!(last, 1.0);

        // One wrong byte, or a file that keeps going, is refused.
        let damaged = Update { sha256: "0".repeat(64), ..update.clone() };
        assert_eq!(download(&damaged, |_| {}).unwrap_err().kind, ErrorKind::Network);
        let shorter = Update { bytes: 5, ..update };
        assert_eq!(download(&shorter, |_| {}).unwrap_err().kind, ErrorKind::Network);
    }

    #[test]
    fn no_connection_is_an_error_not_a_crash() {
        assert!(check_at("http://127.0.0.1:9", "3.0.0").is_err());
        let broken = serve(|_, _| Reply::ok("<html>"));
        assert!(check_at(&broken.url, "3.0.0").is_err());
    }

    #[test]
    fn a_failed_update_leaves_the_old_app_alone() {
        let folder = tempfile::tempdir().unwrap();
        let app = folder.path().join("Subly.app");
        fs::create_dir_all(app.join("Contents")).unwrap();
        fs::write(app.join("Contents/old"), "still here").unwrap();
        let dmg = folder.path().join("Subly.dmg");
        fs::write(&dmg, "not a disk image").unwrap();
        assert!(install(&dmg, &app, "9.9.9").is_err());
        assert_eq!(fs::read_to_string(app.join("Contents/old")).unwrap(), "still here");
        assert!(!folder.path().join(".Subly-new.app").exists());
        assert!(!folder.path().join(".Subly-old.app").exists());
    }
}
