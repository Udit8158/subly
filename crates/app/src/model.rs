//! What the app is showing and what it will do next, without any UI in it.

use std::path::{Path, PathBuf};
use std::time::Instant;

use subly_core::event::Event;
use subly_core::job::{JobState, Phase};
use subly_core::models::ModelId;
use subly_core::pipeline::JobRequest;
use subly_core::settings::Settings;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct JobId(pub u64);

#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub id: JobId,
    pub notes: String,
    pub settings: Settings,
    pub state: JobState,
}

impl Job {
    pub fn model(&self) -> Option<ModelId> {
        self.settings.model
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Home,
    Job(JobId),
    Settings,
}

/// Every video of this session, in the order they were added. One runs at a
/// time.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Queue {
    pub jobs: Vec<Job>,
    next_id: u64,
    /// Set by a pause: whoever pauses wants the Mac back, so nothing else
    /// starts until they start something themselves.
    on_hold: bool,
}

impl Queue {
    pub fn get(&self, id: JobId) -> Option<&Job> {
        self.jobs.iter().find(|j| j.id == id)
    }

    fn get_mut(&mut self, id: JobId) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|j| j.id == id)
    }

    pub fn running(&self) -> Option<&Job> {
        self.jobs.iter().find(|j| j.state.phase.is_active())
    }

    /// True if this file is already waiting, running or paused.
    pub fn has_open(&self, path: &Path) -> bool {
        self.jobs.iter().any(|j| {
            j.state.input == path && !matches!(j.state.phase, Phase::Finished | Phase::Failed(_))
        })
    }

    /// Add videos to the end of the line. Files already in line are left
    /// alone, and a finished or failed one is replaced by the new entry.
    pub fn add(&mut self, paths: &[PathBuf], notes: &str, settings: &Settings) -> Vec<JobId> {
        let mut added = vec![];
        for path in paths {
            if self.has_open(path) {
                continue;
            }
            self.jobs.retain(|j| &j.state.input != path);
            let id = JobId(self.next_id);
            self.next_id += 1;
            self.jobs.push(Job {
                id,
                notes: notes.trim().to_string(),
                settings: settings.clone(),
                state: JobState::new(path.clone()),
            });
            added.push(id);
        }
        added
    }

    /// Begin the next waiting job if nothing is running. `held` is a model
    /// that is still being downloaded elsewhere; jobs that need it wait.
    pub fn start_next(
        &mut self,
        held: Option<ModelId>,
        now: Instant,
    ) -> Option<(JobId, JobRequest)> {
        if self.on_hold || self.running().is_some() {
            return None;
        }
        let job = self.jobs.iter_mut().find(|j| {
            j.state.phase == Phase::Waiting && j.model().is_some_and(|m| Some(m) != held)
        })?;
        let request = JobRequest {
            input: job.state.input.clone(),
            model: job.model()?,
            notes: job.notes.clone(),
            settings: job.settings.clone(),
        };
        job.state.begin(now);
        Some((job.id, request))
    }

    pub fn apply(&mut self, id: JobId, event: Event, now: Instant) {
        if let Some(job) = self.get_mut(id) {
            job.state.apply(event, now);
        }
    }

    /// The user paused the running job.
    pub fn hold(&mut self) {
        self.on_hold = true;
    }

    /// The user started something, so the line moves again.
    pub fn release(&mut self) {
        self.on_hold = false;
    }

    /// Put a waiting, paused or failed job at the front of the line and get
    /// the line moving. Work it finished earlier is reused by the engine.
    pub fn move_to_front(&mut self, id: JobId) {
        let Some(at) = self.jobs.iter().position(|j| j.id == id) else { return };
        if !matches!(self.jobs[at].state.phase, Phase::Waiting | Phase::Paused | Phase::Failed(_)) {
            return;
        }
        self.jobs[at].state.phase = Phase::Waiting;
        let first_waiting = self.jobs.iter().position(|j| j.state.phase == Phase::Waiting);
        if let Some(first) = first_waiting.filter(|first| *first < at) {
            let job = self.jobs.remove(at);
            self.jobs.insert(first, job);
        }
        self.release();
    }

    /// Take a job off the list. A running one has to be paused first.
    pub fn remove(&mut self, id: JobId) -> bool {
        let before = self.jobs.len();
        self.jobs.retain(|j| j.id != id || j.state.phase.is_active());
        self.jobs.len() != before
    }

    /// How many jobs run before this waiting one.
    pub fn ahead_of(&self, id: JobId) -> usize {
        self.jobs
            .iter()
            .take_while(|j| j.id != id)
            .filter(|j| j.state.phase == Phase::Waiting || j.state.phase.is_active())
            .count()
    }
}

/// Files picked but not started yet.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Draft {
    pub files: Vec<PathBuf>,
    pub notes: String,
    /// Something to tell the user about what they just added.
    pub message: Option<String>,
}

impl Draft {
    /// Add files, and the media inside folders. Returns whether the draft now
    /// has anything in it.
    pub fn add(&mut self, paths: &[PathBuf], queue: &Queue) -> bool {
        let (mut fresh, mut in_line, mut unsupported, mut empty_folders) = (0, 0, 0, 0);
        for path in paths {
            let found = if path.is_dir() {
                let media = media_in(path);
                empty_folders += usize::from(media.is_empty());
                media
            } else if is_media(path) {
                vec![path.clone()]
            } else {
                unsupported += 1;
                vec![]
            };
            for file in found {
                if queue.has_open(&file) || self.files.contains(&file) {
                    in_line += 1;
                } else {
                    self.files.push(file);
                    fresh += 1;
                }
            }
        }
        self.message = match (fresh, in_line, unsupported, empty_folders) {
            (0, 1.., ..) => Some("Already in your list.".into()),
            (0, _, 1.., _) => {
                Some("Subly can't read that kind of file. Add a video or an audio file.".into())
            }
            (0, _, _, 1..) => Some("There are no videos in that folder.".into()),
            _ => None,
        };
        !self.files.is_empty()
    }
}

pub const MEDIA_EXTENSIONS: [&str; 24] = [
    "mp4", "m4v", "mov", "mkv", "webm", "avi", "wmv", "flv", "ts", "mts", "m2ts", "mpg", "mpeg",
    "vob", "3gp", "ogv", "mp3", "m4a", "aac", "wav", "flac", "ogg", "opus", "wma",
];

pub fn is_media(path: &Path) -> bool {
    let hidden = path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'));
    let known = path
        .extension()
        .is_some_and(|e| MEDIA_EXTENSIONS.contains(&e.to_string_lossy().to_lowercase().as_str()));
    !hidden && known
}

/// Media files in a folder and in the folders directly inside it, in the
/// order Finder would list them.
pub fn media_in(folder: &Path) -> Vec<PathBuf> {
    fn list(folder: &Path) -> Vec<PathBuf> {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
            .collect();
        entries.sort_by_cached_key(|p| natural_key(&p.to_string_lossy()));
        entries
    }
    let mut files = vec![];
    for entry in list(folder) {
        if entry.is_dir() {
            files.extend(list(&entry).into_iter().filter(|p| p.is_file() && is_media(p)));
        } else if is_media(&entry) {
            files.push(entry);
        }
    }
    files
}

/// Sorts "Episode 2" before "Episode 10".
fn natural_key(name: &str) -> Vec<(u64, String)> {
    let mut key = vec![];
    let mut rest = name.to_lowercase();
    while !rest.is_empty() {
        let text: String = rest.chars().take_while(|c| !c.is_ascii_digit()).collect();
        rest = rest[text.len()..].to_string();
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        rest = rest[digits.len()..].to_string();
        key.push((0, text));
        key.push((digits.parse().unwrap_or(u64::MAX), String::new()));
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;
    use subly_core::event::{ErrorKind, UserError};

    fn settings() -> Settings {
        Settings { model: Some(ModelId::Turbo), ..Default::default() }
    }

    fn queue(names: &[&str]) -> (Queue, Vec<JobId>) {
        let mut q = Queue::default();
        let paths: Vec<PathBuf> = names.iter().map(PathBuf::from).collect();
        let ids = q.add(&paths, "", &settings());
        (q, ids)
    }

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"").unwrap();
    }

    #[test]
    fn jobs_run_one_at_a_time_in_order() {
        let (mut q, ids) = queue(&["/a.mp4", "/b.mp4"]);
        let now = Instant::now();
        assert_eq!(q.start_next(None, now).unwrap().0, ids[0]);
        assert!(q.start_next(None, now).is_none(), "one is already running");
        q.apply(ids[0], Event::Finished { files: vec![], lines: 1, seconds: 1.0 }, now);
        assert_eq!(q.start_next(None, now).unwrap().0, ids[1]);
    }

    #[test]
    fn a_failure_does_not_block_the_line() {
        let (mut q, ids) = queue(&["/a.mp4", "/b.mp4"]);
        let now = Instant::now();
        q.start_next(None, now);
        q.apply(ids[0], Event::Failed(UserError::new(ErrorKind::Media, "x", "y")), now);
        assert_eq!(q.start_next(None, now).unwrap().0, ids[1]);
    }

    #[test]
    fn pausing_holds_the_line_until_something_is_started() {
        let (mut q, ids) = queue(&["/a.mp4", "/b.mp4", "/c.mp4"]);
        let now = Instant::now();
        q.start_next(None, now);
        q.hold();
        q.apply(ids[0], Event::Paused, now);
        assert!(q.start_next(None, now).is_none());
        // Resuming continues the paused one, then the rest of the line.
        q.move_to_front(ids[0]);
        assert_eq!(q.start_next(None, now).unwrap().0, ids[0]);
        q.apply(ids[0], Event::Finished { files: vec![], lines: 1, seconds: 1.0 }, now);
        assert_eq!(q.start_next(None, now).unwrap().0, ids[1]);
    }

    #[test]
    fn a_waiting_job_can_jump_the_line() {
        let (mut q, ids) = queue(&["/a.mp4", "/b.mp4", "/c.mp4"]);
        q.move_to_front(ids[2]);
        assert_eq!(q.start_next(None, Instant::now()).unwrap().0, ids[2]);
        assert_eq!(q.ahead_of(ids[1]), 2);
    }

    #[test]
    fn a_job_waits_while_its_model_downloads() {
        let (mut q, ids) = queue(&["/a.mp4"]);
        assert!(q.start_next(Some(ModelId::Turbo), Instant::now()).is_none());
        assert_eq!(q.start_next(Some(ModelId::Small), Instant::now()).unwrap().0, ids[0]);
    }

    #[test]
    fn the_same_file_is_never_in_line_twice() {
        let (mut q, ids) = queue(&["/a.mp4"]);
        assert!(q.add(&["/a.mp4".into()], "", &settings()).is_empty());
        let now = Instant::now();
        q.start_next(None, now);
        q.apply(ids[0], Event::Finished { files: vec![], lines: 1, seconds: 1.0 }, now);
        // Adding a finished video again is a new job in its place.
        assert_eq!(q.add(&["/a.mp4".into()], "", &settings()).len(), 1);
        assert_eq!(q.jobs.len(), 1);
    }

    #[test]
    fn a_running_job_cannot_be_removed() {
        let (mut q, ids) = queue(&["/a.mp4", "/b.mp4"]);
        q.start_next(None, Instant::now());
        assert!(!q.remove(ids[0]));
        assert!(q.remove(ids[1]));
        assert_eq!(q.jobs.len(), 1);
    }

    #[test]
    fn a_folder_adds_its_videos_in_natural_order() {
        let dir = tempfile::tempdir().unwrap();
        for f in [
            "Ep 10.mkv",
            "Ep 2.mkv",
            "notes.txt",
            ".hidden.mp4",
            "extras/a.mp4",
            "extras/deep/b.mp4",
        ] {
            touch(&dir.path().join(f));
        }
        let names: Vec<String> = media_in(dir.path())
            .iter()
            .map(|p| p.strip_prefix(dir.path()).unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["Ep 2.mkv", "Ep 10.mkv", "extras/a.mp4"]);
    }

    #[test]
    fn the_draft_explains_when_nothing_was_added() {
        let dir = tempfile::tempdir().unwrap();
        let text = dir.path().join("notes.txt");
        touch(&text);
        let q = Queue::default();
        let mut draft = Draft::default();
        assert!(!draft.add(&[text], &q));
        assert!(draft.message.as_ref().unwrap().contains("can't read"));
        assert!(!draft.add(&[dir.path().to_path_buf()], &q));
        assert!(draft.message.as_ref().unwrap().contains("no videos"));

        let video = dir.path().join("a.MP4");
        touch(&video);
        assert!(draft.add(std::slice::from_ref(&video), &q));
        assert_eq!(draft.message, None);
        assert!(draft.add(&[video], &q));
        assert_eq!(draft.files.len(), 1);
        assert!(draft.message.as_ref().unwrap().contains("Already"));
    }
}
