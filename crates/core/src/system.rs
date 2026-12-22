//! What this Mac has, and whether it is ready to run.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, PartialEq)]
pub struct SystemInfo {
    /// "Apple M1"
    pub chip: String,
    pub ram_gb: f64,
    pub free_disk_gb: f64,
    /// The ffmpeg inside the app starts.
    pub audio_reader: bool,
}

impl SystemInfo {
    pub fn detect() -> Self {
        Self {
            chip: chip_name(),
            ram_gb: total_ram_bytes() as f64 / (1u64 << 30) as f64,
            free_disk_gb: free_disk_bytes(&crate::paths::data_dir()).unwrap_or(0) as f64 / 1e9,
            audio_reader: crate::audio::works(),
        }
    }
}

#[cfg(target_os = "macos")]
fn sysctl(name: &str) -> Option<String> {
    let out = Command::new("/usr/sbin/sysctl").args(["-n", name]).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!text.is_empty()).then_some(text)
}

#[cfg(target_os = "macos")]
fn chip_name() -> String {
    sysctl("machdep.cpu.brand_string").unwrap_or_else(|| "Mac".into())
}

#[cfg(target_os = "macos")]
fn total_ram_bytes() -> u64 {
    sysctl("hw.memsize").and_then(|s| s.parse().ok()).unwrap_or(0)
}

/// Fast cores only: whisper.cpp slows down when it waits on efficiency cores.
#[cfg(target_os = "macos")]
pub fn worker_threads() -> i32 {
    sysctl("hw.perflevel0.physicalcpu").and_then(|s| s.parse().ok()).unwrap_or(4).clamp(1, 8)
}

#[cfg(not(target_os = "macos"))]
fn chip_name() -> String {
    std::env::var("SUBLY_FAKE_CHIP").unwrap_or_else(|_| "Development machine".into())
}

#[cfg(not(target_os = "macos"))]
fn total_ram_bytes() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|s| s.lines().next()?.split_whitespace().nth(1)?.parse::<u64>().ok())
        .unwrap_or(0)
        * 1024
}

#[cfg(not(target_os = "macos"))]
pub fn worker_threads() -> i32 {
    std::thread::available_parallelism().map_or(4, |n| n.get() as i32).clamp(1, 8)
}

/// Free space on the disk that holds `path` (or its closest existing parent).
pub fn free_disk_bytes(path: &Path) -> Option<u64> {
    let existing = path.ancestors().find(|p| p.exists())?;
    let c_path = CString::new(existing.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs only writes to the struct we hand it.
    unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(c_path.as_ptr(), &mut stat) == 0)
            .then(|| stat.f_bavail as u64 * stat.f_frsize as u64)
    }
}

/// Memory this process uses right now, including GPU buffers on macOS.
#[cfg(target_os = "macos")]
pub fn memory_mb() -> u32 {
    // SAFETY: proc_pid_rusage fills in the struct for the flavour we ask for.
    unsafe {
        let mut info: libc::rusage_info_v2 = std::mem::zeroed();
        let ok = libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V2,
            (&mut info as *mut libc::rusage_info_v2).cast(),
        );
        if ok == 0 {
            (info.ri_phys_footprint >> 20) as u32
        } else {
            0
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn memory_mb() -> u32 {
    std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|s| s.split_whitespace().nth(1)?.parse::<u64>().ok())
        .map_or(0, |pages| ((pages * 4096) >> 20) as u32)
}

/// Keeps the Mac awake while a job runs. Sleep resumes when this is dropped.
pub struct StayAwake(Option<std::process::Child>);

impl StayAwake {
    pub fn new() -> Self {
        if !cfg!(target_os = "macos") {
            return Self(None);
        }
        // -w ties it to our process, so it can't outlive a crash.
        let pid = std::process::id().to_string();
        Self(Command::new("/usr/bin/caffeinate").args(["-i", "-w", &pid]).spawn().ok())
    }
}

impl Default for StayAwake {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for StayAwake {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
