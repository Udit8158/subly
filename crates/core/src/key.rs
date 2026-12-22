//! The OpenAI key: where it comes from and whether it works.
//!
//! Looked up in this order, so most people never see a key form:
//!
//! 1. the `OPENAI_API_KEY` environment variable (development),
//! 2. the macOS Keychain, under the same entry earlier versions of Subly
//!    used, so an existing key is picked up automatically,
//! 3. a key built into the app at compile time (`SUBLY_OPENAI_API_KEY`).
//!
//! Anyone who has a copy of the app can extract a key that was built in, so
//! only build one into copies you would hand that key to. See docs/BUILDING.md.

use std::io::Write;
#[cfg(target_os = "macos")]
use std::process::{Command, Stdio};

use crate::event::{ErrorKind, UserError};

const SERVICE: &str = "subly";
const ACCOUNT: &str = "openai-api-key";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySource {
    Environment,
    Keychain,
    BuiltIn,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey {
    pub secret: String,
    pub source: KeySource,
}

impl ApiKey {
    /// Safe to show: "sk-…a1b2".
    pub fn masked(&self) -> String {
        let tail: Vec<char> = self.secret.chars().rev().take(4).collect();
        format!("sk-…{}", tail.into_iter().rev().collect::<String>())
    }
}

// Never let the secret end up in a log through {:?}.
impl std::fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ApiKey({}, {:?})", self.masked(), self.source)
    }
}

pub fn load() -> Option<ApiKey> {
    let found = |secret: String, source| {
        let secret = secret.trim().to_string();
        (!secret.is_empty()).then_some(ApiKey { secret, source })
    };
    std::env::var("OPENAI_API_KEY")
        .ok()
        .and_then(|k| found(k, KeySource::Environment))
        .or_else(|| keychain_read().and_then(|k| found(k, KeySource::Keychain)))
        .or_else(|| {
            option_env!("SUBLY_OPENAI_API_KEY").and_then(|k| found(k.into(), KeySource::BuiltIn))
        })
}

/// Save the user's own key. It replaces any earlier one.
pub fn store(secret: &str) -> Result<(), UserError> {
    let secret = secret.trim();
    if !looks_valid(secret) {
        return Err(UserError::new(
            ErrorKind::Key,
            "That doesn't look like an OpenAI key.",
            "Keys start with “sk-”. Copy the whole key and paste it again.",
        ));
    }
    keychain_write(secret).map_err(|e| {
        UserError::new(
            ErrorKind::Key,
            "Couldn't save the key to your Keychain.",
            "Unlock the login keychain in Keychain Access and try again.",
        )
        .with_detail(e)
    })
}

/// Shape check only. It also keeps quotes and newlines out of the command
/// that stores the key.
pub fn looks_valid(secret: &str) -> bool {
    secret.starts_with("sk-")
        && secret.len() >= 20
        && secret.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Ask OpenAI whether the key works. Costs nothing.
pub fn verify(secret: &str) -> Result<(), UserError> {
    let url = format!("{}/models", crate::translate::api_base());
    match crate::net::agent()
        .get(&url)
        .header("Authorization", format!("Bearer {}", secret.trim()))
        .call()
    {
        Ok(_) => Ok(()),
        Err(ureq::Error::StatusCode(401)) => Err(UserError::new(
            ErrorKind::Key,
            "OpenAI didn't accept this key.",
            "Check that you copied all of it, or create a new one at platform.openai.com/api-keys.",
        )),
        // Keys can be limited to certain endpoints. This one is real, it just
        // may not list models, so let the first translation decide.
        Err(ureq::Error::StatusCode(_)) => Ok(()),
        Err(e) => Err(UserError::new(
            ErrorKind::Network,
            "Couldn't reach OpenAI to check the key.",
            "Check your internet connection and try again.",
        )
        .with_detail(e.to_string())),
    }
}

// The `security` tool is used rather than the Keychain API because the entry's
// access list already trusts it: no password prompt, for old keys or new.
#[cfg(target_os = "macos")]
fn keychain_read() -> Option<String> {
    let out = Command::new("/usr/bin/security")
        .args(["find-generic-password", "-s", SERVICE, "-a", ACCOUNT, "-w"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(target_os = "macos")]
fn keychain_write(secret: &str) -> Result<(), String> {
    // Interactive mode takes the command on stdin, which keeps the key out of
    // the process list.
    let mut child = Command::new("/usr/bin/security")
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let line = format!("add-generic-password -U -s {SERVICE} -a {ACCOUNT} -w {secret}\n");
    child
        .stdin
        .take()
        .expect("stdin is piped")
        .write_all(line.as_bytes())
        .map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    // `security -i` exits 0 even when the command inside it failed.
    match keychain_read() {
        Some(saved) if saved.trim() == secret => Ok(()),
        _ => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
    }
}

// Development builds on other systems keep the key in a private file.
#[cfg(not(target_os = "macos"))]
fn dev_file() -> std::path::PathBuf {
    crate::paths::data_dir().join(format!("{SERVICE}-{ACCOUNT}"))
}

#[cfg(not(target_os = "macos"))]
fn keychain_read() -> Option<String> {
    std::fs::read_to_string(dev_file()).ok()
}

#[cfg(not(target_os = "macos"))]
fn keychain_write(secret: &str) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::create_dir_all(crate::paths::data_dir()).map_err(|e| e.to_string())?;
    std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(dev_file())
        .and_then(|mut f| f.write_all(secret.as_bytes()))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_key_shaped_text_is_accepted() {
        assert!(looks_valid("sk-proj-abcDEF_123456789012345"));
        assert!(!looks_valid("hello"));
        assert!(!looks_valid("sk-short"));
        assert!(!looks_valid("sk-abcdefghijklmnop\nqrstuv -w x"));
    }

    #[test]
    fn the_secret_never_shows_in_debug_output() {
        let key = ApiKey { secret: "sk-proj-SECRETSECRET1234".into(), source: KeySource::Keychain };
        let shown = format!("{key:?}");
        assert!(!shown.contains("SECRET"));
        assert!(shown.contains("1234"));
    }
}
