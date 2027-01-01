//! Bounded HTTP transfer engine. No render state, credential logging or auto-execution.
use reqwest::{
    StatusCode,
    blocking::{Client, Response},
    header::{ACCEPT_ENCODING, CONTENT_RANGE, ETAG, IF_RANGE, RANGE, RETRY_AFTER},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU8, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use url::Url;
pub const RUN: u8 = 0;
pub const PAUSE: u8 = 1;
pub const CANCEL: u8 = 2;
const BUFFER: usize = 64 * 1024;
const MIN_SEGMENT: u64 = 1024 * 1024;
const MAX_FILE: u64 = i64::MAX as u64;
#[derive(Clone, Debug)]
pub struct Request {
    pub url: String,
    pub destination: PathBuf,
    pub id: String,
    pub segments: usize,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Progress {
    pub downloaded: u64,
    pub total: Option<u64>,
    pub speed: f64,
}
#[derive(Debug)]
pub enum Outcome {
    Completed(PathBuf),
    Paused,
    Cancelled,
    Failed(String),
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Representation {
    etag: String,
    total: u64,
    url: String,
    segments: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    Stopped,
    Changed,
    Network,
    Disk,
    Rejected,
}
type Result<T> = std::result::Result<T, Failure>;
fn check(control: &AtomicU8) -> Result<()> {
    if control.load(Ordering::Relaxed) == RUN {
        Ok(())
    } else {
        Err(Failure::Stopped)
    }
}
pub fn validate_url(raw: &str) -> std::result::Result<Url, String> {
    let u = Url::parse(raw.trim()).map_err(|_| "Enter a valid HTTP or HTTPS URL".to_string())?;
    if matches!(u.scheme(), "ftp" | "ftps") {
        return crate::ftp::validate(raw).map_err(|_| {
            "Use anonymous FTP(S) file URLs without credentials, query or fragments".into()
        });
    }
    if !matches!(u.scheme(), "http" | "https")
        || u.host_str().is_none()
        || !u.username().is_empty()
        || u.password().is_some()
    {
        return Err("Use HTTP(S) or anonymous FTP(S), without embedded credentials".into());
    }
    Ok(u)
}
pub fn safe_name(u: &Url) -> String {
    crate::filename::suggested(u)
}
fn client() -> Result<Client> {
    Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(120))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 8
                || !matches!(attempt.url().scheme(), "http" | "https")
                || !attempt.url().username().is_empty()
                || attempt.url().password().is_some()
                || attempt
                    .previous()
                    .last()
                    .is_some_and(|u| u.scheme() == "https" && attempt.url().scheme() != "https")
            {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|_| Failure::Network)
}
fn strong(r: &Response) -> Option<String> {
    let e = r.headers().get(ETAG)?.to_str().ok()?;
    if e.starts_with('"') && e.ends_with('"') && e.len() >= 2 {
        Some(e.into())
    } else {
        None
    }
}
fn parse_range(s: &str) -> Option<(u64, u64, u64)> {
    let (a, t) = s.strip_prefix("bytes ")?.split_once('/')?;
    let (b, e) = a.split_once('-')?;
    let (b, e, t) = (b.parse().ok()?, e.parse().ok()?, t.parse().ok()?);
    if b <= e && e < t && t <= MAX_FILE {
        Some((b, e, t))
    } else {
        None
    }
}
fn range_header(r: &Response) -> Option<(u64, u64, u64)> {
    parse_range(r.headers().get(CONTENT_RANGE)?.to_str().ok()?)
}
fn get(
    c: &Client,
    url: &str,
    range: Option<(u64, u64, &str)>,
    control: &AtomicU8,
) -> Result<Response> {
    for attempt in 0..3 {
        check(control)?;
        let mut q = c.get(url).header(ACCEPT_ENCODING, "identity");
        if let Some((a, b, e)) = range {
            q = q.header(RANGE, format!("bytes={a}-{b}"));
            if !e.is_empty() {
                q = q.header(IF_RANGE, e)
            }
        }
        match q.send() {
            Ok(r)
                if r.status() == StatusCode::TOO_MANY_REQUESTS || r.status().is_server_error() =>
            {
                let wait = r
                    .headers()
                    .get(RETRY_AFTER)
                    .and_then(|x| x.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(1 << attempt)
                    .min(3600);
                if wait > 30 {
                    return Err(Failure::Rejected);
                };
                if attempt == 2 {
                    return Err(Failure::Rejected);
                };
                for _ in 0..wait * 10 {
                    check(control)?;
                    thread::sleep(Duration::from_millis(100));
                }
            }
            Ok(r) => {
                if r.headers()
                    .get(reqwest::header::CONTENT_ENCODING)
                    .is_some_and(|v| v.as_bytes() != b"identity")
                {
                    return Err(Failure::Rejected);
                }
                return Ok(r);
            }
            Err(_) => {
                if attempt == 2 {
                    return Err(Failure::Network);
                };
                thread::sleep(Duration::from_millis(250 * (1 << attempt)));
            }
        }
    }
    Err(Failure::Network)
}
fn plan(total: u64, count: usize) -> Vec<(u64, u64)> {
    let n = count
        .clamp(1, 4)
        .min(total.div_ceil(MIN_SEGMENT).max(1) as usize);
    let width = crate::segment::width(total, n as u64);
    (0..n)
        .map(|i| {
            (
                i as u64 * width,
                ((i as u64 + 1).saturating_mul(width)).min(total) - 1,
            )
        })
        .collect()
}
fn scratch(req: &Request) -> Result<PathBuf> {
    if uuid::Uuid::parse_str(&req.id).is_err() {
        return Err(Failure::Disk);
    }
    let dir = req
        .destination
        .parent()
        .ok_or(Failure::Disk)?
        .join(format!(".bam-{}", req.id));
    if !dir.exists() {
        let mut b = fs::DirBuilder::new();
        b.mode(0o700);
        b.create(&dir).map_err(|_| Failure::Disk)?;
    }
    if !fs::symlink_metadata(&dir)
        .map_err(|_| Failure::Disk)?
        .is_dir()
    {
        return Err(Failure::Disk);
    };
    Ok(dir)
}
fn opened(p: &Path, append: bool) -> Result<File> {
    let mut o = OpenOptions::new();
    o.write(true).create(true).mode(0o600).custom_flags(0x100);
    if append {
        o.append(true);
    } else {
        o.truncate(true);
    }
    o.open(p).map_err(|_| Failure::Disk)
}
fn emit<F: Fn(Progress)>(
    progress: &F,
    done: &AtomicU64,
    total: Option<u64>,
    start: Instant,
    initial: u64,
) {
    let d = done.load(Ordering::Relaxed);
    progress(Progress {
        downloaded: d,
        total,
        speed: d.saturating_sub(initial) as f64 / start.elapsed().as_secs_f64().max(0.1),
    })
}
fn stream<F: Fn(Progress)>(
    mut r: Response,
    mut f: File,
    expected: Option<u64>,
    control: &AtomicU8,
    done: &AtomicU64,
    total: Option<u64>,
    start: Instant,
    initial: u64,
    progress: &F,
    traffic: &crate::traffic::Traffic,
) -> Result<()> {
    let mut buf = vec![0; BUFFER];
    let mut written = 0;
    loop {
        if let Err(e) = check(control) {
            f.sync_all().map_err(|_| Failure::Disk)?;
            return Err(e);
        }
        let n = r.read(&mut buf).map_err(|_| Failure::Network)?;
        if n == 0 {
            break;
        }
        if !traffic.acquire(n, control) {
            f.sync_all().map_err(|_| Failure::Disk)?;
            return Err(Failure::Stopped);
        }
        written += n as u64;
        if expected.is_some_and(|e| written > e) {
            return Err(Failure::Changed);
        }
        f.write_all(&buf[..n]).map_err(|_| Failure::Disk)?;
        done.fetch_add(n as u64, Ordering::Relaxed);
        emit(progress, done, total, start, initial);
    }
    if expected.is_some_and(|e| e != written) {
        return Err(Failure::Changed);
    }
    f.sync_all().map_err(|_| Failure::Disk)?;
    Ok(())
}
fn transfer<F: Fn(Progress) + Send + Sync>(
    req: &Request,
    control: &AtomicU8,
    progress: &F,
    dir: &Path,
    traffic: &crate::traffic::Traffic,
    resolve: &impl Fn(String) -> Option<PathBuf>,
) -> Result<PathBuf> {
    if Url::parse(&req.url).is_ok_and(|u| matches!(u.scheme(), "ftp" | "ftps")) {
        let output = dir.join("complete");
        let len = crate::ftp::transfer(
            &req.url,
            opened(&output, false)?,
            control,
            |n| traffic.acquire(n, control),
            |downloaded, speed| {
                progress(Progress {
                    downloaded,
                    total: None,
                    speed,
                })
            },
        )
        .map_err(|e| match e {
            crate::ftp::Error::Invalid => Failure::Rejected,
            crate::ftp::Error::Disk => Failure::Disk,
            crate::ftp::Error::Network => Failure::Network,
            crate::ftp::Error::Stopped => Failure::Stopped,
        })?;
        progress(Progress {
            downloaded: len,
            total: Some(len),
            speed: 0.,
        });
        return finalize(req, &output, control);
    }
    let c = client()?;
    let probe = get(&c, &req.url, Some((0, 0, "")), control)?;
    let probe_name = if matches!(probe.status(), StatusCode::OK | StatusCode::PARTIAL_CONTENT) {
        crate::filename::response_name(
            &Url::parse(&req.url).map_err(|_| Failure::Rejected)?,
            probe.url(),
            probe.headers(),
        )
    } else {
        None
    };
    let rep = if probe.status() == StatusCode::PARTIAL_CONTENT {
        match (range_header(&probe), strong(&probe)) {
            (Some((0, 0, total)), Some(etag)) if probe.content_length() == Some(1) => {
                Some(Representation {
                    etag,
                    total,
                    url: probe.url().as_str().into(),
                    segments: plan(total, req.segments).len(),
                })
            }
            _ => None,
        }
    } else {
        None
    };
    let sequential = if probe.status() == StatusCode::OK {
        Some(probe)
    } else {
        None
    };
    let done = AtomicU64::new(0);
    let start = Instant::now();
    if let Some(rep) = rep {
        let manifest = dir.join("manifest.json");
        let current = fs::read(&manifest)
            .ok()
            .and_then(|b| serde_json::from_slice::<Representation>(&b).ok());
        if current.as_ref() != Some(&rep) {
            for i in 0..4 {
                let _ = fs::remove_file(dir.join(format!("part-{i}")));
            }
            let mut f = opened(&manifest, false)?;
            f.write_all(&serde_json::to_vec(&rep).map_err(|_| Failure::Disk)?)
                .map_err(|_| Failure::Disk)?;
            f.sync_all().map_err(|_| Failure::Disk)?;
        }
        let ranges = plan(rep.total, rep.segments);
        let mut offsets = Vec::new();
        for (i, (a, b)) in ranges.iter().enumerate() {
            let p = dir.join(format!("part-{i}"));
            let len = fs::symlink_metadata(&p)
                .ok()
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .unwrap_or(0);
            if len > b - a + 1 {
                return Err(Failure::Disk);
            };
            offsets.push(len);
            done.fetch_add(len, Ordering::Relaxed);
        }
        let initial = done.load(Ordering::Relaxed);
        emit(progress, &done, Some(rep.total), start, initial);
        let result = thread::scope(|scope| {
            let mut handles = Vec::new();
            for (i, (&(a, b), &offset)) in ranges.iter().zip(&offsets).enumerate() {
                if a + offset > b {
                    continue;
                }
                let c = &c;
                let rep = &rep;
                let done = &done;
                handles.push(scope.spawn(move || {
                    check(control)?;
                    let p = dir.join(format!("part-{i}"));
                    let r = get(c, &req.url, Some((a + offset, b, &rep.etag)), control)?;
                    if r.status() != StatusCode::PARTIAL_CONTENT
                        || range_header(&r) != Some((a + offset, b, rep.total))
                        || strong(&r).as_ref() != Some(&rep.etag)
                        || r.url().as_str() != rep.url
                        || r.content_length() != Some(b - a - offset + 1)
                    {
                        return Err(Failure::Changed);
                    }
                    stream(
                        r,
                        opened(&p, true)?,
                        Some(b - a - offset + 1),
                        control,
                        done,
                        Some(rep.total),
                        start,
                        initial,
                        progress,
                        traffic,
                    )
                }));
            }
            let mut result = Ok(());
            for h in handles {
                match h.join().unwrap_or(Err(Failure::Network)) {
                    Err(Failure::Changed) => result = Err(Failure::Changed),
                    Err(e) if result.is_ok() => result = Err(e),
                    _ => {}
                }
            }
            result
        });
        match result {
            Ok(()) => {
                check(control)?;
                let output = dir.join("complete");
                let mut f = opened(&output, false)?;
                for i in 0..ranges.len() {
                    check(control)?;
                    let mut part =
                        File::open(dir.join(format!("part-{i}"))).map_err(|_| Failure::Disk)?;
                    let mut buf = [0u8; BUFFER];
                    loop {
                        check(control)?;
                        let n = part.read(&mut buf).map_err(|_| Failure::Disk)?;
                        if n == 0 {
                            break;
                        }
                        f.write_all(&buf[..n]).map_err(|_| Failure::Disk)?;
                    }
                }
                if f.metadata().map_err(|_| Failure::Disk)?.len() != rep.total {
                    return Err(Failure::Changed);
                }
                f.sync_all().map_err(|_| Failure::Disk)?;
                drop(f);
                return finalize_named(req, &output, control, probe_name, resolve);
            }
            Err(Failure::Changed) => {
                for i in 0..4 {
                    let _ = fs::remove_file(dir.join(format!("part-{i}")));
                }
                let _ = fs::remove_file(&manifest);
            }
            Err(e) => return Err(e),
        }
    }
    // Without stable ranges we restart fresh. Never append a 200 response.
    for i in 0..4 {
        let _ = fs::remove_file(dir.join(format!("part-{i}")));
    }
    let _ = fs::remove_file(dir.join("manifest.json"));
    check(control)?;
    done.store(0, Ordering::Relaxed);
    let output = dir.join("complete");
    let r = match sequential {
        Some(r) => r,
        None => get(&c, &req.url, None, control)?,
    };
    if r.status() != StatusCode::OK {
        return Err(Failure::Rejected);
    }
    let name = crate::filename::response_name(
        &Url::parse(&req.url).map_err(|_| Failure::Rejected)?,
        r.url(),
        r.headers(),
    );
    let total = r.content_length();
    if total.is_some_and(|t| t > MAX_FILE) {
        return Err(Failure::Rejected);
    }
    stream(
        r,
        opened(&output, false)?,
        total,
        control,
        &done,
        total,
        Instant::now(),
        0,
        progress,
        traffic,
    )?;
    finalize_named(req, &output, control, name, resolve)
}
fn finalize_named(
    req: &Request,
    path: &Path,
    control: &AtomicU8,
    name: Option<String>,
    resolve: &impl Fn(String) -> Option<PathBuf>,
) -> Result<PathBuf> {
    check(control)?;
    let mut resolved = req.clone();
    if let Some(name) = name {
        resolved.destination = resolve(name).ok_or(Failure::Disk)?;
        if resolved.destination.parent() != req.destination.parent() {
            return Err(Failure::Disk);
        }
    }
    finalize(&resolved, path, control)
}
fn finalize(req: &Request, path: &Path, control: &AtomicU8) -> Result<PathBuf> {
    check(control)?;
    fs::hard_link(path, &req.destination).map_err(|_| Failure::Disk)?;
    if let Some(parent) = req.destination.parent() {
        let _ = File::open(parent).and_then(|f| f.sync_all());
    }
    Ok(req.destination.clone())
}
#[cfg(test)]
pub fn download<F: Fn(Progress) + Send + Sync>(
    req: Request,
    control: Arc<AtomicU8>,
    progress: F,
) -> Outcome {
    download_limited(
        req,
        control,
        progress,
        Arc::new(crate::traffic::Traffic::new(0)),
    )
}
pub fn download_limited<F: Fn(Progress) + Send + Sync>(
    req: Request,
    control: Arc<AtomicU8>,
    progress: F,
    traffic: Arc<crate::traffic::Traffic>,
) -> Outcome {
    let dest = req.destination.clone();
    download_named(req, control, progress, traffic, move |_| Some(dest.clone()))
}
pub fn download_named<F: Fn(Progress) + Send + Sync>(
    req: Request,
    control: Arc<AtomicU8>,
    progress: F,
    traffic: Arc<crate::traffic::Traffic>,
    resolve: impl Fn(String) -> Option<PathBuf>,
) -> Outcome {
    if validate_url(&req.url).is_err() {
        return Outcome::Failed("Invalid download URL".into());
    }
    let dir = match scratch(&req) {
        Ok(x) => x,
        Err(_) => return Outcome::Failed("Cannot create private transfer workspace".into()),
    };
    match transfer(&req, &control, &progress, &dir, &traffic, &resolve) {
        Ok(p) => {
            let _ = fs::remove_dir_all(&dir);
            Outcome::Completed(p)
        }
        Err(_) if control.load(Ordering::Relaxed) == CANCEL => {
            let _ = fs::remove_dir_all(&dir);
            Outcome::Cancelled
        }
        Err(_) if control.load(Ordering::Relaxed) == PAUSE => Outcome::Paused,
        Err(e) => Outcome::Failed(
            match e {
                Failure::Disk => {
                    "Cannot write destination (existing file, permissions or disk space)"
                }
                Failure::Network => "Network interrupted; retry to resume",
                Failure::Rejected => "Server refused the request",
                Failure::Changed => "Server response changed; retry safely",
                Failure::Stopped => "Transfer stopped",
            }
            .into(),
        ),
    }
}
pub fn download_torrent<F: Fn(Progress) + Send + Sync>(
    req: Request,
    control: Arc<AtomicU8>,
    progress: F,
    traffic: Arc<crate::traffic::Traffic>,
    metainfo: &Path,
    peer: &str,
    expected: [u8; 20],
) -> Outcome {
    let torrent = match crate::torrent::read_metainfo(metainfo) {
        Ok(t) if t.info_hash() == expected => t,
        Ok(_) => return Outcome::Failed("Torrent metadata changed; add the file again.".into()),
        Err(e) => return Outcome::Failed(e.message().into()),
    };
    let peer = match crate::torrent::parse_peer(peer) {
        Ok(p) => p,
        Err(e) => return Outcome::Failed(e.message().into()),
    };
    let dir = match scratch(&req) {
        Ok(d) => d,
        Err(_) => return Outcome::Failed("Cannot create private transfer workspace".into()),
    };
    let output = dir.join("complete");
    let file = match opened(&output, false) {
        Ok(f) => f,
        Err(_) => return Outcome::Failed("Cannot write temporary destination.".into()),
    };
    let result = crate::torrent::transfer(
        &torrent,
        peer,
        file,
        &control,
        |n| traffic.acquire(n, &control),
        |downloaded, total, speed| {
            progress(Progress {
                downloaded,
                total: Some(total),
                speed,
            })
        },
    );
    match result {
        Ok(len) if len == torrent.total => match finalize(&req, &output, &control) {
            Ok(p) => {
                let _ = fs::remove_dir_all(&dir);
                Outcome::Completed(p)
            }
            Err(_) if control.load(Ordering::Relaxed) == CANCEL => {
                let _ = fs::remove_dir_all(&dir);
                Outcome::Cancelled
            }
            Err(_) if control.load(Ordering::Relaxed) == PAUSE => Outcome::Paused,
            Err(_) => {
                Outcome::Failed("Cannot publish torrent destination; existing file kept.".into())
            }
        },
        Err(_) if control.load(Ordering::Relaxed) == CANCEL => {
            let _ = fs::remove_dir_all(&dir);
            Outcome::Cancelled
        }
        Err(_) if control.load(Ordering::Relaxed) == PAUSE => Outcome::Paused,
        Err(e) => Outcome::Failed(e.message().into()),
        _ => Outcome::Failed("Torrent length did not match metadata.".into()),
    }
}
pub fn download_verified<F: Fn(Progress) + Send + Sync>(
    req: Request,
    control: Arc<AtomicU8>,
    progress: F,
    traffic: Arc<crate::traffic::Traffic>,
    urls: &[String],
    sha256: &str,
) -> Outcome {
    use crate::mirrors::{MirrorError, MirrorSet};
    let set = match MirrorSet::parse(&urls.join("\n"), sha256) {
        Ok(set) => set,
        Err(e) => return Outcome::Failed(e.message().into()),
    };
    let result = crate::mirrors::fetch_verified(
        &set,
        &req.destination,
        &control,
        |url, destination| {
            let attempt = Request {
                url: url.as_str().into(),
                destination: destination.to_owned(),
                id: uuid::Uuid::new_v4().to_string(),
                segments: req.segments,
            };
            match download_limited(attempt, control.clone(), &progress, traffic.clone()) {
                Outcome::Completed(_) => Ok(()),
                Outcome::Paused | Outcome::Cancelled => Err(MirrorError::Stopped),
                Outcome::Failed(_) => Err(MirrorError::Transfer),
            }
        },
        |_, _| progress(Progress::default()),
    );
    match result {
        Ok(path) => Outcome::Completed(path),
        Err(_) if control.load(Ordering::Relaxed) == CANCEL => Outcome::Cancelled,
        Err(_) if control.load(Ordering::Relaxed) == PAUSE => Outcome::Paused,
        Err(e) => Outcome::Failed(e.message().into()),
    }
}
pub fn discard(req: &Request) {
    if uuid::Uuid::parse_str(&req.id).is_ok() {
        if let Some(parent) = req.destination.parent() {
            let path = parent.join(format!(".bam-{}", req.id));
            if fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
                let _ = fs::remove_dir_all(path);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn range_and_names() {
        assert_eq!(parse_range("bytes 0-9/10"), Some((0, 9, 10)));
        assert!(parse_range("bytes 0-10/10").is_none());
        assert!(validate_url("file:///etc/passwd").is_err());
        assert!(validate_url("https://secret@host/x").is_err());
        assert_eq!(
            safe_name(&validate_url("https://example.org/../../.unsafe?q=secret").unwrap()),
            "download"
        );
    }
    #[test]
    fn segments_cover_exactly() {
        for n in [1, 100, 1024 * 1024, 9 * 1024 * 1024 + 7, MAX_FILE] {
            let p = plan(n, 4);
            assert_eq!(p.first().unwrap().0, 0);
            assert_eq!(p.last().unwrap().1, n - 1);
            assert!(p.windows(2).all(|w| w[0].1 + 1 == w[1].0));
        }
    }
}

#[cfg(test)]
mod http_fixture {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::AtomicBool;
    const SIZE: usize = 4 * 1024 * 1024 + 7;
    struct Server {
        url: String,
        stop: Arc<AtomicBool>,
        thread: Option<thread::JoinHandle<()>>,
        ranges: Arc<AtomicU64>,
    }
    impl Drop for Server {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }
    fn serve(
        mut conn: TcpStream,
        data: Arc<Vec<u8>>,
        mode: u8,
        delay: u64,
        ranges: Arc<AtomicU64>,
    ) {
        conn.set_nonblocking(false).unwrap();
        let _ = conn.set_read_timeout(Some(Duration::from_secs(2)));
        let mut header = Vec::new();
        let mut b = [0];
        while header.len() < 8192 && conn.read_exact(&mut b).is_ok() {
            header.push(b[0]);
            if header.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let h = String::from_utf8_lossy(&header);
        let range = h
            .lines()
            .find_map(|l| {
                l.to_ascii_lowercase()
                    .strip_prefix("range: bytes=")
                    .map(str::to_owned)
            })
            .and_then(|s| {
                let (a, b) = s.split_once('-')?;
                Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?))
            });
        let selected = range.filter(|_| !matches!(mode, 1 | 5));
        let selected = selected.filter(|(a, b)| a <= b && *b < data.len());
        let (a, z, status, extra) = if let Some((a, b)) = selected {
            ranges.fetch_add(1, Ordering::Relaxed);
            if mode == 2 && b != 0 {
                (0, data.len() - 1, "200 OK", String::new())
            } else {
                (
                    a,
                    b,
                    "206 Partial Content",
                    format!("Content-Range: bytes {a}-{b}/{}\r\n", data.len()),
                )
            }
        } else {
            (0, data.len() - 1, "200 OK", String::new())
        };
        let etag = if mode == 3 && z != 0 {
            "\"changed\""
        } else {
            "\"fixed\""
        };
        let naming = if mode == 4 {
            "Content-Disposition: attachment; filename*=UTF-8''Fixture%20Video.mp4\r\nContent-Type: video/mp4\r\n"
        } else if mode == 5 {
            "Content-Type: video/mp4\r\n"
        } else {
            ""
        };
        let head = format!(
            "HTTP/1.1 {status}\r\nConnection: close\r\nETag: {etag}\r\nContent-Length: {}\r\n{extra}{naming}\r\n",
            z - a + 1
        );
        if conn.write_all(head.as_bytes()).is_err() {
            return;
        }
        for chunk in data[a..=z].chunks(64 * 1024) {
            if conn.write_all(chunk).is_err() {
                break;
            }
            if delay > 0 {
                thread::sleep(Duration::from_millis(delay));
            }
        }
    }
    fn server(mode: u8, delay: u64) -> (Server, Arc<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let data = Arc::new(
            (0..SIZE)
                .map(|i| ((i * 17 + i / 31) % 251) as u8)
                .collect::<Vec<_>>(),
        );
        let stop = Arc::new(AtomicBool::new(false));
        let ranges = Arc::new(AtomicU64::new(0));
        let d = data.clone();
        let s = stop.clone();
        let r = ranges.clone();
        let t = thread::spawn(move || {
            while !s.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((conn, _)) => {
                        let d = d.clone();
                        let r = r.clone();
                        thread::spawn(move || serve(conn, d, mode, delay, r));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(_) => break,
                }
            }
        });
        (
            Server {
                url: format!("http://{addr}/fixture.bin"),
                stop,
                thread: Some(t),
                ranges,
            },
            data,
        )
    }
    fn request(s: &Server, segments: usize) -> (Request, PathBuf) {
        let dir = std::env::temp_dir().join(format!("bam-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        (
            Request {
                url: s.url.clone(),
                destination: dir.join("file.bin"),
                id: uuid::Uuid::new_v4().to_string(),
                segments,
            },
            dir,
        )
    }
    fn complete(req: Request, expected: &[u8], control: Arc<AtomicU8>) {
        let p = req.destination.clone();
        let outcome = download(req, control, |_| {});
        assert!(matches!(outcome, Outcome::Completed(_)), "{outcome:?}");
        assert_eq!(fs::read(p).unwrap(), expected);
    }
    #[test]
    fn response_filename_and_exact_bytes_in_range_and_stream_transfers() {
        for mode in [4, 5] {
            let (server, data) = server(mode, 0);
            let (mut req, dir) = request(&server, 4);
            req.url = format!("{}/opaque/", server.url.trim_end_matches("/fixture.bin"));
            req.destination = dir.join("download");
            let selected = if mode == 4 {
                "Fixture Video.mp4"
            } else {
                "download.mp4"
            };
            let expected = dir.join(selected);
            let dest = expected.clone();
            let outcome = download_named(
                req,
                Arc::new(AtomicU8::new(RUN)),
                |_| {},
                Arc::new(crate::traffic::Traffic::new(0)),
                |name| {
                    assert_eq!(name, selected);
                    Some(dest.clone())
                },
            );
            assert!(matches!(outcome, Outcome::Completed(p) if p == expected));
            assert_eq!(fs::read(expected).unwrap(), *data);
            assert!(!dir.join("download").exists());
            fs::remove_dir_all(dir).unwrap();
        }
    }
    #[test]
    fn segmented_and_fallback_byte_integrity() {
        for mode in 0..=3 {
            eprintln!("fixture mode={mode}");
            let (s, data) = server(mode, 0);
            let (req, dir) = request(&s, 4);
            complete(req, &data, Arc::new(AtomicU8::new(RUN)));
            if mode == 0 {
                assert!(s.ranges.load(Ordering::Relaxed) >= 3);
            }
            if mode == 1 {
                assert_eq!(s.ranges.load(Ordering::Relaxed), 0);
            }
            fs::remove_dir_all(dir).unwrap();
        }
    }
    #[test]
    fn aggregate_bandwidth_limits_multiple_real_transfers() {
        let (s, data) = server(0, 0);
        let (a, dir_a) = request(&s, 4);
        let (b, dir_b) = request(&s, 4);
        let traffic = Arc::new(crate::traffic::Traffic::new(5 * 1024 * 1024));
        let start = Instant::now();
        thread::scope(|scope| {
            for req in [a, b] {
                let traffic = traffic.clone();
                let expected = data.clone();
                scope.spawn(move || {
                    let path = req.destination.clone();
                    assert!(matches!(
                        download_limited(req, Arc::new(AtomicU8::new(RUN)), |_| {}, traffic),
                        Outcome::Completed(_)
                    ));
                    assert_eq!(fs::read(path).unwrap(), *expected);
                });
            }
        });
        assert!(start.elapsed() >= Duration::from_millis(1500));
        eprintln!("8 MiB aggregate at 5 MiB/s: {:?}", start.elapsed());
        fs::remove_dir_all(dir_a).unwrap();
        fs::remove_dir_all(dir_b).unwrap();
    }
    #[test]
    fn pause_resume_and_no_overwrite() {
        let (s, data) = server(0, 3);
        let (req, dir) = request(&s, 4);
        let c = Arc::new(AtomicU8::new(RUN));
        let cc = c.clone();
        let out = download(req.clone(), c.clone(), |p| {
            if p.downloaded > SIZE as u64 / 5 {
                cc.store(PAUSE, Ordering::Relaxed);
            }
        });
        assert!(matches!(out, Outcome::Paused), "{out:?}");
        assert!(!req.destination.exists());
        c.store(RUN, Ordering::Relaxed);
        complete(req.clone(), &data, c.clone());
        let second = download(req, c, |_| {});
        assert!(matches!(second, Outcome::Failed(_)));
        assert_eq!(fs::read(dir.join("file.bin")).unwrap(), *data);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn cancel_removes_only_own_partial() {
        let (s, _) = server(0, 3);
        let (req, dir) = request(&s, 4);
        fs::write(dir.join("keep"), b"keep").unwrap();
        let c = Arc::new(AtomicU8::new(CANCEL));
        assert!(matches!(download(req, c, |_| {}), Outcome::Cancelled));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn read_timeout_is_idle_not_total_duration() {
        let (s, data) = server(1, 12);
        let (req, dir) = request(&s, 1);
        let c = Client::builder()
            .connect_timeout(Duration::from_secs(1))
            .timeout(Duration::from_millis(300))
            .build()
            .unwrap();
        let control = AtomicU8::new(RUN);
        let r = get(&c, &req.url, None, &control).unwrap();
        let f = opened(&req.destination, false).unwrap();
        let began = Instant::now();
        let done = AtomicU64::new(0);
        stream(
            r,
            f,
            Some(SIZE as u64),
            &control,
            &done,
            Some(SIZE as u64),
            began,
            0,
            &|_| {},
            &crate::traffic::Traffic::new(0),
        )
        .unwrap();
        assert!(began.elapsed() > Duration::from_millis(300));
        assert_eq!(fs::read(&req.destination).unwrap(), *data);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    #[ignore = "local synthetic throughput benchmark"]
    fn measured_local_throughput() {
        for delay in [0, 12] {
            for segments in [1, 4] {
                let (s, data) = server(0, delay);
                let (req, dir) = request(&s, segments);
                let start = Instant::now();
                complete(req, &data, Arc::new(AtomicU8::new(RUN)));
                println!(
                    "local delay_ms_per_64KiB={delay} segments={segments} bytes={SIZE} elapsed_ms={} byte-for-byte verified",
                    start.elapsed().as_millis()
                );
                fs::remove_dir_all(dir).unwrap();
            }
        }
    }
}
