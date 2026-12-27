//! Session-only local control. No TCP listener, automatic start or background
//! browser access. Commands cross the UI boundary as a bounded channel.
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const MAX_FRAME: usize = 16 * 1024;
const MAX_LINK: usize = 8192;
const WAIT: Duration = Duration::from_secs(2);
const SO_TIMEOUT: Duration = Duration::from_millis(500);
type Result<T> = std::result::Result<T, String>;

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Status,
    PauseAll,
    ResumeAll,
    ReviewLink { url: String },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    token: String,
    command: Command,
}

#[derive(Serialize, Deserialize, Default, PartialEq, Eq, Debug)]
pub struct Counts {
    pub queued: usize,
    pub active: usize,
    pub paused: usize,
    pub failed: usize,
    pub cancelled: usize,
    pub completed: usize,
}

#[derive(Serialize, Deserialize)]
pub struct Reply {
    pub ok: bool,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counts: Option<Counts>,
}

impl Reply {
    pub fn ok(message: &str) -> Self {
        Self {
            ok: true,
            message: message.into(),
            counts: None,
        }
    }
    pub fn error(message: &str) -> Self {
        Self {
            ok: false,
            message: message.into(),
            counts: None,
        }
    }
    pub fn status(counts: Counts) -> Self {
        Self {
            ok: true,
            message: "BAM is running".into(),
            counts: Some(counts),
        }
    }
}

pub struct Pending {
    pub command: Command,
    reply: mpsc::SyncSender<Reply>,
    expires: Instant,
}

impl Pending {
    pub fn expired(&self) -> bool {
        Instant::now() >= self.expires
    }
    pub fn reply(self, result: Reply) {
        let _ = self.reply.try_send(result);
    }
}

pub struct Control {
    dir: PathBuf,
    requests: mpsc::Receiver<Pending>,
    stopping: Arc<AtomicBool>,
}

unsafe extern "C" {
    fn geteuid() -> u32;
}
// SAFETY: geteuid has no arguments, pointers, or side effects.
fn uid() -> u32 {
    unsafe { geteuid() }
}

fn local_dir() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").ok_or("Home directory unavailable")?;
    Ok(PathBuf::from(home).join("Library/Application Support/BAM/control"))
}

fn is_private_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|m| m.is_dir() && m.uid() == uid() && m.mode() & 0o077 == 0)
}

fn ensure_dir(path: &Path) -> Result<()> {
    let mut b = DirBuilder::new();
    b.mode(0o700);
    match b.create(path) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(_) => return Err("Couldn't create private control directory".into()),
    }
    if !is_private_dir(path) {
        return Err("Control directory is not privately owned".into());
    }
    Ok(())
}

fn token_equal(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.bytes().zip(b.bytes()).fold(0u8, |x, (l, r)| x | (l ^ r)) == 0
}

pub fn validate_link(raw: &str) -> Result<String> {
    if raw.len() > MAX_LINK
        || raw.is_empty()
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("A single bounded HTTP(S) link is required".into());
    }
    let parsed = url::Url::parse(raw).map_err(|_| "Invalid HTTP(S) link")?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err("Only HTTP(S) links without embedded credentials are accepted".into());
    }
    Ok(parsed.into())
}

fn read_frame(input: &mut impl Read) -> Result<Vec<u8>> {
    let mut len = [0; 4];
    input
        .read_exact(&mut len)
        .map_err(|_| "Incomplete message")?;
    let len = u32::from_ne_bytes(len) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err("Message too large or empty".into());
    }
    let mut bytes = vec![0; len];
    input
        .read_exact(&mut bytes)
        .map_err(|_| "Incomplete message")?;
    Ok(bytes)
}

fn write_frame(output: &mut impl Write, data: &[u8]) -> Result<()> {
    if data.is_empty() || data.len() > MAX_FRAME {
        return Err("Invalid message size".into());
    }
    output
        .write_all(&(data.len() as u32).to_ne_bytes())
        .map_err(|_| "Write failed")?;
    output.write_all(data).map_err(|_| "Write failed")?;
    output.flush().map_err(|_| "Write failed")?;
    Ok(())
}

/// A single absolute deadline, even if a peer tries to trickle input.
struct TimedRead<'a> {
    stream: &'a mut UnixStream,
    expires: Instant,
}
impl Read for TimedRead<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if Instant::now() >= self.expires {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match self.stream.read(buf) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                other => return other,
            }
        }
    }
}

fn read_socket_frame(stream: &mut UnixStream, timeout: Duration) -> Result<Vec<u8>> {
    stream
        .set_nonblocking(true)
        .map_err(|_| "Control connection failed")?;
    let result = read_frame(&mut TimedRead {
        stream,
        expires: Instant::now() + timeout,
    });
    // A peer may already have closed after its response; buffered data is valid.
    let _ = stream.set_nonblocking(false);
    result
}

fn private_file(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|m| m.is_file() && m.uid() == uid() && m.mode() & 0o077 == 0 && m.len() == 36)
}

fn handle(stream: &mut UnixStream, token: &str, sender: &mpsc::SyncSender<Pending>) -> Reply {
    let bytes = match read_socket_frame(stream, SO_TIMEOUT) {
        Ok(bytes) => bytes,
        Err(_) => return Reply::error("Invalid message"),
    };
    let req: Request = match serde_json::from_slice(&bytes) {
        Ok(req) => req,
        Err(_) => return Reply::error("Invalid command"),
    };
    if !token_equal(&req.token, token) {
        return Reply::error("Authentication failed");
    }
    let command = match req.command {
        Command::ReviewLink { url } => match validate_link(&url) {
            Ok(url) => Command::ReviewLink { url },
            Err(_) => return Reply::error("Invalid download link"),
        },
        command => command,
    };
    let (tx, rx) = mpsc::sync_channel(1);
    let expires = Instant::now() + WAIT;
    if sender
        .try_send(Pending {
            command,
            reply: tx,
            expires,
        })
        .is_err()
    {
        return Reply::error("BAM is busy");
    }
    rx.recv_timeout(WAIT)
        .unwrap_or_else(|_| Reply::error("BAM did not respond"))
}

impl Control {
    /// Opt into a same-account session. It is not persisted in Settings.
    pub fn enable() -> Result<Self> {
        let path = local_dir()?;
        Self::enable_at(path)
    }

    pub(crate) fn enable_at(dir: PathBuf) -> Result<Self> {
        ensure_dir(&dir)?;
        let socket = dir.join("session.sock");
        let key_path = dir.join("session.token");
        // A second running instance or a stale previously crashed session
        // must not be silently displaced.
        if fs::symlink_metadata(&key_path).is_ok() || fs::symlink_metadata(&socket).is_ok() {
            return Err(
                "A control session is already present. Close BAM before clearing a stale session."
                    .into(),
            );
        }
        let token = uuid::Uuid::new_v4().to_string();
        let listener = UnixListener::bind(&socket).map_err(|_| "Couldn't start local control")?;
        let setup = (|| -> io::Result<()> {
            fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
            listener.set_nonblocking(true)?;
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&key_path)?;
            file.write_all(token.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();
        if setup.is_err() {
            let _ = fs::remove_file(&socket);
            // key may have been created by us; avoid deleting any other file.
            if private_file(&key_path)
                && fs::read_to_string(&key_path).ok().as_deref() == Some(token.as_str())
            {
                let _ = fs::remove_file(&key_path);
            }
            return Err("Couldn't protect control session".into());
        }
        let (sender, requests) = mpsc::sync_channel(4);
        let stopping = Arc::new(AtomicBool::new(false));
        let done = Arc::clone(&stopping);
        thread::spawn(move || {
            while !done.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_write_timeout(Some(SO_TIMEOUT));
                        let reply = handle(&mut stream, &token, &sender);
                        if let Ok(data) = serde_json::to_vec(&reply) {
                            let _ = write_frame(&mut stream, &data);
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(25))
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Self {
            dir,
            requests,
            stopping,
        })
    }

    /// The UI reactor owns the queue. Expired work is never executed.
    pub fn try_recv(&self) -> Option<Pending> {
        while let Ok(req) = self.requests.try_recv() {
            if !req.expired() {
                return Some(req);
            }
        }
        None
    }
}
impl Drop for Control {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        let _ = fs::remove_file(self.dir.join("session.sock"));
        let _ = fs::remove_file(self.dir.join("session.token"));
    }
}

pub(crate) fn call_at(dir: &Path, command: Command) -> Result<Reply> {
    if !is_private_dir(dir) {
        return Err("Enable local control in BAM Settings first".into());
    }
    let token_path = dir.join("session.token");
    let socket = dir.join("session.sock");
    if !private_file(&token_path)
        || !fs::symlink_metadata(&socket)
            .is_ok_and(|m| m.file_type().is_socket() && m.uid() == uid() && m.mode() & 0o077 == 0)
    {
        return Err("Enable local control in BAM Settings first".into());
    }
    let token = fs::read_to_string(token_path).map_err(|_| "Control session unavailable")?;
    let mut stream = UnixStream::connect(socket).map_err(|_| "BAM control unavailable")?;
    stream
        .set_write_timeout(Some(SO_TIMEOUT))
        .map_err(|_| "Control connection failed")?;
    let bytes = serde_json::to_vec(&Request { token, command }).map_err(|_| "Invalid command")?;
    write_frame(&mut stream, &bytes)?;
    let response = read_socket_frame(&mut stream, WAIT + SO_TIMEOUT)?;
    serde_json::from_slice(&response).map_err(|_| "Invalid control reply".into())
}

fn call(command: Command) -> Reply {
    local_dir()
        .and_then(|dir| call_at(&dir, command))
        .unwrap_or_else(|_| Reply::error("Enable local control in BAM Settings first"))
}

fn native_host(input: &mut impl Read, output: &mut impl Write) -> Result<()> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct BrowserLink {
        url: String,
    }
    let response = match read_frame(input)
        .and_then(|bytes| {
            serde_json::from_slice::<BrowserLink>(&bytes)
                .map_err(|_| "Invalid browser request".into())
        })
        .and_then(|msg| validate_link(&msg.url))
    {
        Ok(url) => call(Command::ReviewLink { url }),
        Err(_) => Reply::error("Invalid download link"),
    };
    let data = serde_json::to_vec(&response).map_err(|_| "Invalid response")?;
    write_frame(output, &data)
}

/// Call before constructing Rune App, for explicit CLI/native-host modes.
pub fn dispatch_cli() -> Option<i32> {
    let args: Vec<_> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--native-host") => Some(
            if native_host(&mut io::stdin().lock(), &mut io::stdout().lock()).is_ok() {
                0
            } else {
                1
            },
        ),
        Some("--control") => {
            let command = match args.get(2).map(String::as_str) {
                Some("status") => Command::Status,
                Some("pause-all") => Command::PauseAll,
                Some("resume-all") => Command::ResumeAll,
                Some("review") => {
                    let mut input = String::new();
                    if io::stdin()
                        .take(MAX_LINK as u64 + 2)
                        .read_to_string(&mut input)
                        .is_err()
                    {
                        eprintln!("Invalid download link");
                        return Some(2);
                    }
                    match validate_link(input.trim()) {
                        Ok(url) => Command::ReviewLink { url },
                        Err(_) => {
                            eprintln!("Invalid download link");
                            return Some(2);
                        }
                    }
                }
                _ => {
                    eprintln!(
                        "Usage: bam --control status|pause-all|resume-all|review (read URL from stdin)"
                    );
                    return Some(2);
                }
            };
            let reply = call(command);
            if let Ok(json) = serde_json::to_string(&reply) {
                println!("{json}");
            }
            Some(if reply.ok { 0 } else { 1 })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    fn tmp() -> PathBuf {
        // Short name for the Unix-domain socket path limit on macOS.
        PathBuf::from("/tmp").join(format!("bam-{}", &uuid::Uuid::new_v4().to_string()[..12]))
    }
    #[test]
    fn local_session_authentication_and_closure() {
        let dir = tmp();
        assert!(call_at(&dir, Command::Status).is_err());
        let control = Control::enable_at(dir.clone()).unwrap();
        assert!(Control::enable_at(dir.clone()).is_err());
        let socket = dir.join("session.sock");
        let mut stream = UnixStream::connect(&socket).unwrap();
        let bytes = serde_json::to_vec(&Request {
            token: "wrong".into(),
            command: Command::PauseAll,
        })
        .unwrap();
        write_frame(&mut stream, &bytes).unwrap();
        let reply: Reply = serde_json::from_slice(&read_frame(&mut stream).unwrap()).unwrap();
        assert!(!reply.ok);
        assert!(control.try_recv().is_none());
        let path = dir.clone();
        let client = thread::spawn(move || call_at(&path, Command::Status).unwrap());
        let deadline = Instant::now() + WAIT;
        let request = loop {
            if let Some(req) = control.try_recv() {
                break req;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        };
        assert!(matches!(request.command, Command::Status));
        request.reply(Reply::status(Counts {
            completed: 1,
            ..Counts::default()
        }));
        let response = client.join().unwrap();
        assert_eq!(response.counts.unwrap().completed, 1);
        drop(control);
        assert!(!socket.exists());
        assert!(!dir.join("session.token").exists());
        assert!(call_at(&dir, Command::Status).is_err());
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn malformed_and_credential_links_rejected_without_echo() {
        for raw in [
            "file:///etc/passwd",
            "https://secret@site.test/a",
            "https://user:pass@site.test/a",
            "javascript:alert(1)",
            "https://site.test/a\nhttps://site.test/b",
        ] {
            assert!(validate_link(raw).is_err());
        }
        assert_eq!(
            validate_link("https://example.test/file?q=private").unwrap(),
            "https://example.test/file?q=private"
        );
        let mut input =
            Cursor::new([(MAX_FRAME as u32 + 1).to_ne_bytes().to_vec(), vec![1]].concat());
        assert!(read_frame(&mut input).is_err());
        let mut output = vec![];
        let payload = br#"{"url":"https://u:secret@example.test/x"}"#;
        let mut data = vec![];
        write_frame(&mut data, payload).unwrap();
        native_host(&mut Cursor::new(data), &mut output).unwrap();
        assert!(!String::from_utf8_lossy(&output).contains("secret"));
    }
    #[test]
    fn private_storage_required() {
        let dir = tmp();
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Control::enable_at(dir.clone()).is_err());
        fs::remove_dir(dir).unwrap();
    }
}
