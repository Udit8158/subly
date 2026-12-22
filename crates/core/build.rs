//! Whisper's Metal code asks "is this macOS 15 or newer?". The function that
//! answers is in clang's own runtime library, which clang links by default and
//! Rust leaves out. Without it the Mac app doesn't link.

use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let folder = Command::new("clang")
        .arg("-print-resource-dir")
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|dir| Path::new(dir.trim()).join("lib/darwin"))
        .filter(|dir| dir.join("libclang_rt.osx.a").is_file());
    match folder {
        Some(dir) => {
            println!("cargo:rustc-link-search=native={}", dir.display());
            println!("cargo:rustc-link-lib=clang_rt.osx");
        }
        None => println!(
            "cargo:warning=clang's runtime library wasn't found. If linking fails, install the \
             Xcode command line tools with: xcode-select --install"
        ),
    }
}
