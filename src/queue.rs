use crate::engine::{self, CANCEL, Outcome, PAUSE, Progress, RUN, Request};
use rune::TextEdit;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc,
    },
    thread,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
pub enum Status {
    Queued,
    Downloading,
    Pausing,
    Cancelling,
    Paused,
    Cancelled,
    Completed,
    Failed,
}
impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Downloading => "Downloading",
            Self::Pausing => "Pausing",
            Self::Cancelling => "Cancelling",
            Self::Paused => "Paused",
            Self::Cancelled => "Cancelled",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct MirrorConfig {
    pub urls: Vec<String>,
    pub sha256: String,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    #[serde(default)]
    pub batch: String,
    #[serde(default = "normal_priority")]
    pub priority: u8,
    #[serde(default)]
    pub mirror: Option<MirrorConfig>,
    #[serde(default)]
    pub connections: Option<usize>,
    pub url: String,
    pub destination: PathBuf,
    pub status: Status,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub error: String,
    #[serde(skip)]
    pub speed: f64,
}
fn normal_priority() -> u8 {
    1
}
impl Job {
    pub fn name(&self) -> &str {
        self.destination
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("download")
    }
    pub fn host(&self) -> String {
        url::Url::parse(&self.url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default()
    }
    fn request(&self, segments: usize) -> Request {
        Request {
            url: self.url.clone(),
            destination: self.destination.clone(),
            id: self.id.clone(),
            segments: self
                .connections
                .filter(|v| matches!(v, 1 | 2 | 4))
                .unwrap_or(segments),
        }
    }
}
#[derive(Serialize, Deserialize)]
struct Saved {
    jobs: Vec<Job>,
    destination: PathBuf,
    segments: usize,
    parallel: usize,
    #[serde(default)]
    bandwidth: u64,
    #[serde(default)]
    start_after: u64,
}
struct Work {
    control: Arc<AtomicU8>,
    latest: Arc<Mutex<Option<Progress>>>,
    result: mpsc::Receiver<Outcome>,
}
enum WorkflowResult {
    Archive(Result<crate::workflows::ArchiveSummary, crate::workflows::WorkflowError>),
    Conversion(Result<PathBuf, crate::workflows::WorkflowError>),
}
struct WorkflowTask {
    id: String,
    receiver: mpsc::Receiver<WorkflowResult>,
    cancel: Arc<AtomicBool>,
}
pub struct FileDraft {
    pub name: TextEdit,
    pub directory: TextEdit,
}
pub struct State {
    pub logo: rune::Pixels,
    pub empty_art: rune::Pixels,
    pub show_add: bool,
    pub compose_dest: TextEdit,
    pub batch_label: TextEdit,
    pub mirror_mode: bool,
    pub mirror_sha: TextEdit,
    pub batch_folder: Option<String>,
    pub file_drafts: HashMap<String, FileDraft>,
    pub editing_file: Option<String>,
    pub review_files: bool,
    pub query: TextEdit,
    pub grouping: u8,
    pub collapsed: HashSet<String>,
    pub details: bool,
    pub archive_summary: Option<(String, crate::workflows::ArchiveSummary)>,
    workflow: Option<WorkflowTask>,
    local_control: Option<crate::integration::Control>,
    pub demo: bool,
    pub job_history: HashMap<String, Vec<f64>>,
    job_last: HashMap<String, u64>,
    pub history: Vec<f64>,
    pub rate: f64,
    pub session_bytes: u64,
    meter_at: Instant,
    meter_last: u64,
    pub url: TextEdit,
    pub destination: TextEdit,
    pub jobs: Vec<Job>,
    pub message: String,
    pub tab: usize,
    pub selected: Option<String>,
    pub segments: usize,
    pub parallel: usize,
    pub bandwidth: u64,
    pub start_after: u64,
    hold_bucket: u64,
    traffic: Arc<crate::traffic::Traffic>,
    work: HashMap<String, Work>,
    store: Option<PathBuf>,
    last_save: Instant,
}
fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}
fn store_path() -> Option<PathBuf> {
    let dir = home().join("Library/Application Support/BAM");
    let mut b = fs::DirBuilder::new();
    b.recursive(true).mode(0o700);
    b.create(&dir).ok()?;
    if !fs::symlink_metadata(&dir).ok()?.is_dir() {
        return None;
    }
    Some(dir.join("queue.json"))
}
impl State {
    pub fn new() -> Self {
        let synthetic = cfg!(test) || std::env::args().any(|a| a.starts_with("--"));
        let store = if synthetic { None } else { store_path() };
        let saved = store
            .as_ref()
            .and_then(|p| fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<Saved>(&b).ok());
        let default = home().join("Downloads");
        let (mut jobs, destination, segments, parallel, bandwidth, start_after) = saved
            .map(|s| {
                (
                    s.jobs,
                    s.destination,
                    s.segments.clamp(1, 4),
                    s.parallel.clamp(1, 2),
                    if crate::traffic::LIMITS.contains(&s.bandwidth) {
                        s.bandwidth
                    } else {
                        0
                    },
                    s.start_after,
                )
            })
            .unwrap_or((vec![], default, 4, 2, 0, 0));
        for j in &mut jobs {
            if matches!(
                j.status,
                Status::Downloading | Status::Pausing | Status::Cancelling | Status::Queued
            ) {
                j.status = Status::Paused;
            }
        }
        if std::env::args().any(|a| a == "--demo") {
            jobs = demo_jobs();
        }
        let demo = std::env::args().any(|a| a == "--demo");
        let icon = rune::TrayIcon::from_png_resized(include_bytes!("../assets/icon.png"), 160)
            .expect("BAM icon");
        let art =
            rune::TrayIcon::from_png_resized(include_bytes!("../assets/empty-state.png"), 480)
                .expect("BAM empty art");
        let meter_last = jobs.iter().map(|j| j.downloaded).sum();
        let show_add = false;
        let selected = jobs.first().map(|j| j.id.clone());
        let job_history = if demo {
            let mut h = HashMap::new();
            if let Some(id) = selected.as_ref() {
                h.insert(
                    id.clone(),
                    vec![
                        12.2e6, 13.4e6, 12.9e6, 16e6, 15.1e6, 16.8e6, 13.8e6, 16.1e6, 16.7e6,
                        15.2e6, 17.5e6, 18.4e6, 17e6, 18e6, 19.1e6, 17.9e6, 18.4e6,
                    ],
                );
            }
            h
        } else {
            HashMap::new()
        };
        Self {
            show_add,
            compose_dest: TextEdit::new(if demo {
                "/Downloads"
            } else {
                destination.to_str().unwrap_or("/Downloads")
            }),
            batch_label: TextEdit::new(""),
            mirror_mode: false,
            mirror_sha: TextEdit::new(""),
            batch_folder: None,
            file_drafts: HashMap::new(),
            editing_file: None,
            review_files: false,
            query: TextEdit::new(""),
            grouping: 0,
            collapsed: HashSet::new(),
            details: false,
            archive_summary: None,
            workflow: None,
            local_control: None,
            demo,
            job_history,
            job_last: HashMap::new(),
            logo: rune::Pixels::from_rgba(icon.width, icon.height, icon.rgba),
            empty_art: rune::Pixels::from_rgba(art.width, art.height, art.rgba),
            history: if demo {
                vec![
                    2.3e6, 3.4e6, 3.1e6, 5.6e6, 7.2e6, 6.9e6, 7.4e6, 8.2e6, 5.4e6, 9.0e6, 8.3e6,
                    9.4e6,
                ]
            } else {
                vec![]
            },
            rate: if demo { 9_400_000. } else { 0. },
            session_bytes: if demo { 340_000_000 } else { 0 },
            meter_at: Instant::now(),
            meter_last,
            url: TextEdit::new(""),
            destination: TextEdit::new(if demo {
                "/Downloads"
            } else {
                destination.to_str().unwrap_or("/Downloads")
            }),
            jobs,
            message: String::new(),
            tab: 0,
            selected,
            segments,
            parallel,
            bandwidth,
            start_after,
            hold_bucket: start_after.saturating_sub(unix_seconds()).div_ceil(60),
            traffic: Arc::new(crate::traffic::Traffic::new(bandwidth)),
            work: HashMap::new(),
            store,
            last_save: Instant::now(),
        }
    }
    pub fn open_add(&mut self) {
        self.tab = 0;
        self.show_add = true;
        self.review_files = false;
        self.editing_file = None;
        self.compose_dest = TextEdit::new(&self.destination.text);
        self.message.clear();
    }
    pub fn edit_file(&mut self, url: String, name: &str) {
        self.file_drafts
            .entry(url.clone())
            .or_insert_with(|| FileDraft {
                name: TextEdit::new(name),
                directory: TextEdit::new(""),
            });
        self.editing_file = Some(url);
        self.review_files = true;
    }
    pub fn default_file_name(url: &url::Url) -> String {
        let name = engine::safe_name(url);
        if crate::batch_suggestion::validate_name(&name).is_ok() {
            name
        } else {
            "download".into()
        }
    }
    pub fn batch_preview(&self) -> BatchPreview {
        parse_batch(&self.url.text, &self.jobs)
    }
    pub fn add(&mut self) {
        if self.store.is_none() {
            self.message = "Queue storage unavailable; open BAM normally".into();
            return;
        }
        let parsed = self.batch_preview();
        if parsed.urls.is_empty() || parsed.invalid > 0 || parsed.duplicates > 0 || parsed.overflow
        {
            self.message = "Review the links first. Remove invalid or duplicate entries.".into();
            return;
        }
        let dir = PathBuf::from(self.compose_dest.text.trim());
        let mirror = if self.mirror_mode {
            if let Err(e) = crate::mirrors::MirrorSet::parse(&self.url.text, &self.mirror_sha.text)
            {
                self.message = e.message().into();
                return;
            }
            if parsed.urls.len() < 2 || parsed.urls.len() > 8 {
                self.message = "A verified set needs two to eight distinct HTTP(S) links.".into();
                return;
            }
            Some(MirrorConfig {
                urls: parsed.urls.iter().map(|u| u.as_str().to_owned()).collect(),
                sha256: self.mirror_sha.text.trim().to_ascii_lowercase(),
            })
        } else {
            None
        };
        let batch = self
            .batch_label
            .text
            .trim()
            .chars()
            .take(80)
            .collect::<String>();
        let urls = if mirror.is_some() {
            parsed.urls.into_iter().take(1).collect()
        } else {
            parsed.urls
        };
        if self.enqueue(urls, dir, batch, !self.mirror_mode, mirror) {
            self.url = TextEdit::new("");
            self.batch_label = TextEdit::new("");
            self.batch_folder = None;
            self.mirror_mode = false;
            self.mirror_sha = TextEdit::new("");
            self.file_drafts.clear();
            self.editing_file = None;
            self.review_files = false;
            self.show_add = false;
        }
    }

    /// Called only by Rune's root paste handler (not focused text fields).
    /// Returns true when the composer needs focus for review.
    pub fn paste_links(&mut self, text: &str) -> bool {
        if self.show_add || self.tab == 3 {
            return false;
        }
        let parsed = parse_batch(text, &self.jobs);
        if parsed.overflow {
            self.message = "Too many pasted links. Use Add to review batches of up to 64.".into();
            return false;
        }
        if parsed.urls.is_empty() {
            self.message = if parsed.duplicates > 0 {
                "No new download links; duplicate links were skipped.".into()
            } else {
                "Clipboard has no valid HTTP(S) or anonymous FTP(S) file links.".into()
            };
            return false;
        }
        let dir = PathBuf::from(self.destination.text.trim());
        let ftp = parsed
            .urls
            .iter()
            .any(|u| matches!(u.scheme(), "ftp" | "ftps"));
        if ftp || parsed.invalid > 0 || parsed.duplicates > 0 || !dir.is_absolute() || !dir.is_dir()
        {
            let links = parsed
                .urls
                .iter()
                .map(url::Url::as_str)
                .collect::<Vec<_>>()
                .join("\n");
            // Preserve an unfinished draft from an earlier Cancel; review it together.
            let draft = if self.url.text.trim().is_empty() {
                links
            } else {
                format!("{}\n{links}", self.url.text.trim_end())
            };
            self.open_add();
            self.mirror_mode = false;
            self.url = TextEdit::new(&draft);
            self.message = if parsed.invalid > 0 || parsed.duplicates > 0 {
                format!(
                    "Review links: {} invalid and {} duplicate lines omitted.",
                    parsed.invalid, parsed.duplicates
                )
            } else if ftp {
                "Review FTP(S) links before enqueueing. Plain FTP is unencrypted.".into()
            } else {
                "Choose a destination before enqueueing pasted links.".into()
            };
            return true;
        }
        if self.enqueue(parsed.urls, dir, String::new(), false, None) {
            self.query = TextEdit::new("");
        }
        false
    }

    /// Commit the entire batch before scheduling any transfer.
    fn enqueue(
        &mut self,
        urls: Vec<url::Url>,
        dir: PathBuf,
        batch: String,
        custom: bool,
        mirror: Option<MirrorConfig>,
    ) -> bool {
        if self.store.is_none() {
            self.message = "Queue storage unavailable; open BAM normally".into();
            return false;
        }
        if !dir.is_absolute() || !dir.is_dir() {
            self.message = "Choose an existing absolute destination folder".into();
            return false;
        }
        let mut reserved = self
            .jobs
            .iter()
            .filter(|j| j.status != Status::Cancelled)
            .map(|j| j.destination.clone())
            .collect::<HashSet<_>>();
        // Validate every override before creating an explicitly selected subfolder.
        let mut specs = Vec::with_capacity(urls.len());
        for url in urls {
            let draft = if custom {
                self.file_drafts.get(url.as_str())
            } else {
                None
            };
            let name = draft
                .map(|d| d.name.text.clone())
                .unwrap_or_else(|| Self::default_file_name(&url));
            if let Err(err) = crate::batch_suggestion::validate_name(&name) {
                self.message = err;
                return false;
            }
            let override_dir = draft
                .map(|d| d.directory.text.trim())
                .filter(|d| !d.is_empty())
                .map(PathBuf::from);
            if override_dir
                .as_ref()
                .is_some_and(|p| !p.is_absolute() || !p.is_dir())
            {
                self.message = "Each file destination must be an existing absolute folder.".into();
                return false;
            }
            specs.push((url, name, override_dir));
        }
        let mut created_folder = None;
        let base = if custom && specs.iter().any(|(_, _, p)| p.is_none()) {
            if let Some(name) = &self.batch_folder {
                if let Err(err) = crate::batch_suggestion::validate_name(name) {
                    self.message = err;
                    return false;
                }
                let Ok(parent) = fs::canonicalize(&dir) else {
                    self.message = "Cannot access destination folder.".into();
                    return false;
                };
                let folder = parent.join(name);
                match fs::create_dir(&folder) {
                    Ok(()) => created_folder = Some(folder.clone()),
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(_) => {
                        self.message = "Cannot create the selected batch folder.".into();
                        return false;
                    }
                }
                if !fs::symlink_metadata(&folder).is_ok_and(|m| m.is_dir())
                    || fs::canonicalize(&folder).ok().as_ref() != Some(&folder)
                {
                    if let Some(p) = created_folder {
                        let _ = fs::remove_dir(p);
                    }
                    self.message =
                        "Selected batch folder is not a real directory beneath the destination."
                            .into();
                    return false;
                }
                folder
            } else {
                dir
            }
        } else {
            dir
        };
        let mut planned = Vec::with_capacity(specs.len());
        for (url, name, override_dir) in specs {
            match crate::batch_suggestion::allocate_path(
                override_dir.as_deref().unwrap_or(&base),
                &name,
                &mut reserved,
            ) {
                Ok(dest) => planned.push((url, dest)),
                Err(err) => {
                    if let Some(p) = created_folder {
                        let _ = fs::remove_dir(p);
                    }
                    self.message = err;
                    return false;
                }
            }
        }
        let mut created = Vec::new();
        let count = planned.len();
        for (url, dest) in planned {
            let id = uuid::Uuid::new_v4().to_string();
            created.push(id.clone());
            self.jobs.insert(
                0,
                Job {
                    id,
                    batch: batch.clone(),
                    priority: 1,
                    mirror: mirror.clone(),
                    connections: None,
                    url: url.into(),
                    destination: dest,
                    status: Status::Queued,
                    downloaded: 0,
                    total: None,
                    error: String::new(),
                    speed: 0.,
                },
            );
        }
        if !self.save() {
            let ids = created.into_iter().collect::<HashSet<_>>();
            self.jobs.retain(|j| !ids.contains(&j.id));
            if let Some(p) = created_folder {
                let _ = fs::remove_dir(p);
            }
            self.message = "Queue not saved. No downloads started.".into();
            return false;
        }
        self.selected = created.first().cloned();
        self.tab = 0;
        self.message = format!(
            "{count} download{} added",
            if count == 1 { "" } else { "s" }
        );
        self.schedule();
        true
    }
    pub fn set_priority(&mut self, id: &str, p: u8) {
        if let Some(j) = self
            .jobs
            .iter_mut()
            .find(|j| j.id == id && !matches!(j.status, Status::Completed | Status::Cancelled))
        {
            let old = j.priority;
            j.priority = p.min(2);
            if !self.save() {
                if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
                    j.priority = old;
                }
            }
        }
    }
    pub fn set_connections(&mut self, id: &str, value: Option<usize>) {
        if value.is_some_and(|v| !matches!(v, 1 | 2 | 4)) {
            return;
        }
        if let Some(j) = self.jobs.iter_mut().find(|j| {
            j.id == id && matches!(j.status, Status::Queued | Status::Paused | Status::Failed)
        }) {
            let old = j.connections;
            j.connections = value;
            if !self.save() {
                if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
                    j.connections = old;
                }
            }
        }
    }
    pub fn resume_all(&mut self) {
        for j in &mut self.jobs {
            if j.status == Status::Paused {
                if j.destination.exists() {
                    j.status = Status::Failed;
                    j.error = "Destination already exists; existing file kept".into()
                } else {
                    j.status = Status::Queued;
                    j.error.clear()
                }
            }
        }
        if self.save() {
            self.schedule();
        } else {
            for j in &mut self.jobs {
                if j.status == Status::Queued {
                    j.status = Status::Paused
                }
            }
        }
    }
    pub fn matches_query(&self, j: &Job) -> bool {
        let q = self.query.text.trim().to_lowercase();
        q.is_empty()
            || j.name().to_lowercase().contains(&q)
            || j.host().to_lowercase().contains(&q)
            || j.batch.to_lowercase().contains(&q)
    }
    pub fn pause(&mut self, id: &str) {
        if let Some(w) = self.work.get(id) {
            w.control.store(PAUSE, Ordering::Relaxed);
            if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
                j.status = Status::Pausing;
            }
        } else if let Some(j) = self
            .jobs
            .iter_mut()
            .find(|j| j.id == id && j.status == Status::Queued)
        {
            j.status = Status::Paused;
        }
        self.save();
    }
    pub fn resume(&mut self, id: &str) {
        if let Some(j) = self
            .jobs
            .iter_mut()
            .find(|j| j.id == id && matches!(j.status, Status::Paused | Status::Failed))
        {
            if j.destination.exists() {
                j.status = Status::Failed;
                j.error = "Destination already exists; existing file kept".into();
                self.save();
                return;
            }
            j.status = Status::Queued;
            j.error.clear();
        }
        if self.save() {
            self.schedule();
        } else if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
            j.status = Status::Paused;
        }
    }
    pub fn cancel(&mut self, id: &str) {
        if let Some(w) = self.work.get(id) {
            w.control.store(CANCEL, Ordering::Relaxed);
            if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
                j.status = Status::Cancelling;
            }
        } else if let Some(j) = self
            .jobs
            .iter_mut()
            .find(|j| j.id == id && !matches!(j.status, Status::Completed | Status::Cancelled))
        {
            engine::discard(&j.request(self.segments));
            j.status = Status::Cancelled;
            j.downloaded = 0;
        }
        self.save();
    }
    fn origin(raw: &str) -> Option<String> {
        url::Url::parse(raw)
            .ok()
            .map(|u| u.origin().ascii_serialization())
    }
    pub fn set_bandwidth(&mut self, rate: u64) {
        if !crate::traffic::LIMITS.contains(&rate) {
            return;
        }
        let old = self.bandwidth;
        self.bandwidth = rate;
        if self.save() {
            self.traffic.set_rate(rate);
            self.message = if rate == 0 {
                "Bandwidth limit removed".into()
            } else {
                format!("Aggregate bandwidth limit: {}/s", bytes(rate))
            };
        } else {
            self.bandwidth = old;
        }
    }
    pub fn hold_remaining(&self) -> u64 {
        self.start_after.saturating_sub(unix_seconds())
    }
    pub fn hold_starts(&mut self, minutes: u64) {
        let old = self.start_after;
        self.start_after = if minutes == 0 {
            0
        } else {
            unix_seconds().saturating_add(minutes.min(1440) * 60)
        };
        if self.save() {
            if minutes == 0 {
                self.message = "Queue starts released".into();
                self.schedule();
            } else {
                self.message =
                    format!("New starts held for {minutes} minutes; active transfers continue.");
            }
        } else {
            self.start_after = old;
        }
    }
    fn schedule(&mut self) -> bool {
        if self.store.is_none() || self.hold_remaining() > 0 {
            return false;
        }
        let mut changed = false;
        loop {
            if self.work.len() >= self.parallel {
                break;
            }
            let busy: Vec<_> = self
                .jobs
                .iter()
                .filter(|j| self.work.contains_key(&j.id))
                .filter_map(|j| Self::origin(&j.url))
                .collect();
            if self
                .jobs
                .iter()
                .any(|j| j.mirror.is_some() && self.work.contains_key(&j.id))
            {
                break;
            }
            let Some(index) = pending_index(&self.jobs, &busy) else {
                break;
            };
            if self.jobs[index].mirror.is_some() && !self.work.is_empty() {
                break;
            }
            if self.work.is_empty() {
                self.meter_at = Instant::now();
                self.meter_last = self.jobs.iter().map(|j| j.downloaded).sum();
            }
            self.jobs[index].status = Status::Downloading;
            if !self.save() {
                self.jobs[index].status = Status::Paused;
                return true;
            }
            let req = self.jobs[index].request(self.segments);
            let mirror = self.jobs[index].mirror.clone();
            let id = self.jobs[index].id.clone();
            self.job_last
                .insert(id.clone(), self.jobs[index].downloaded);
            self.job_history.remove(&id);
            let control = Arc::new(AtomicU8::new(RUN));
            let latest = Arc::new(Mutex::new(None));
            let lc = latest.clone();
            let cc = control.clone();
            let traffic = self.traffic.clone();
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let report = move |p| {
                    if let Ok(mut slot) = lc.lock() {
                        *slot = Some(p)
                    }
                };
                let outcome = if let Some(mirror) = mirror {
                    engine::download_verified(
                        req,
                        cc,
                        report,
                        traffic,
                        &mirror.urls,
                        &mirror.sha256,
                    )
                } else {
                    engine::download_limited(req, cc, report, traffic)
                };
                let _ = tx.send(outcome);
            });
            self.work.insert(
                id,
                Work {
                    control,
                    latest,
                    result: rx,
                },
            );
            changed = true;
        }
        if changed {
            self.save();
        }
        changed
    }
    pub fn tick(&mut self) -> bool {
        let bucket = self.hold_remaining().div_ceil(60);
        let mut changed =
            (bucket != self.hold_bucket) | self.collect_workflow() | self.collect_control();
        self.hold_bucket = bucket;
        let mut finished = vec![];
        for j in &mut self.jobs {
            let Some(w) = self.work.get(&j.id) else {
                continue;
            };
            if let Ok(mut p) = w.latest.lock() {
                if let Some(p) = p.take() {
                    j.downloaded = p.downloaded;
                    j.total = p.total;
                    j.speed = p.speed;
                    changed = true;
                }
            }
            match w.result.try_recv() {
                Ok(out) => {
                    j.speed = 0.;
                    match out {
                        Outcome::Completed(path) => {
                            j.destination = path;
                            j.status = Status::Completed;
                            if let Some(total) = j.total {
                                j.downloaded = total
                            }
                        }
                        Outcome::Paused => j.status = Status::Paused,
                        Outcome::Cancelled => {
                            j.status = Status::Cancelled;
                            j.downloaded = 0
                        }
                        Outcome::Failed(err) => {
                            j.status = Status::Failed;
                            j.error = err
                        }
                    }
                    finished.push(j.id.clone());
                    changed = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    j.status = Status::Failed;
                    j.error = "Transfer worker stopped".into();
                    finished.push(j.id.clone());
                    changed = true;
                }
                _ => {}
            }
        }
        for id in &finished {
            self.work.remove(id);
        }
        if !finished.is_empty() {
            self.save();
        } else if changed && self.last_save.elapsed().as_secs() >= 2 {
            self.save();
        }
        if (!self.work.is_empty() || !finished.is_empty())
            && self.meter_at.elapsed().as_secs_f64() >= 1.
        {
            let elapsed = self.meter_at.elapsed().as_secs_f64();
            for j in &self.jobs {
                if self.work.contains_key(&j.id) || finished.contains(&j.id) {
                    let prev = self
                        .job_last
                        .insert(j.id.clone(), j.downloaded)
                        .unwrap_or(j.downloaded);
                    let rate = j.downloaded.saturating_sub(prev) as f64 / elapsed;
                    let points = self.job_history.entry(j.id.clone()).or_default();
                    points.push(rate);
                    if points.len() > 30 {
                        points.remove(0);
                    }
                }
            }
            let current = self.jobs.iter().map(|j| j.downloaded).sum::<u64>();
            self.session_bytes = self
                .session_bytes
                .saturating_add(current.saturating_sub(self.meter_last));
            self.rate = current.saturating_sub(self.meter_last) as f64
                / self.meter_at.elapsed().as_secs_f64();
            self.meter_at = Instant::now();
            self.meter_last = current;
            self.history.push(self.rate);
            if self.history.len() > 30 {
                self.history.remove(0);
            }
            changed = true;
        }
        if self.work.is_empty() && !finished.is_empty() {
            let current = self.jobs.iter().map(|j| j.downloaded).sum::<u64>();
            self.session_bytes = self
                .session_bytes
                .saturating_add(current.saturating_sub(self.meter_last));
            self.meter_last = current;
            self.rate = 0.;
            self.history.push(0.);
            if self.history.len() > 30 {
                self.history.remove(0);
            }
            changed = true;
        }
        for id in finished {
            self.job_last.remove(&id);
        }
        changed | self.schedule()
    }
    pub fn pause_all(&mut self) {
        let ids: Vec<_> = self
            .jobs
            .iter()
            .filter(|j| matches!(j.status, Status::Downloading | Status::Queued))
            .map(|j| j.id.clone())
            .collect();
        for id in ids {
            self.pause(&id)
        }
    }
    pub fn local_control_enabled(&self) -> bool {
        self.local_control.is_some()
    }
    pub fn toggle_local_control(&mut self) {
        if self.demo || self.store.is_none() {
            self.message = "Local control is available only in the normal app.".into();
            return;
        }
        if self.local_control.take().is_some() {
            self.message = "Local control disabled".into();
        } else {
            match crate::integration::Control::enable() {
                Ok(control) => {
                    self.local_control = Some(control);
                    self.message = "Local control enabled for this session".into();
                }
                Err(e) => self.message = e,
            }
        }
    }
    fn collect_control(&mut self) -> bool {
        let Some(pending) = self
            .local_control
            .as_ref()
            .and_then(crate::integration::Control::try_recv)
        else {
            return false;
        };
        use crate::integration::{Command, Counts, Reply};
        let reply = match &pending.command {
            Command::Status => {
                let mut counts = Counts::default();
                for j in &self.jobs {
                    match j.status {
                        Status::Queued => counts.queued += 1,
                        Status::Downloading | Status::Pausing | Status::Cancelling => {
                            counts.active += 1
                        }
                        Status::Paused => counts.paused += 1,
                        Status::Failed => counts.failed += 1,
                        Status::Cancelled => counts.cancelled += 1,
                        Status::Completed => counts.completed += 1,
                    }
                }
                pending.reply(Reply::status(counts));
                return false;
            }
            Command::PauseAll => {
                self.pause_all();
                Reply::ok("Pause requested")
            }
            Command::ResumeAll => {
                self.resume_all();
                Reply::ok("Resume requested")
            }
            Command::ReviewLink { url } => {
                if self.show_add || !self.url.text.trim().is_empty() || self.demo {
                    Reply::error("Finish the current BAM draft first")
                } else {
                    self.open_add();
                    self.mirror_mode = false;
                    self.url = TextEdit::new(url);
                    self.message = "Review the browser link before enqueueing.".into();
                    Reply::ok("Link opened for review")
                }
            }
        };
        pending.reply(reply);
        true
    }
    pub fn workflow_busy(&self) -> bool {
        self.workflow.is_some()
    }
    pub fn preview_file(&mut self, id: &str) {
        if self.demo {
            return;
        }
        if let Some(j) = self
            .jobs
            .iter()
            .find(|j| j.id == id && j.status == Status::Completed)
        {
            if let Err(e) = crate::workflows::preview(&j.destination) {
                self.message = e.message().into();
            }
        }
    }
    pub fn file_workflow(&mut self, id: &str, convert: bool) {
        if self.demo || self.workflow.is_some() {
            return;
        }
        let Some(job) = self
            .jobs
            .iter()
            .find(|j| j.id == id && j.status == Status::Completed)
        else {
            return;
        };
        let path = job.destination.clone();
        let id = id.to_owned();
        let (sender, receiver) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        self.workflow = Some(WorkflowTask {
            id,
            receiver,
            cancel,
        });
        self.archive_summary = None;
        self.message = if convert {
            "Converting locally to M4A…".into()
        } else {
            "Reading ZIP directory…".into()
        };
        thread::spawn(move || {
            let result = if convert {
                let output = path.with_extension("m4a");
                WorkflowResult::Conversion(crate::workflows::convert_to_m4a(&path, &output, &token))
            } else {
                WorkflowResult::Archive(crate::workflows::inspect_zip(&path))
            };
            let _ = sender.send(result);
        });
    }
    pub fn cancel_workflow(&mut self) {
        if let Some(w) = &self.workflow {
            w.cancel.store(true, Ordering::Relaxed);
        }
    }
    fn collect_workflow(&mut self) -> bool {
        let Some(w) = &self.workflow else {
            return false;
        };
        let result = match w.receiver.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        let id = w.id.clone();
        self.workflow = None;
        match result {
            Some(WorkflowResult::Archive(Ok(summary))) => {
                self.archive_summary = Some((id, summary));
                self.message = "ZIP directory loaded. Contents not extracted.".into();
            }
            Some(WorkflowResult::Conversion(Ok(_))) => {
                self.message = "M4A conversion complete. Original kept.".into()
            }
            Some(WorkflowResult::Archive(Err(e)) | WorkflowResult::Conversion(Err(e))) => {
                self.message = e.message().into()
            }
            None => self.message = "Local file workflow stopped.".into(),
        }
        true
    }
    pub fn reveal(&mut self, id: &str) {
        if self.demo {
            return;
        }
        let Some(j) = self.jobs.iter().find(|j| j.id == id) else {
            return;
        };
        let result = if j.status == Status::Completed && j.destination.is_file() {
            std::process::Command::new("/usr/bin/open")
                .arg("-R")
                .arg(&j.destination)
                .spawn()
        } else if let Some(parent) = j.destination.parent() {
            std::process::Command::new("/usr/bin/open")
                .arg(parent)
                .spawn()
        } else {
            return;
        };
        if result.is_err() {
            self.message = "Finder could not reveal the destination".into();
        }
    }
    pub fn stop(&mut self) {
        self.local_control = None;
        self.cancel_workflow();
        for w in self.work.values() {
            let _ = w
                .control
                .compare_exchange(RUN, PAUSE, Ordering::Relaxed, Ordering::Relaxed);
        }
        for j in &mut self.jobs {
            if matches!(
                j.status,
                Status::Downloading | Status::Pausing | Status::Cancelling | Status::Queued
            ) {
                j.status = Status::Paused;
            }
        }
        self.save();
    }
    pub fn save(&mut self) -> bool {
        self.last_save = Instant::now();
        if let Some(path) = &self.store {
            let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
            let saved = Saved {
                jobs: self.jobs.clone(),
                destination: PathBuf::from(self.destination.text.trim()),
                segments: self.segments,
                parallel: self.parallel,
                bandwidth: self.bandwidth,
                start_after: self.start_after,
            };
            if let Ok(data) = serde_json::to_vec(&saved) {
                let result = (|| -> std::io::Result<()> {
                    let mut f = OpenOptions::new()
                        .create_new(true)
                        .write(true)
                        .mode(0o600)
                        .open(&tmp)?;
                    f.write_all(&data)?;
                    f.sync_all()?;
                    fs::rename(&tmp, path)?;
                    if let Some(parent) = path.parent() {
                        fs::File::open(parent)?.sync_all()?;
                    }
                    Ok(())
                })();
                if result.is_err() {
                    let _ = fs::remove_file(tmp);
                    self.message = "Could not save queue; changes are not durable".into();
                    return false;
                }
                return true;
            }
        }
        false
    }
}
fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
fn pending_index(jobs: &[Job], busy: &[String]) -> Option<usize> {
    let eligible = |j: &Job| {
        j.status == Status::Queued && !busy.contains(&State::origin(&j.url).unwrap_or_default())
    };
    #[cfg(feature = "blood-kernel")]
    {
        let scores = jobs
            .iter()
            .map(|j| {
                if eligible(j) {
                    u32::from(j.priority.min(2)) + 1
                } else {
                    0
                }
            })
            .collect::<Vec<_>>();
        crate::ranking::pick(&scores)
    }
    #[cfg(not(feature = "blood-kernel"))]
    {
        jobs.iter()
            .enumerate()
            .filter(|(_, j)| eligible(j))
            .max_by_key(|(i, j)| (j.priority.min(2), *i))
            .map(|(i, _)| i)
    }
}
pub const MAX_BATCH: usize = 64;
pub struct BatchPreview {
    pub urls: Vec<url::Url>,
    pub invalid: usize,
    pub duplicates: usize,
    pub overflow: bool,
}
fn parse_batch(text: &str, jobs: &[Job]) -> BatchPreview {
    let mut out = BatchPreview {
        urls: vec![],
        invalid: 0,
        duplicates: 0,
        overflow: false,
    };
    if text.len() > 128 * 1024 {
        out.overflow = true;
        return out;
    }
    let mut seen = jobs
        .iter()
        .filter(|j| !matches!(j.status, Status::Completed | Status::Cancelled))
        .flat_map(|j| {
            std::iter::once(j.url.as_str()).chain(
                j.mirror
                    .iter()
                    .flat_map(|m| m.urls.iter().map(String::as_str)),
            )
        })
        .filter_map(|raw| engine::validate_url(raw).ok())
        .map(|mut u| {
            u.set_fragment(None);
            u.to_string()
        })
        .collect::<HashSet<_>>();
    for (i, line) in text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .enumerate()
    {
        if i >= MAX_BATCH {
            out.overflow = true;
            break;
        }
        if line.len() > 8192 {
            out.invalid += 1;
            continue;
        }
        match engine::validate_url(line) {
            Ok(mut u) => {
                u.set_fragment(None);
                if !seen.insert(u.to_string()) {
                    out.duplicates += 1;
                } else {
                    out.urls.push(u);
                }
            }
            Err(_) => out.invalid += 1,
        }
    }
    out
}
fn demo_jobs() -> Vec<Job> {
    [
        (
            "DaVinci_Resolve.dmg",
            Status::Downloading,
            1_280_000_000,
            2_000_000_000,
            18_400_000.,
        ),
        (
            "sample-archive.zip",
            Status::Paused,
            623_000_000,
            2_000_000_000,
            0.,
        ),
        ("linux-build.iso", Status::Queued, 0, 1_400_000_000, 0.),
        (
            "reference-kit.zip",
            Status::Completed,
            2_400_000_000,
            2_400_000_000,
            0.,
        ),
    ]
    .into_iter()
    .map(|(name, status, downloaded, total, speed)| Job {
        id: uuid::Uuid::new_v4().to_string(),
        batch: if name == "reference-kit.zip" {
            "Reference".into()
        } else {
            "Studio assets".into()
        },
        priority: 1,
        mirror: None,
        connections: None,
        url: format!("https://downloads.example.invalid/{name}"),
        destination: PathBuf::from(format!("/Downloads/{name}")),
        status,
        downloaded,
        total: Some(total),
        error: String::new(),
        speed,
    })
    .collect()
}
pub fn bytes(n: u64) -> String {
    for (unit, size) in [("GB", 1_000_000_000), ("MB", 1_000_000), ("KB", 1000)] {
        if n >= size {
            return if unit == "GB" {
                format!("{:.2} {unit}", n as f64 / size as f64)
            } else {
                format!("{:.1} {unit}", n as f64 / size as f64)
            };
        }
    }
    format!("{n} B")
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    #[test]
    fn priority_never_bypasses_busy_origin_and_preserves_fifo_ties() {
        let mut jobs = demo_jobs();
        for j in &mut jobs {
            j.status = Status::Queued;
            j.priority = 1
        }
        jobs[0].priority = 2;
        jobs[0].url = "https://busy.invalid/a".into();
        jobs[1].priority = 2;
        jobs[1].url = "https://next.invalid/a".into();
        assert_eq!(pending_index(&jobs, &[]), Some(1));
        assert_eq!(
            pending_index(&jobs, &["https://next.invalid".into()]),
            Some(0)
        );
        assert_eq!(
            pending_index(
                &jobs,
                &["https://next.invalid".into(), "https://busy.invalid".into()]
            ),
            Some(3)
        );
    }
    #[test]
    fn batch_validation_is_bounded_deduped_and_preserves_query() {
        let jobs = demo_jobs();
        let p = parse_batch(
            "https://example.invalid/a.zip?token=1#one
https://example.invalid/a.zip?token=1#two
https://example.invalid/a.zip?token=2
file:///etc/passwd
https://downloads.example.invalid/DaVinci_Resolve.dmg",
            &jobs,
        );
        assert_eq!(p.urls.len(), 2);
        assert_eq!(p.invalid, 1);
        assert_eq!(p.duplicates, 2);
        assert_eq!(p.urls[0].query(), Some("token=1"));
        assert!(p.urls[0].fragment().is_none());
        let many = (0..MAX_BATCH + 1)
            .map(|i| format!("https://example.invalid/{i}"))
            .collect::<Vec<_>>()
            .join(
                "
",
            );
        assert!(parse_batch(&many, &[]).overflow);
    }
    #[test]
    fn scheduled_hold_is_durable_and_blocks_starts() {
        let dir = std::env::temp_dir().join(format!("bam-hold-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let mut s = State::new();
        s.store = Some(dir.join("queue.json"));
        s.destination = TextEdit::new(dir.to_str().unwrap());
        s.hold_starts(15);
        s.set_bandwidth(256 * 1024);
        assert!(!s.paste_links("https://example.invalid/hold.zip"));
        assert_eq!(s.jobs[0].status, Status::Queued);
        assert!(s.work.is_empty());
        assert!(!s.schedule());
        let saved: Saved =
            serde_json::from_slice(&fs::read(dir.join("queue.json")).unwrap()).unwrap();
        assert!(saved.start_after > unix_seconds());
        assert_eq!(saved.bandwidth, 256 * 1024);
        s.parallel = 0;
        s.hold_starts(0);
        assert_eq!(s.hold_remaining(), 0);
        assert!(s.work.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn queue_paste_directly_saves_valid_links_and_reviews_mixed_input() {
        let dir = std::env::temp_dir().join(format!("bam-paste-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let mut s = State::new();
        s.store = Some(dir.join("queue.json"));
        s.destination = TextEdit::new(dir.to_str().unwrap());
        s.parallel = 0; // Exercise persistence and queueing without starting network workers.
        assert!(
            !s.paste_links("https://example.invalid/a.zip?token=1\nhttps://example.invalid/b.zip")
        );
        assert_eq!(s.jobs.len(), 2);
        assert!(s.jobs.iter().all(|j| j.status == Status::Queued));
        assert!(s.work.is_empty());
        let saved: Saved =
            serde_json::from_slice(&fs::read(dir.join("queue.json")).unwrap()).unwrap();
        assert_eq!(saved.jobs.len(), 2);
        assert!(!s.show_add);
        assert!(!s.paste_links("https://example.invalid/a.zip?token=1"));
        assert_eq!(s.jobs.len(), 2);
        assert!(s.paste_links("invalid text\nhttps://example.invalid/c.zip"));
        assert!(s.show_add);
        assert_eq!(s.url.text, "https://example.invalid/c.zip");
        assert_eq!(s.jobs.len(), 2);
        assert!(s.message.contains("1 invalid"));
        assert!(!s.paste_links("https://example.invalid/d.zip"));
        assert_eq!(s.jobs.len(), 2);
        s.show_add = false;
        s.destination = TextEdit::new(dir.join("missing").to_str().unwrap());
        assert!(s.paste_links("https://example.invalid/e.zip"));
        assert_eq!(s.jobs.len(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn batch_confirmed_folder_and_per_file_override_commit_atomically() {
        let dir = std::env::temp_dir().join(format!("bam-batch-edit-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let extra = dir.join("other");
        fs::create_dir(&extra).unwrap();
        let mut s = State::new();
        s.store = Some(dir.join("queue.json"));
        s.destination = TextEdit::new(dir.to_str().unwrap());
        s.open_add();
        s.parallel = 0;
        s.url = TextEdit::new(
            "https://example.invalid/project/a.zip
https://example.invalid/project/b.zip",
        );
        assert_eq!(
            crate::batch_suggestion::suggest_folder(&s.batch_preview().urls).as_deref(),
            Some("project")
        );
        assert!(!dir.join("project").exists());
        s.batch_folder = Some("project".into());
        s.edit_file(
            "https://example.invalid/project/b.zip".into(),
            "renamed.zip",
        );
        let draft = s
            .file_drafts
            .get_mut("https://example.invalid/project/b.zip")
            .unwrap();
        draft.directory = TextEdit::new(extra.to_str().unwrap());
        draft.name = TextEdit::new("../bad");
        s.add();
        assert!(s.jobs.is_empty());
        assert!(!dir.join("project").exists());
        s.file_drafts
            .get_mut("https://example.invalid/project/b.zip")
            .unwrap()
            .name = TextEdit::new("renamed.zip");
        s.add();
        assert_eq!(s.jobs.len(), 2);
        assert!(dir.join("project").is_dir());
        assert!(
            s.jobs
                .iter()
                .any(|j| j.destination == fs::canonicalize(&extra).unwrap().join("renamed.zip"))
        );
        assert!(
            s.jobs
                .iter()
                .any(|j| j.destination
                    == fs::canonicalize(dir.join("project")).unwrap().join("a.zip"))
        );
        assert!(!s.show_add);
        assert!(s.file_drafts.is_empty());
        assert!(s.work.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn native_context_menu_changes_file_priority_and_next_connections() {
        let dir = std::env::temp_dir().join(format!("bam-context-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let mut s = State::new();
        s.store = Some(dir.join("queue.json"));
        s.jobs = vec![demo_jobs().remove(1)];
        s.selected = Some(s.jobs[0].id.clone());
        s.parallel = 0;
        let key = format!("download-{}", s.jobs[0].id);
        let mut rt = rune::Runtime::new(s, crate::ui::view, (960., 620.), rune::Env::default());
        rt.frame(0.);
        let (x, y) = rt.find(&key).unwrap();
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.1);
        assert!(rt.popup_menu().is_some());
        rt.resolve_popup(Some("priority-high")).unwrap();
        rt.frame(0.2);
        assert_eq!(rt.state.jobs[0].priority, 2);
        let (x, y) = rt.find(&key).unwrap();
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.3);
        assert!(rt.popup_menu().is_some());
        rt.resolve_popup(Some("connections-2")).unwrap();
        rt.frame(0.4);
        assert_eq!(rt.state.jobs[0].request(4).segments, 2);
        let saved: Saved =
            serde_json::from_slice(&fs::read(dir.join("queue.json")).unwrap()).unwrap();
        assert_eq!(saved.jobs[0].priority, 2);
        assert_eq!(saved.jobs[0].connections, Some(2));
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn local_control_app_reactor_reviews_link_without_starting_transfer() {
        let dir = PathBuf::from("/tmp").join(format!("bc-{}", uuid::Uuid::new_v4()));
        let mut b = fs::DirBuilder::new();
        b.mode(0o700);
        b.create(&dir).unwrap();
        let control_dir = dir.join("control");
        let mut s = State::new();
        s.store = Some(dir.join("queue.json"));
        s.parallel = 0;
        s.local_control =
            Some(crate::integration::Control::enable_at(control_dir.clone()).unwrap());
        let peer = control_dir.clone();
        let handle = thread::spawn(move || {
            crate::integration::call_at(
                &peer,
                crate::integration::Command::ReviewLink {
                    url: "https://example.invalid/browser.zip?token=safe-fixture".into(),
                },
            )
            .unwrap()
        });
        let start = Instant::now();
        while !handle.is_finished() && start.elapsed().as_secs() < 3 {
            s.tick();
            thread::sleep(std::time::Duration::from_millis(10));
        }
        let reply = handle.join().unwrap();
        assert!(reply.ok);
        assert!(s.show_add);
        assert_eq!(
            s.url.text,
            "https://example.invalid/browser.zip?token=safe-fixture"
        );
        assert!(s.jobs.is_empty());
        assert!(s.work.is_empty());
        s.stop();
        assert!(!control_dir.join("session.sock").exists());
        assert!(!control_dir.join("session.token").exists());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn verified_mirror_composer_creates_one_job_and_never_mixes_with_batch() {
        let dir = std::env::temp_dir().join(format!("bam-mirror-queue-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let mut s = State::new();
        s.store = Some(dir.join("queue.json"));
        s.destination = TextEdit::new(dir.to_str().unwrap());
        s.parallel = 0;
        s.open_add();
        s.mirror_mode = true;
        s.url = TextEdit::new(
            "https://example.invalid/file.zip
https://mirror.invalid/file.zip",
        );
        s.add();
        assert!(s.jobs.is_empty());
        s.mirror_sha =
            TextEdit::new("2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824");
        s.add();
        assert_eq!(s.jobs.len(), 1);
        assert_eq!(s.jobs[0].mirror.as_ref().unwrap().urls.len(), 2);
        assert!(!s.show_add);
        assert!(!s.mirror_mode);
        let saved: Saved =
            serde_json::from_slice(&fs::read(dir.join("queue.json")).unwrap()).unwrap();
        assert_eq!(saved.jobs[0].mirror.as_ref().unwrap().urls.len(), 2);
        assert!(!s.paste_links("https://mirror.invalid/file.zip"));
        assert_eq!(s.jobs.len(), 1);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn native_command_paste_routes_to_queue_or_focused_search() {
        let dir = std::env::temp_dir().join(format!("bam-native-paste-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let mut s = State::new();
        s.store = Some(dir.join("queue.json"));
        s.destination = TextEdit::new(dir.to_str().unwrap());
        s.parallel = 0;
        let mut rt = rune::Runtime::new(s, crate::ui::view, (960., 620.), rune::Env::default());
        rt.frame(0.0);
        rt.key(rune::KeyEvent::from(rune::Key::Command('v')));
        rt.frame(0.1);
        let reqs = rt.take_paste_requests();
        assert_eq!(reqs.len(), 1);
        assert!(rt.complete_paste(
            reqs[0].id,
            Some(rune::ClipboardContent::new(
                "https://example.invalid/native.zip"
            ))
        ));
        rt.frame(0.2);
        assert_eq!(rt.state.jobs.len(), 1);
        assert!(rt.state.work.is_empty());
        rt.update(|_, tx| tx.focus("search", false));
        rt.frame(0.3);
        rt.key(rune::KeyEvent::from(rune::Key::Command('v')));
        rt.frame(0.4);
        let reqs = rt.take_paste_requests();
        assert_eq!(reqs.len(), 1);
        assert!(rt.complete_paste(
            reqs[0].id,
            Some(rune::ClipboardContent::new(
                "https://example.invalid/search.zip"
            ))
        ));
        rt.frame(0.5);
        assert_eq!(rt.state.jobs.len(), 1);
        assert_eq!(rt.state.query.text, "https://example.invalid/search.zip");
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn batch_paths_reserve_existing_and_pending_names() {
        let dir = std::env::temp_dir().join(format!("bam-batch-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("file.zip"), b"keep").unwrap();
        let mut seen = HashSet::new();
        let a = crate::batch_suggestion::allocate_path(&dir, "file.zip", &mut seen).unwrap();
        let b = crate::batch_suggestion::allocate_path(&dir, "file.zip", &mut seen).unwrap();
        assert_ne!(a, b);
        assert_ne!(a.file_name().unwrap(), "file.zip");
        assert_eq!(fs::read(dir.join("file.zip")).unwrap(), b"keep");
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn old_queue_records_default_to_untagged_normal_priority() {
        let mut v = serde_json::to_value(demo_jobs()[0].clone()).unwrap();
        v.as_object_mut().unwrap().remove("batch");
        v.as_object_mut().unwrap().remove("priority");
        v.as_object_mut().unwrap().remove("mirror");
        v.as_object_mut().unwrap().remove("connections");
        let j: Job = serde_json::from_value(v).unwrap();
        assert!(j.batch.is_empty());
        assert_eq!(j.priority, 1);
    }
    #[test]
    fn speed_history_is_per_transfer_bounded_and_never_fabricated() {
        let mut s = State::new();
        s.jobs = demo_jobs();
        s.job_history.clear();
        let a = s.jobs[0].id.clone();
        let b = s.jobs[1].id.clone();
        let mut senders = vec![];
        for id in [&a, &b] {
            let (tx, rx) = mpsc::channel();
            senders.push(tx);
            s.work.insert(
                id.clone(),
                Work {
                    control: Arc::new(AtomicU8::new(RUN)),
                    latest: Arc::new(Mutex::new(None)),
                    result: rx,
                },
            );
            let job = s.jobs.iter().find(|j| &j.id == id).unwrap();
            s.job_last.insert(id.clone(), job.downloaded);
        }
        for _ in 0..35 {
            s.jobs[0].downloaded += 1_000;
            s.jobs[1].downloaded += 2_000;
            s.meter_at = Instant::now() - std::time::Duration::from_secs(2);
            s.tick();
        }
        assert_eq!(s.job_history[&a].len(), 30);
        assert_eq!(s.job_history[&b].len(), 30);
        assert!(s.job_history[&a].iter().all(|v| *v > 450. && *v <= 500.));
        assert!(s.job_history[&b].iter().all(|v| *v > 900. && *v <= 1000.));
        assert!(!s.job_history.contains_key(&s.jobs[2].id));
        drop(senders);
    }
    #[test]
    fn queue_is_private_and_failed_save_does_not_start_worker() {
        let dir = std::env::temp_dir().join(format!("bam-queue-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let mut s = State::new();
        s.store = Some(dir.join("queue.json"));
        s.destination = TextEdit::new(dir.to_str().unwrap());
        s.jobs = demo_jobs();
        assert!(s.save());
        let f = dir.join("queue.json");
        assert_eq!(
            fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let saved: Saved = serde_json::from_slice(&fs::read(&f).unwrap()).unwrap();
        assert_eq!(saved.jobs.len(), 4);
        for j in &mut s.jobs {
            if j.status == Status::Queued {
                j.status = Status::Paused;
            }
        }
        s.jobs[0].status = Status::Queued;
        s.store = Some(dir.join("missing/queue.json"));
        assert!(s.schedule());
        assert_eq!(s.jobs[0].status, Status::Paused);
        assert!(s.work.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn completed_destination_is_never_overwritten_on_resume() {
        let dir = std::env::temp_dir().join(format!("bam-queue-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let mut s = State::new();
        s.store = Some(dir.join("queue.json"));
        let mut j = demo_jobs().remove(0);
        j.destination = dir.join("file.bin");
        j.status = Status::Paused;
        fs::write(&j.destination, b"already exists").unwrap();
        let id = j.id.clone();
        s.jobs.push(j);
        s.resume(&id);
        assert_eq!(s.jobs[0].status, Status::Failed);
        assert!(s.work.is_empty());
        assert_eq!(fs::read(dir.join("file.bin")).unwrap(), b"already exists");
        fs::remove_dir_all(dir).unwrap();
    }
}
