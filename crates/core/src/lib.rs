//! The Subly engine: Japanese video in, English subtitles out.
//!
//! Everything here is UI-free. The desktop app starts a job with
//! [`pipeline::start`], receives [`event::Event`]s, and folds them into a
//! [`job::JobState`] that it draws.
//!
//! ```text
//! video ─ ffmpeg ─▶ 16 kHz audio ─ split at pauses ─▶ chunks
//!   each chunk ─ find speech ─▶ Whisper (GPU) ─ clean ─▶ OpenAI ─▶ .srt
//! ```

mod audio;
mod cache;
mod clean;
pub mod demo;
pub mod event;
pub mod job;
pub mod key;
mod listen;
pub mod models;
mod net;
pub mod paths;
pub mod pipeline;
mod plan;
pub mod settings;
mod speech;
mod srt;
pub mod system;
mod translate;
pub mod update;

pub use cache::prune as prune_cache;
