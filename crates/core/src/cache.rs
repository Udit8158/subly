//! Remembering finished work, so nothing is ever done twice.
//!
//! Every chunk is saved the moment it is heard and again when it is
//! translated. Pausing, a crash or a restart costs at most the chunk in
//! progress. Only text is kept, a few hundred kilobytes for a film.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::clean::Heard;
use crate::event::Span;
use crate::models::ModelId;
use crate::paths;
use crate::settings::{ChunkLength, Translator};

/// Increase when the way of listening changes enough to redo old work.
const LISTEN_VERSION: u32 = 1;
const TRANSLATE_VERSION: u32 = 1;
const KEEP: Duration = Duration::from_secs(60 * 24 * 3600);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub duration: f64,
    pub waveform: Vec<f32>,
    pub chunks: Vec<Span>,
}

/// What was heard in one chunk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeardChunk {
    pub speech: Vec<Span>,
    pub lines: Vec<Heard>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Output {
    path: PathBuf,
    hash: String,
}

pub struct Cache {
    dir: PathBuf,
}

impl Cache {
    /// The cache for a video. It is found by content, so it survives the file
    /// being renamed or moved.
    pub fn for_video(video: &Path) -> std::io::Result<Self> {
        let mut file = File::open(video)?;
        let size = file.metadata()?.len();
        let mut hash = Sha256::new();
        hash.update(size.to_le_bytes());
        // The two ends identify a video, and are quick even for a huge one.
        const END: u64 = 1 << 20;
        let mut buf = vec![];
        (&mut file).take(END).read_to_end(&mut buf)?;
        if size > END {
            file.seek(SeekFrom::Start((size - END).max(END)))?;
            file.take(END).read_to_end(&mut buf)?;
        }
        hash.update(&buf);
        let dir = paths::cache_dir().join(short(hash));
        fs::create_dir_all(&dir)?;
        // Marks it as recently used, for `prune`.
        let _ = fs::write(dir.join("used"), "");
        Ok(Self { dir })
    }

    pub fn plan(&self, length: ChunkLength) -> Option<Plan> {
        read(&self.plan_path(length))
    }

    pub fn save_plan(&self, length: ChunkLength, plan: &Plan) {
        write(&self.plan_path(length), plan);
    }

    fn plan_path(&self, length: ChunkLength) -> PathBuf {
        self.dir.join(match length {
            ChunkLength::Auto => "plan-auto.json".to_string(),
            ChunkLength::Minutes(m) => format!("plan-{m}.json"),
        })
    }

    fn heard_path(&self, chunk: Span, model: ModelId, prompt: Option<&str>) -> PathBuf {
        let mut hash = Sha256::new();
        hash.update(LISTEN_VERSION.to_le_bytes());
        hash.update(model.spec().sha256);
        hash.update(prompt.unwrap_or_default());
        // By time rather than number: a different chunk length moves the
        // numbers around, but the same stretch is still the same work.
        hash.update(chunk.start.to_le_bytes());
        hash.update(chunk.end.to_le_bytes());
        self.dir.join(format!("ja-{}.json", short(hash)))
    }

    pub fn heard(&self, chunk: Span, model: ModelId, prompt: Option<&str>) -> Option<HeardChunk> {
        read(&self.heard_path(chunk, model, prompt))
    }

    pub fn save_heard(
        &self,
        chunk: Span,
        model: ModelId,
        prompt: Option<&str>,
        heard: &HeardChunk,
    ) {
        write(&self.heard_path(chunk, model, prompt), heard);
    }

    fn english_path(&self, ja: &[&str], translator: Translator, notes: &str) -> PathBuf {
        let mut hash = Sha256::new();
        hash.update(TRANSLATE_VERSION.to_le_bytes());
        hash.update(translator.spec().models[0].api_name);
        hash.update(notes.trim());
        for line in ja {
            hash.update([0]);
            hash.update(line);
        }
        self.dir.join(format!("en-{}.json", short(hash)))
    }

    pub fn english(&self, ja: &[&str], translator: Translator, notes: &str) -> Option<Vec<String>> {
        read(&self.english_path(ja, translator, notes))
            .filter(|en: &Vec<String>| en.len() == ja.len())
    }

    pub fn save_english(&self, ja: &[&str], translator: Translator, notes: &str, en: &[String]) {
        write(&self.english_path(ja, translator, notes), &en);
    }

    /// Whether `path` holds exactly what Subly put there last time. If not,
    /// someone has edited it, or it was never ours, and it isn't overwritten.
    pub fn is_our_output(&self, path: &Path) -> bool {
        let outputs: Vec<Output> = read(&self.dir.join("outputs.json")).unwrap_or_default();
        fs::read(path).is_ok_and(|bytes| {
            let hash = short(Sha256::new_with_prefix(&bytes));
            outputs.iter().any(|o| o.path == path && o.hash == hash)
        })
    }

    pub fn remember_output(&self, path: &Path, text: &str) {
        let file = self.dir.join("outputs.json");
        let mut outputs: Vec<Output> = read(&file).unwrap_or_default();
        outputs.retain(|o| o.path != path);
        outputs.push(Output { path: path.into(), hash: short(Sha256::new_with_prefix(text)) });
        write(&file, &outputs);
    }
}

/// Forget videos that haven't been touched for two months.
pub fn prune() {
    let Ok(entries) = fs::read_dir(paths::cache_dir()) else { return };
    for entry in entries.flatten() {
        let used = entry.path().join("used");
        // Only folders carrying our own marker are ever removed.
        let old = fs::metadata(&used)
            .and_then(|m| m.modified())
            .is_ok_and(|t| SystemTime::now().duration_since(t).is_ok_and(|age| age > KEEP));
        if old {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

fn short(hash: Sha256) -> String {
    format!("{:x}", hash.finalize())[..20].to_string()
}

fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// Best effort: a full disk must not stop a job that can still finish.
fn write<T: Serialize + ?Sized>(path: &Path, value: &T) {
    if let Ok(text) = serde_json::to_string(value) {
        let _ = crate::srt::write(path, &text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_is_found_again_after_the_video_is_renamed() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, c) =
            (dir.path().join("a.mp4"), dir.path().join("b.mp4"), dir.path().join("c.mp4"));
        fs::write(&a, vec![7u8; 3 << 20]).unwrap();
        fs::write(&c, vec![8u8; 3 << 20]).unwrap();

        let heard = HeardChunk { speech: vec![Span::new(1.0, 2.0)], lines: vec![] };
        let span = Span::new(0.0, 60.0);
        let cache = Cache::for_video(&a).unwrap();
        cache.save_heard(span, ModelId::Turbo, None, &heard);
        fs::rename(&a, &b).unwrap();

        let again = Cache::for_video(&b).unwrap();
        assert_eq!(again.heard(span, ModelId::Turbo, None), Some(heard));
        // Another model, other notes or another video is other work.
        assert_eq!(again.heard(span, ModelId::Small, None), None);
        assert_eq!(again.heard(span, ModelId::Turbo, Some("田中")), None);
        assert_eq!(Cache::for_video(&c).unwrap().heard(span, ModelId::Turbo, None), None);

        // Our own output may be replaced. An edited one may not.
        let srt = dir.path().join("b.en.srt");
        fs::write(&srt, "ours").unwrap();
        assert!(!again.is_our_output(&srt));
        again.remember_output(&srt, "ours");
        assert!(again.is_our_output(&srt));
        fs::write(&srt, "ours, edited").unwrap();
        assert!(!again.is_our_output(&srt));
    }
}
