//! Reading audio out of any video, through ffmpeg.
//!
//! Nothing is written to disk. The audio is streamed twice: once to measure
//! loudness (for the waveform and for choosing where to cut), and once more to
//! hand each chunk to the speech model. Both passes run the same command, so
//! sample N is the same moment in both, and a chunk's timestamps are exact.

use std::io::{ErrorKind as IoErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

use crate::event::{ErrorKind, UserError};

/// Whisper's native rate.
pub const SAMPLE_RATE: usize = 16_000;
/// Loudness is measured over frames of this many samples (20 ms).
pub const FRAME: usize = 320;
pub const FRAME_SECONDS: f64 = FRAME as f64 / SAMPLE_RATE as f64;

/// A media file with an audio track we can use.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub path: PathBuf,
    /// As stated by the file. Some files don't say.
    pub duration: Option<f64>,
    pub track: Track,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub index: u32,
    pub language: Option<String>,
    pub codec: String,
    default: bool,
}

impl Track {
    fn is_japanese(&self) -> bool {
        matches!(self.language.as_deref(), Some("jpn" | "ja" | "jp"))
    }

    pub fn label(&self) -> String {
        let codec = self.codec.to_uppercase();
        match self.language.as_deref() {
            _ if self.is_japanese() => format!("Japanese · {codec}"),
            None | Some("und") => codec,
            Some(other) => format!("{other} · {codec}"),
        }
    }
}

/// The ffmpeg shipped inside the app, or one from the system in development.
fn ffmpeg() -> PathBuf {
    if let Some(path) = std::env::var_os("SUBLY_FFMPEG") {
        return path.into();
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("ffmpeg")))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| "ffmpeg".into())
}

/// Whether ffmpeg is there and starts.
pub fn works() -> bool {
    Command::new(ffmpeg())
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn ffmpeg_missing(error: std::io::Error) -> UserError {
    UserError::new(
        ErrorKind::Internal,
        "Subly's audio reader couldn't start.",
        "Download Subly again and replace the copy in Applications.",
    )
    .with_detail(format!("{}: {error}", ffmpeg().display()))
}

/// Look inside a file and pick the audio track to use.
pub fn open(path: &Path) -> Result<Source, UserError> {
    if !path.is_file() {
        return Err(UserError::new(
            ErrorKind::Media,
            "This file isn't there any more.",
            "It may have been moved or renamed. Add it again from its new place.",
        ));
    }
    // With no output file ffmpeg prints what it found and exits with an error,
    // which is all we need, and saves shipping ffprobe as well.
    let out = Command::new(ffmpeg())
        .args(["-hide_banner", "-nostdin", "-i"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(ffmpeg_missing)?;
    let report = String::from_utf8_lossy(&out.stderr);
    let (duration, tracks) = parse_report(&report);

    match choose_track(tracks) {
        Some(track) => Ok(Source { path: path.into(), duration, track }),
        None if report.contains("Input #0") => Err(UserError::new(
            ErrorKind::Media,
            "This video has no sound.",
            "Subly makes subtitles from speech, so it needs a file with an audio track.",
        )),
        None => Err(UserError::new(
            ErrorKind::Media,
            "This file couldn't be opened.",
            "It may be damaged or incomplete, or not a video at all. Check that it plays in VLC.",
        )
        .with_detail(report.lines().last().unwrap_or_default().trim())),
    }
}

fn parse_report(report: &str) -> (Option<f64>, Vec<Track>) {
    let mut duration = None;
    let mut tracks = vec![];
    for line in report.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("Duration: ") {
            duration = duration.or_else(|| parse_duration(rest.split(',').next()?));
        } else if let Some(rest) = line.strip_prefix("Stream #0:") {
            // "1[0x2](jpn): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp (default)"
            let Some((head, audio)) = rest.split_once(": Audio: ") else { continue };
            let digits: String = head.chars().take_while(char::is_ascii_digit).collect();
            let Ok(index) = digits.parse() else { continue };
            tracks.push(Track {
                index,
                language: head
                    .split_once('(')
                    .and_then(|(_, l)| l.split_once(')'))
                    .map(|(l, _)| l.to_lowercase()),
                codec: audio
                    .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .next()
                    .unwrap_or_default()
                    .to_string(),
                default: audio.contains("(default)"),
            });
        }
    }
    (duration, tracks)
}

fn parse_duration(text: &str) -> Option<f64> {
    let mut seconds = 0.0;
    for part in text.trim().split(':') {
        seconds = seconds * 60.0 + part.parse::<f64>().ok()?;
    }
    (seconds > 0.0).then_some(seconds)
}

/// Dubbed releases carry several languages, and the Japanese one is wanted.
fn choose_track(tracks: Vec<Track>) -> Option<Track> {
    tracks
        .iter()
        .find(|t| t.is_japanese())
        .or_else(|| tracks.iter().find(|t| t.default))
        .or_else(|| tracks.first())
        .cloned()
}

/// A running decode, producing 16 kHz mono samples from the start of the file.
pub struct Decoder {
    child: Child,
    stdout: ChildStdout,
    errors: Arc<Mutex<String>>,
    bytes: Vec<u8>,
}

impl Decoder {
    pub fn start(source: &Source) -> Result<Self, UserError> {
        let mut child = Command::new(ffmpeg())
            .args(["-hide_banner", "-nostdin", "-v", "error", "-i"])
            .arg(&source.path)
            .args(["-map", &format!("0:{}", source.track.index), "-vn", "-sn", "-dn"])
            // Audio often starts a little after the picture, or has gaps.
            // Filling those with silence keeps sample N at time N / 16000.
            .args(["-af", "aresample=async=1:first_pts=0"])
            .args(["-ac", "1", "-ar", "16000", "-f", "s16le", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(ffmpeg_missing)?;
        let stdout = child.stdout.take().expect("stdout is piped");
        let mut stderr = child.stderr.take().expect("stderr is piped");

        // A damaged file can produce endless warnings. If nobody read them the
        // pipe would fill up and ffmpeg would hang.
        let errors = Arc::new(Mutex::new(String::new()));
        let sink = errors.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n @ 1..) = stderr.read(&mut buf) {
                let mut text = sink.lock().unwrap_or_else(|e| e.into_inner());
                if text.len() < 4096 {
                    text.push_str(&String::from_utf8_lossy(&buf[..n]));
                }
            }
        });
        Ok(Self { child, stdout, errors, bytes: vec![] })
    }

    /// Read up to `count` samples. Fewer means the audio has ended.
    pub fn read(&mut self, count: usize) -> Result<Vec<f32>, UserError> {
        self.bytes.resize(count * 2, 0);
        let mut filled = 0;
        while filled < self.bytes.len() {
            match self.stdout.read(&mut self.bytes[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) if e.kind() == IoErrorKind::Interrupted => {}
                Err(e) => return Err(UserError::internal(e)),
            }
        }
        Ok(self.bytes[..filled & !1]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b) as f32 / 32768.0)
            .collect())
    }

    /// Read and drop `count` samples.
    pub fn skip(&mut self, count: usize) -> Result<(), UserError> {
        let mut left = count;
        while left > 0 {
            let n = left.min(SAMPLE_RATE * 10);
            if self.read(n)?.len() < n {
                break;
            }
            left -= n;
        }
        Ok(())
    }

    pub fn error_text(&self) -> String {
        self.errors.lock().unwrap_or_else(|e| e.into_inner()).trim().to_string()
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// How loud every 20 ms of the audio is.
pub struct Loudness {
    pub frames: Vec<f32>,
    pub duration: f64,
}

/// Read the whole audio once. `on_progress` gets (0–1, loudness so far) about
/// twenty times. `keep_going` is checked throughout.
pub fn measure(
    source: &Source,
    keep_going: impl Fn() -> bool,
    mut on_progress: impl FnMut(f32, &[f32]),
) -> Result<Loudness, UserError> {
    let mut decoder = Decoder::start(source)?;
    let expected = source.duration.map(|d| (d / FRAME_SECONDS) as usize);
    let mut frames: Vec<f32> = Vec::with_capacity(expected.unwrap_or(0));
    let mut samples = 0usize;
    let mut next_report = 0;
    loop {
        if !keep_going() {
            return Err(UserError::cancelled());
        }
        let block = decoder.read(SAMPLE_RATE * 5)?;
        samples += block.len();
        frames.extend(
            block
                .chunks(FRAME)
                .map(|f| (f.iter().map(|s| s * s).sum::<f32>() / f.len() as f32).sqrt()),
        );
        if block.len() < SAMPLE_RATE * 5 {
            break;
        }
        if let Some(expected) = expected.filter(|_| frames.len() >= next_report) {
            on_progress((frames.len() as f32 / expected as f32).min(0.99), &frames);
            next_report = frames.len() + expected / 20;
        }
    }
    let duration = samples as f64 / SAMPLE_RATE as f64;
    if duration < 0.5 {
        return Err(UserError::new(
            ErrorKind::Media,
            "The sound in this file couldn't be read.",
            "It may be damaged, or use an unusual format. Check that it plays in VLC.",
        )
        .with_detail(decoder.error_text()));
    }
    Ok(Loudness { frames, duration })
}

/// Shrink loudness to `buckets` bars between 0 and 1 for drawing. `total` is
/// how many frames the full audio has, so a partial read fills from the left.
pub fn waveform(frames: &[f32], total: usize, buckets: usize) -> Vec<f32> {
    let total = total.max(frames.len()).max(1);
    let bars: Vec<f32> = (0..buckets)
        .map(|b| {
            let from = (b * total / buckets).min(frames.len());
            let to = ((b + 1) * total / buckets).max(from + 1).min(frames.len());
            let bucket = &frames[from.min(to)..to];
            // Average and peak together: peak alone turns a film into a brick.
            let peak = bucket.iter().copied().fold(0.0, f32::max);
            let mean = bucket.iter().sum::<f32>() / bucket.len().max(1) as f32;
            (peak + mean) / 2.0
        })
        .collect();
    // Scale to a loud-ish bar, not the single loudest, so one bang doesn't
    // flatten everything else.
    let mut sorted = bars.clone();
    sorted.sort_by(f32::total_cmp);
    let reference = sorted[(sorted.len() - 1) * 98 / 100].max(1e-4);
    bars.iter().map(|v| (v / reference).min(1.0).powf(0.7)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = r#"
Input #0, matroska,webm, from 'film.mkv':
  Duration: 01:58:47.04, start: 0.000000, bitrate: 4321 kb/s
  Stream #0:0: Video: h264 (High), yuv420p, 1920x1080, 23.98 fps (default)
  Stream #0:1(eng): Audio: ac3, 48000 Hz, 5.1(side), fltp, 448 kb/s (default)
  Stream #0:2(jpn): Audio: aac (LC), 48000 Hz, stereo, fltp
  Stream #0:3(eng): Subtitle: subrip
At least one output file must be specified"#;

    #[test]
    fn prefers_the_japanese_track_over_the_default_one() {
        let (duration, tracks) = parse_report(REPORT);
        assert_eq!(duration, Some(7127.04));
        assert_eq!(tracks.len(), 2);
        let track = choose_track(tracks).unwrap();
        assert_eq!(track.index, 2);
        assert_eq!(track.label(), "Japanese · AAC");
    }

    #[test]
    fn reads_the_other_ways_ffmpeg_writes_streams() {
        let (duration, tracks) = parse_report(
            "Duration: N/A, start: 0.0\nStream #0:1[0x101](und): Audio: aac (LC) ([15][0][0][0] / 0x000F), 48000 Hz",
        );
        assert_eq!(duration, None);
        assert_eq!(tracks[0].index, 1);
        assert_eq!(tracks[0].label(), "AAC");
    }

    #[test]
    fn a_partial_waveform_fills_from_the_left() {
        let bars = waveform(&[0.5; 50], 100, 10);
        assert!(bars[..5].iter().all(|b| *b > 0.9));
        assert!(bars[5..].iter().all(|b| *b == 0.0));
        assert_eq!(waveform(&[], 0, 4), vec![0.0; 4]);
    }

    #[test]
    fn one_bang_does_not_flatten_the_waveform() {
        let mut frames = vec![0.1; 1000];
        frames[500] = 1.0;
        let bars = waveform(&frames, 1000, 100);
        assert!(bars[0] > 0.9);
    }
}

#[cfg(test)]
mod decoding_tests {
    //! These run the real ffmpeg.
    use super::*;

    /// A WAV file with a tone from 1 s to 2 s and silence around it.
    fn write_wav(path: &Path, rate: u32, seconds: f64) {
        let samples: Vec<i16> = (0..(rate as f64 * seconds) as u32)
            .map(|i| {
                let t = i as f64 / rate as f64;
                if (1.0..2.0).contains(&t) {
                    ((t * 440.0 * std::f64::consts::TAU).sin() * 12000.0) as i16
                } else {
                    0
                }
            })
            .collect();
        let size = samples.len() as u32 * 2;
        let mut out = vec![];
        out.extend(b"RIFF");
        out.extend((36 + size).to_le_bytes());
        out.extend(b"WAVEfmt ");
        out.extend(16u32.to_le_bytes());
        out.extend([1, 0, 1, 0]);
        out.extend(rate.to_le_bytes());
        out.extend((rate * 2).to_le_bytes());
        out.extend([2, 0, 16, 0]);
        out.extend(b"data");
        out.extend(size.to_le_bytes());
        out.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        std::fs::write(path, out).unwrap();
    }

    #[test]
    fn sound_is_read_at_the_right_moment() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ビデオ 1.wav");
        write_wav(&path, 44_100, 12.0);
        let source = open(&path).unwrap();
        assert!((source.duration.unwrap() - 12.0).abs() < 0.05);

        let mut reports = 0;
        let loud = measure(&source, || true, |_, _| reports += 1).unwrap();
        assert!((loud.duration - 12.0).abs() < 0.05);
        assert!(reports > 0);
        let level = |t: f64| loud.frames[(t / FRAME_SECONDS) as usize];
        assert!(level(0.95) < 0.01 && level(1.05) > 0.1 && level(1.95) > 0.1 && level(2.05) < 0.01);

        // Skipping ahead lands on exactly the same samples as reading along.
        let mut whole = Decoder::start(&source).unwrap();
        let all = whole.read(12 * SAMPLE_RATE).unwrap();
        let mut skipping = Decoder::start(&source).unwrap();
        skipping.skip(20_000).unwrap();
        assert_eq!(skipping.read(5_000).unwrap(), all[20_000..25_000]);
    }

    #[test]
    fn files_that_are_not_media_get_a_clear_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.mp4");
        std::fs::write(&path, "just some text, not a video").unwrap();
        assert_eq!(open(&path).unwrap_err().kind, ErrorKind::Media);
        assert_eq!(open(&dir.path().join("gone.mp4")).unwrap_err().kind, ErrorKind::Media);
    }

    #[test]
    fn stopping_is_quick() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        write_wav(&path, 16_000, 60.0);
        let source = open(&path).unwrap();
        let error = measure(&source, || false, |_, _| {}).err().unwrap();
        assert_eq!(error.kind, ErrorKind::Cancelled);
    }
}
