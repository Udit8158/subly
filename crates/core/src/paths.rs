//! Where Subly keeps its files.
//!
//! * models + settings: `~/Library/Application Support/Subly`
//! * resumable work:    `~/Library/Caches/Subly`
//!
//! `SUBLY_HOME` moves both under one folder, which the tests use.

use std::path::PathBuf;

#[cfg(not(test))]
fn home_override() -> Option<PathBuf> {
    std::env::var_os("SUBLY_HOME").map(PathBuf::from)
}

/// Unit tests share one throwaway home and never touch the real one.
#[cfg(test)]
fn home_override() -> Option<PathBuf> {
    static HOME: std::sync::LazyLock<tempfile::TempDir> =
        std::sync::LazyLock::new(|| tempfile::tempdir().expect("a temporary folder"));
    Some(HOME.path().into())
}

pub fn data_dir() -> PathBuf {
    home_override()
        .or_else(|| dirs::data_dir().map(|d| d.join("Subly")))
        .unwrap_or_else(|| PathBuf::from(".subly"))
}

pub fn models_dir() -> PathBuf {
    data_dir().join("Models")
}

pub fn settings_file() -> PathBuf {
    data_dir().join("settings.json")
}

pub fn cache_dir() -> PathBuf {
    home_override()
        .map(|d| d.join("cache"))
        .or_else(|| dirs::cache_dir().map(|d| d.join("Subly")))
        .unwrap_or_else(|| PathBuf::from(".subly/cache"))
}
