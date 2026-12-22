//! The app's live state, and everything that changes it.
//!
//! Slow work (transcribing, downloading, talking to OpenAI or the Keychain)
//! happens on its own threads. They report back through one channel, which is
//! drained in batches so a burst of events costs one redraw.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dioxus::prelude::*;
use subly_core::event::{ErrorKind, Event, UserError};
use subly_core::job::Phase;
use subly_core::key::{self, ApiKey, KeySource};
use subly_core::models::{self, Download, ModelId};
use subly_core::pipeline::{self, JobHandle};
use subly_core::settings::Settings;
use subly_core::system::SystemInfo;
use subly_core::update::{self, Update};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use crate::model::{Draft, JobId, Queue, Screen};
use crate::zoom::{self, Zoom};

/// News from a background thread.
enum Message {
    Job(JobId, Event),
    System(SystemInfo),
    Key(Option<ApiKey>),
    KeySaved(Result<ApiKey, UserError>),
    Downloading(Download),
    DownloadEnded(Result<PathBuf, UserError>),
    UpdateChecked { result: Result<Option<Update>, UserError>, quiet: bool },
    UpdateDownloading(f32),
    UpdateDownloaded(Result<PathBuf, UserError>),
    UpdateInstalled(Result<(), UserError>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum KeyState {
    Checking,
    Missing,
    Saving,
    Ready { masked: String, source: KeySource },
}

/// Where a new version of Subly itself stands.
#[derive(Debug, Clone, PartialEq)]
pub enum UpdateState {
    Unknown,
    Checking,
    Newest,
    CheckFailed(UserError),
    Available(Update),
    Downloading(Update, f32),
    /// Downloaded, and waiting for a good moment to restart.
    Ready(Update, PathBuf),
    Installing(Update),
    /// The file is there if only the last step went wrong.
    Failed(Update, UserError, Option<PathBuf>),
}

impl UpdateState {
    /// Nothing is under way that a check could disturb.
    fn is_settled(&self) -> bool {
        matches!(
            self,
            Self::Unknown
                | Self::Checking
                | Self::Newest
                | Self::CheckFailed(_)
                | Self::Available(_)
        )
    }
}

/// A speech model being fetched from the setup or settings screen.
#[derive(Clone)]
pub struct ActiveDownload {
    pub model: ModelId,
    pub progress: Option<Download>,
    pub error: Option<UserError>,
    cancel: Arc<AtomicBool>,
}

impl ActiveDownload {
    pub fn is_running(&self) -> bool {
        self.error.is_none()
    }
}

/// Handed to every view. Cheap to copy: each field is a signal.
#[derive(Clone, Copy)]
pub struct App {
    pub screen: Signal<Screen>,
    pub queue: Signal<Queue>,
    pub draft: Signal<Draft>,
    pub settings: Signal<Settings>,
    pub key: Signal<KeyState>,
    pub key_error: Signal<Option<UserError>>,
    pub system: Signal<Option<SystemInfo>>,
    pub download: Signal<Option<ActiveDownload>>,
    pub installed: Signal<Vec<ModelId>>,
    /// The "get ready" screen has been completed.
    pub set_up: Signal<bool>,
    /// Pause was pressed; the engine is finishing what it can't interrupt.
    pub pausing: Signal<bool>,
    /// Ticks once a second while a job runs, for clocks.
    pub now: Signal<Instant>,
    pub update: Signal<UpdateState>,
    handle: Signal<Option<JobHandle>>,
    sender: Signal<UnboundedSender<Message>>,
}

pub fn use_app() -> App {
    use_context::<App>()
}

/// Create the state and start listening. Call once, at the root.
pub fn use_app_provider() -> App {
    let mut receiver = use_signal(|| None::<UnboundedReceiver<Message>>);
    let app = use_context_provider(|| {
        let (sender, rx) = unbounded_channel();
        receiver.set(Some(rx));
        App {
            screen: Signal::new(Screen::Home),
            queue: Signal::new(Queue::default()),
            draft: Signal::new(Draft::default()),
            settings: Signal::new(Settings::load()),
            key: Signal::new(KeyState::Checking),
            key_error: Signal::new(None),
            system: Signal::new(None),
            download: Signal::new(None),
            installed: Signal::new(installed_models()),
            set_up: Signal::new(false),
            pausing: Signal::new(false),
            now: Signal::new(Instant::now()),
            update: Signal::new(UpdateState::Unknown),
            handle: Signal::new(None),
            sender: Signal::new(sender),
        }
    });

    use_future(move || async move {
        let Some(mut rx) = receiver.write().take() else { return };
        app.look_around();
        while let Some(first) = rx.recv().await {
            app.receive(first);
            while let Ok(more) = rx.try_recv() {
                app.receive(more);
            }
            app.run_next();
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
    });
    use_future(move || async move {
        loop {
            app.check_for_update(true);
            tokio::time::sleep(Duration::from_secs(24 * 60 * 60)).await;
        }
    });
    use_future(move || async move {
        let mut now = app.now;
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if app.queue.peek().running().is_some() {
                now.set(Instant::now());
            }
        }
    });
    app
}

fn installed_models() -> Vec<ModelId> {
    models::catalog().iter().map(|m| m.id).filter(|id| id.is_installed()).collect()
}

impl App {
    /// Run `work` on its own thread and send back what it returns.
    fn in_background(
        &self,
        work: impl FnOnce(&UnboundedSender<Message>) -> Message + Send + 'static,
    ) {
        let sender = self.sender.peek().clone();
        std::thread::spawn(move || {
            let message = work(&sender);
            let _ = sender.send(message);
        });
    }

    /// Find out what is already on this Mac.
    fn look_around(&self) {
        // Clearing out old work can take a moment and nothing waits for it.
        std::thread::spawn(subly_core::prune_cache);
        self.in_background(|_| Message::System(SystemInfo::detect()));
        self.in_background(|_| Message::Key(key::load()));
        if let Some(path) = std::env::var_os("SUBLY_OPEN") {
            self.add_files(vec![path.into()]);
        }
    }

    fn receive(mut self, message: Message) {
        match message {
            Message::Job(id, event) => self.job_event(id, event),
            Message::System(info) => {
                if self.settings.peek().model.is_none() {
                    // Prefer something that is already downloaded.
                    let best = models::RECOMMENDED;
                    let installed = self.installed.peek();
                    let pick = if installed.contains(&best) {
                        Some(best)
                    } else {
                        installed.first().copied()
                    };
                    drop(installed);
                    self.change_settings(|s| s.model = Some(pick.unwrap_or(best)));
                }
                self.system.set(Some(info));
                self.skip_setup_if_ready();
            }
            Message::Key(found) => {
                self.key.set(key_state(found));
                self.skip_setup_if_ready();
            }
            Message::KeySaved(result) => match result {
                Ok(saved) => {
                    self.key_error.set(None);
                    self.key.set(key_state(Some(saved)));
                }
                Err(error) => {
                    self.key_error.set(Some(error));
                    // An earlier key, if there was one, is still in place.
                    self.in_background(|_| Message::Key(key::load()));
                }
            },
            Message::Downloading(progress) => {
                if let Some(d) = self.download.write().as_mut() {
                    d.progress = Some(progress);
                }
            }
            Message::DownloadEnded(result) => {
                self.installed.set(installed_models());
                match result {
                    Err(error) if error.kind != ErrorKind::Cancelled => {
                        if let Some(d) = self.download.write().as_mut() {
                            d.error = Some(error);
                        }
                    }
                    _ => self.download.set(None),
                }
            }
            Message::UpdateChecked { result, quiet } => {
                if self.update.peek().is_settled() {
                    match result {
                        Ok(Some(update)) => self.update.set(UpdateState::Available(update)),
                        Ok(None) => self.update.set(UpdateState::Newest),
                        // Being offline is no reason to bother anyone.
                        Err(_) if quiet => {}
                        Err(error) => self.update.set(UpdateState::CheckFailed(error)),
                    }
                }
            }
            Message::UpdateDownloading(done) => {
                if let UpdateState::Downloading(_, progress) = &mut *self.update.write() {
                    *progress = done;
                }
            }
            Message::UpdateDownloaded(result) => {
                let UpdateState::Downloading(update, _) = self.update.peek().clone() else {
                    return;
                };
                match result {
                    Ok(file) => {
                        self.update.set(UpdateState::Ready(update, file));
                        if self.nothing_to_lose() {
                            self.install_update();
                        }
                    }
                    Err(error) => self.update.set(UpdateState::Failed(update, error, None)),
                }
            }
            Message::UpdateInstalled(result) => match result {
                Ok(()) => restart(),
                Err(error) => {
                    let UpdateState::Installing(update) = self.update.peek().clone() else {
                        return;
                    };
                    let file = update::downloaded_file();
                    self.update.set(UpdateState::Failed(update, error, Some(file)));
                }
            },
        }
    }

    /// Called as each startup check comes in, in whatever order they do.
    fn skip_setup_if_ready(&mut self) {
        if !*self.set_up.peek() && (self.is_ready() || subly_core::demo::enabled()) {
            self.set_up.set(true);
        }
    }

    fn job_event(&mut self, id: JobId, event: Event) {
        let ended = matches!(event, Event::Finished { .. } | Event::Paused | Event::Failed(_));
        if matches!(event, Event::ModelReady { .. }) {
            // The engine may just have downloaded it.
            self.installed.set(installed_models());
        }
        let now = Instant::now();
        self.queue.write().apply(id, event, now);
        self.now.set(now);
        if ended {
            self.handle.set(None);
            self.pausing.set(false);
            let window = dioxus::desktop::window();
            if !window.is_focused() {
                use dioxus::desktop::tao::window::UserAttentionType;
                window.request_user_attention(Some(UserAttentionType::Informational));
            }
        }
    }

    pub fn run_next(mut self) {
        let held = self.download.peek().as_ref().filter(|d| d.is_running()).map(|d| d.model);
        // Checked first so an idle queue isn't marked as changed.
        if self.queue.peek().running().is_some() || self.queue.peek().jobs.is_empty() {
            return;
        }
        // Subly is about to restart.
        if matches!(*self.update.peek(), UpdateState::Installing(_)) {
            return;
        }
        let next = self.queue.write().start_next(held, Instant::now());
        if let Some((id, request)) = next {
            let sender = self.sender.peek().clone();
            self.pausing.set(false);
            self.handle.set(Some(pipeline::start(request, move |event| {
                let _ = sender.send(Message::Job(id, event));
            })));
        }
    }

    // ── Things the user does ────────────────────────────────────────────

    pub fn add_files(mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        self.draft.write().add(&paths, &self.queue.peek());
        self.screen.set(Screen::Home);
    }

    /// Turn the draft into jobs and show the first of them.
    pub fn start_draft(mut self) {
        let draft = std::mem::take(&mut *self.draft.write());
        let idle = self.queue.peek().running().is_none();
        let added = self.queue.write().add(&draft.files, &draft.notes, &self.settings.peek());
        if idle {
            self.queue.write().release();
        }
        self.run_next();
        if let Some(first) = added.first() {
            self.screen.set(Screen::Job(*first));
        }
    }

    pub fn pause(mut self) {
        if let Some(handle) = self.handle.peek().as_ref() {
            handle.pause();
        } else {
            return;
        }
        self.queue.write().hold();
        self.pausing.set(true);
    }

    /// Resume, retry, or start a waiting job now.
    pub fn run_now(mut self, id: JobId) {
        self.queue.write().move_to_front(id);
        self.run_next();
    }

    pub fn remove(mut self, id: JobId) {
        if self.queue.write().remove(id) && *self.screen.peek() == Screen::Job(id) {
            self.screen.set(Screen::Home);
        }
    }

    pub fn change_settings(mut self, change: impl FnOnce(&mut Settings)) {
        change(&mut self.settings.write());
        if let Err(e) = self.settings.peek().save() {
            eprintln!("couldn't save the settings: {e}");
        }
    }

    pub fn zoom(self, change: Zoom) {
        self.change_settings(|s| s.zoom = zoom::step(s.zoom, change));
    }

    /// `quiet` when it wasn't the user who asked.
    pub fn check_for_update(mut self, quiet: bool) {
        if !self.update.peek().is_settled() {
            return;
        }
        if !quiet {
            self.update.set(UpdateState::Checking);
        }
        self.in_background(move |_| Message::UpdateChecked { result: update::check(), quiet });
    }

    /// Download the new version. It installs itself right away unless that
    /// would interrupt something.
    pub fn start_update(mut self) {
        let update = match &*self.update.peek() {
            UpdateState::Available(u) | UpdateState::Failed(u, _, None) => u.clone(),
            _ => return,
        };
        self.update.set(UpdateState::Downloading(update.clone(), 0.0));
        self.in_background(move |sender| {
            let mut last = 0.0;
            Message::UpdateDownloaded(update::download(&update, |done| {
                if done - last >= 0.01 {
                    last = done;
                    let _ = sender.send(Message::UpdateDownloading(done));
                }
            }))
        });
    }

    pub fn install_update(mut self) {
        let UpdateState::Ready(update, file) = self.update.peek().clone() else { return };
        if self.queue.peek().running().is_some() {
            return;
        }
        self.update.set(UpdateState::Installing(update.clone()));
        self.in_background(move |_| {
            Message::UpdateInstalled(update::install_over_this_app(&file, &update))
        });
    }

    /// No video is chosen, waiting, paused or being worked on.
    fn nothing_to_lose(&self) -> bool {
        self.draft.peek().files.is_empty()
            && self.queue.peek().jobs.iter().all(|j| j.state.phase == Phase::Finished)
    }

    pub fn download_model(mut self, model: ModelId) {
        if self.download.peek().as_ref().is_some_and(|d| d.is_running()) {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.download.set(Some(ActiveDownload {
            model,
            progress: None,
            error: None,
            cancel: cancel.clone(),
        }));
        self.in_background(move |sender| {
            Message::DownloadEnded(models::download(model, &cancel, |progress| {
                let _ = sender.send(Message::Downloading(progress));
            }))
        });
    }

    pub fn cancel_download(self) {
        if let Some(d) = self.download.peek().as_ref() {
            d.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn delete_model(mut self, model: ModelId) {
        if let Err(e) = model.remove() {
            eprintln!("couldn't delete {}: {e}", model.spec().file);
        }
        self.installed.set(installed_models());
    }

    /// Check a pasted key with OpenAI and keep it if it works.
    pub fn save_key(mut self, secret: String) {
        self.key_error.set(None);
        self.key.set(KeyState::Saving);
        self.in_background(move |_| {
            let secret = secret.trim().to_string();
            // Shape first, so a slip of the clipboard isn't sent anywhere.
            let result = if key::looks_valid(&secret) { key::verify(&secret) } else { Ok(()) };
            Message::KeySaved(
                result
                    .and_then(|()| key::store(&secret))
                    .map(|()| ApiKey { secret, source: KeySource::Keychain }),
            )
        });
    }

    /// Everything needed for a job is in place.
    pub fn is_ready(&self) -> bool {
        let has_model =
            self.settings.read().model.is_some_and(|m| self.installed.read().contains(&m));
        has_model && matches!(*self.key.read(), KeyState::Ready { .. })
    }

    /// The current job is fetching a model itself, so a second download of
    /// the same file has to wait.
    pub fn engine_is_downloading(&self) -> bool {
        self.queue.read().running().is_some_and(|j| j.state.download.is_some())
    }
}

/// Close this version and open the one that has just taken its place.
fn restart() {
    if let Some(app) = update::running_app() {
        if let Err(e) = update::reopen_after_exit(&app) {
            eprintln!("couldn't reopen Subly: {e}");
        }
    }
    dioxus::desktop::window().close();
}

fn key_state(key: Option<ApiKey>) -> KeyState {
    match key {
        Some(k) => KeyState::Ready { masked: k.masked(), source: k.source },
        None => KeyState::Missing,
    }
}
