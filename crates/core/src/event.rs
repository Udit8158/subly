//! What the engine reports while it works.

use std::path::PathBuf;

/// One subtitle line. Times are seconds from the start of the video.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub ja: String,
    /// `None` until it has been translated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub en: Option<String>,
}

/// A stretch of time, in seconds from the start of the video.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Span {
    pub start: f64,
    pub end: f64,
}

impl Span {
    pub fn new(start: f64, end: f64) -> Self {
        Self { start, end }
    }
    pub fn seconds(&self) -> f64 {
        (self.end - self.start).max(0.0)
    }
}

/// Events arrive in order. Chunks are identified by their position, from 0.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The file opened and has a usable audio track.
    Opened {
        duration: f64,
        audio: String,
    },
    /// Reading through the audio. `waveform` has one 0–1 peak per bucket over
    /// the whole video; buckets that haven't been read yet are 0.
    Scanning {
        fraction: f32,
        waveform: Vec<f32>,
    },
    /// The audio has been divided up. Every cut is at a quiet moment.
    Planned {
        chunks: Vec<Span>,
        waveform: Vec<f32>,
    },

    /// The chosen speech model isn't on this Mac yet, so it is being fetched.
    ModelDownload {
        done: u64,
        total: u64,
        bytes_per_second: f64,
    },
    ModelLoading,
    ModelReady {
        seconds: f64,
        device: String,
    },

    /// Voice detection finished for a chunk. Empty `speech` = nothing to hear.
    SpeechFound {
        chunk: usize,
        speech: Vec<Span>,
    },
    ListenStarted {
        chunk: usize,
    },
    /// `cues` are new lines since the previous event for this chunk.
    Listening {
        chunk: usize,
        fraction: f32,
        cues: Vec<Cue>,
    },
    /// Replaces the provisional lines with the cleaned-up ones.
    Listened {
        chunk: usize,
        cues: Vec<Cue>,
        seconds: f64,
        cached: bool,
    },

    TranslateStarted {
        chunk: usize,
    },
    /// `first` is the position in the chunk's cues that `lines` starts at.
    Translating {
        chunk: usize,
        first: usize,
        lines: Vec<String>,
    },
    Translated {
        chunk: usize,
        seconds: f64,
        cached: bool,
    },

    /// Memory in use by the app right now, and translation cost so far.
    Usage {
        memory_mb: u32,
        cost_usd: f64,
    },
    /// Something worth telling the user that doesn't stop the job.
    Notice(String),

    Saving,
    Finished {
        files: Vec<PathBuf>,
        lines: usize,
        seconds: f64,
    },
    /// Stopped by the user. Everything finished so far is kept.
    Paused,
    Failed(UserError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// The file can't be read, or has no sound.
    Media,
    /// No key, or OpenAI rejected it. The UI offers the key form.
    Key,
    /// The OpenAI account has no credit left.
    Billing,
    Network,
    Disk,
    Model,
    NoSpeech,
    Cancelled,
    Internal,
}

/// An error written for the person using the app.
#[derive(Debug, Clone, PartialEq)]
pub struct UserError {
    pub kind: ErrorKind,
    /// What happened, in one sentence.
    pub title: String,
    /// What to do about it.
    pub hint: String,
    /// Technical detail for a bug report. May be empty.
    pub detail: String,
}

impl UserError {
    pub fn new(kind: ErrorKind, title: impl Into<String>, hint: impl Into<String>) -> Self {
        Self { kind, title: title.into(), hint: hint.into(), detail: String::new() }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    pub fn disk(title: &str, error: std::io::Error) -> Self {
        let hint = match error.kind() {
            std::io::ErrorKind::PermissionDenied => {
                "Subly isn't allowed to write there. Move the video to another folder, or allow access in System Settings › Privacy & Security › Files and Folders."
            }
            std::io::ErrorKind::StorageFull => "Your disk is full. Free up some space and try again.",
            _ => "Check that the disk is connected and has free space, then try again.",
        };
        Self::new(ErrorKind::Disk, title, hint).with_detail(error.to_string())
    }

    pub fn cancelled() -> Self {
        Self::new(ErrorKind::Cancelled, "Paused", "")
    }

    pub fn internal(error: impl std::fmt::Display) -> Self {
        Self::new(
            ErrorKind::Internal,
            "Something went wrong inside Subly.",
            "Try again. Finished chunks are kept, so it continues where it stopped.",
        )
        .with_detail(error.to_string())
    }
}

impl std::fmt::Display for UserError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.title, self.hint)?;
        if !self.detail.is_empty() {
            write!(f, " ({})", self.detail)?;
        }
        Ok(())
    }
}

impl std::error::Error for UserError {}
