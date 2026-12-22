//! Small favours asked of the operating system.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

const OPEN: &str = if cfg!(target_os = "macos") { "/usr/bin/open" } else { "xdg-open" };

/// Reap the helper on its own thread so it never lingers as a zombie.
fn run(mut command: Command) {
    match command.stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => eprintln!("couldn't run {command:?}: {e}"),
    }
}

/// Open a file with its usual app, or a web page in the browser.
pub fn open(target: impl AsRef<std::ffi::OsStr>) {
    let mut command = Command::new(OPEN);
    command.arg(target);
    run(command);
}

pub fn show_in_finder(path: &Path) {
    let mut command = Command::new(OPEN);
    if cfg!(target_os = "macos") {
        command.arg("-R").arg(path);
    } else {
        command.arg(path.parent().unwrap_or(path));
    }
    run(command);
}

pub fn copy(text: &str) {
    let mut command = if cfg!(target_os = "macos") {
        Command::new("/usr/bin/pbcopy")
    } else {
        let mut c = Command::new("xclip");
        c.args(["-selection", "clipboard"]);
        c
    };
    // Without this pbcopy reads the text as Mac Roman in a Finder launch.
    command.env("LANG", "en_US.UTF-8").stdin(Stdio::piped());
    if let Ok(mut child) = command.spawn() {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        std::thread::spawn(move || child.wait());
    }
}
