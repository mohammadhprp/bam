//! Anonymous FTP(S) transport. The system curl binary handles FTP protocol/TLS;
//! the existing BAM engine owns scratch files, finalization, and shared limits.
use std::{
    fs::File,
    io::{Read, Write},
    process::{Command, Stdio},
    sync::atomic::{AtomicU8, Ordering},
    thread,
    time::{Duration, Instant},
};
use url::Url;
const BUFFER: usize = 64 * 1024;
const MAX_FILE: u64 = i64::MAX as u64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Invalid,
    Network,
    Disk,
    Stopped,
}

// Anonymous file transfers only; directories and FTP URL command modifiers are
// not accepted. Reject decoded control chars before handing the URL to curl.
pub fn validate(raw: &str) -> Result<Url, Error> {
    if raw.chars().any(char::is_control) {
        return Err(Error::Invalid);
    }
    let u = Url::parse(raw.trim()).map_err(|_| Error::Invalid)?;
    if !matches!(u.scheme(), "ftp" | "ftps")
        || u.host_str().is_none()
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
        || u.path().ends_with('/')
        || u.path().is_empty()
    {
        return Err(Error::Invalid);
    }
    let path = u.path().as_bytes();
    let mut decoded = Vec::with_capacity(path.len());
    let mut i = 0;
    while i < path.len() {
        if path[i] == b'%' && i + 2 < path.len() {
            let hex = std::str::from_utf8(&path[i + 1..i + 3]).map_err(|_| Error::Invalid)?;
            let byte = u8::from_str_radix(hex, 16).map_err(|_| Error::Invalid)?;
            decoded.push(byte);
            i += 3;
        } else {
            decoded.push(path[i]);
            i += 1;
        }
    }
    if decoded.iter().any(|b| b.is_ascii_control() || *b == b';') || decoded.last() == Some(&b'/') {
        return Err(Error::Invalid);
    }
    Ok(u)
}

fn stopped(control: &AtomicU8) -> bool {
    control.load(Ordering::Relaxed) != 0
}

// Never hand the URL as a command-line argument (process list visibility). No
// shell, .curlrc, netrc, active FTP, redirects, ambient proxies, or raw stderr.
fn config_url(u: &Url) -> String {
    let escaped = u.as_str().replace('\\', "\\\\").replace('"', "\\\"");
    format!("url = \"{escaped}\"\n")
}

/// Copy one FTP object into a caller-owned, securely opened temporary file.
/// Resume restarts from byte zero: FTP has no strong HTTP-equivalent validator.
/// The limiter closure is shared across all HTTP and FTP transfer workers.
/// Progress total is unknown until completion; the caller may update it then.
pub fn transfer(
    raw: &str,
    mut file: File,
    control: &AtomicU8,
    acquire: impl Fn(usize) -> bool + Sync,
    progress: impl Fn(u64, f64) + Sync,
) -> Result<u64, Error> {
    let u = validate(raw)?;
    if stopped(control) {
        return Err(Error::Stopped);
    }
    let mut child = Command::new("/usr/bin/curl")
        .args([
            "--disable",
            "--config",
            "-",
            "--silent",
            "--globoff",
            "--proto",
            "=ftp,ftps",
            "--noproxy",
            "*",
            "--user",
            "anonymous:bam@localhost",
            "--ftp-skip-pasv-ip",
            "--connect-timeout",
            "15",
            "--speed-time",
            "30",
            "--speed-limit",
            "1",
            "--output",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Error::Network)?;
    // FTPS uses implicit TLS and curl's default peer/hostname verification.
    // Plain FTP is deliberately anonymous and should be marked unencrypted in UI.
    let setup = child
        .stdin
        .take()
        .ok_or(Error::Network)
        .and_then(|mut stdin| {
            stdin
                .write_all(config_url(&u).as_bytes())
                .map_err(|_| Error::Network)
        });
    if let Err(e) = setup {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    let mut stdout = match child.stdout.take() {
        Some(s) => s,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::Network);
        }
    };
    thread::scope(|scope| {
        let acquire = &acquire;
        let progress = &progress;
        let mut reader = Some(scope.spawn(move || -> Result<u64, Error> {
            let start = Instant::now();
            let mut count = 0u64;
            let mut buf = [0u8; BUFFER];
            progress(0, 0.);
            loop {
                if stopped(control) {
                    return Err(Error::Stopped);
                }
                let n = stdout.read(&mut buf).map_err(|_| Error::Network)?;
                if n == 0 {
                    break;
                }
                if !acquire(n) || stopped(control) {
                    return Err(Error::Stopped);
                }
                count = count
                    .checked_add(n as u64)
                    .filter(|c| *c <= MAX_FILE)
                    .ok_or(Error::Disk)?;
                file.write_all(&buf[..n]).map_err(|_| Error::Disk)?;
                progress(count, count as f64 / start.elapsed().as_secs_f64().max(0.1));
            }
            file.sync_all().map_err(|_| Error::Disk)?;
            Ok(count)
        }));
        let mut data = None;
        let mut eof_at = None;
        let status = loop {
            if stopped(control) {
                let _ = child.kill();
                let _ = child.wait();
                break Err(Error::Stopped);
            }
            if reader.as_ref().is_some_and(|r| r.is_finished()) {
                let result = reader.take().unwrap().join().unwrap_or(Err(Error::Network));
                if result.is_err() {
                    let _ = child.kill();
                    let _ = child.wait();
                    return result;
                }
                data = Some(result);
                eof_at = Some(Instant::now());
            }
            if eof_at.is_some_and(|at| at.elapsed() > Duration::from_secs(30)) {
                let _ = child.kill();
                let _ = child.wait();
                break Err(Error::Network);
            }
            match child.try_wait() {
                Ok(Some(s)) => {
                    break if s.success() {
                        Ok(())
                    } else {
                        Err(Error::Network)
                    };
                }
                Ok(None) => thread::sleep(Duration::from_millis(25)),
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(Error::Network);
                }
            }
        };
        let data =
            data.unwrap_or_else(|| reader.take().unwrap().join().unwrap_or(Err(Error::Network)));
        if stopped(control) {
            return Err(Error::Stopped);
        }
        let len = data?;
        status?;
        Ok(len)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
        sync::atomic::AtomicU64,
    };

    #[test]
    fn ftp_urls_are_anonymous_objects_only() {
        for bad in [
            "ftp://u:secret@host/a",
            "ftps://host/",
            "ftp://host/a%0d%0aNOOP",
            "ftp://host/a;type=d",
            "ftp://host/a%3btype=d",
            "ftp://host/a%2f",
            "ftp://host/a?q=1",
            "file:///etc/passwd",
            "ftp://host/a\nb",
        ] {
            assert!(validate(bad).is_err(), "{bad}");
        }
        assert!(validate("ftp://host/path/a%20b.zip").is_ok());
        assert!(validate("ftps://host/archive.zip").is_ok());
    }

    fn serve(listener: TcpListener, bytes: &'static [u8], hold: bool) {
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let (mut control, _) = loop {
            match listener.accept() {
                Ok(pair) => break pair,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(20))
                }
                Err(e) => panic!("fixture accept: {e}"),
            }
        };
        control.set_nonblocking(false).unwrap();
        control
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut read = BufReader::new(control.try_clone().unwrap());
        writeln!(control, "220 fixture\r").unwrap();
        let mut passive: Option<TcpListener> = None;
        loop {
            let mut line = String::new();
            if read.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            let cmd = line
                .trim_end()
                .split_once(' ')
                .map(|x| x.0)
                .unwrap_or(line.trim_end());
            let reply = match cmd {
                "USER" => "331 password\r".to_string(),
                "PASS" => "230 welcome\r".to_string(),
                "PWD" => "257 \"/\"\r".to_string(),
                "TYPE" | "CWD" => "200 type set\r".to_string(),
                "SIZE" => format!("213 {}\r", bytes.len()),
                "EPSV" => {
                    let l = TcpListener::bind("127.0.0.1:0").unwrap();
                    let port = l.local_addr().unwrap().port();
                    passive = Some(l);
                    format!("229 Entering Extended Passive Mode (|||{port}|)\r")
                }
                "PASV" => {
                    let l = TcpListener::bind("127.0.0.1:0").unwrap();
                    let port = l.local_addr().unwrap().port();
                    passive = Some(l);
                    format!(
                        "227 Entering Passive Mode (127,0,0,1,{},{})\r",
                        port / 256,
                        port % 256
                    )
                }
                "RETR" => {
                    if writeln!(control, "150 opening\r").is_err() {
                        break;
                    }
                    let (mut stream, _) = passive.take().unwrap().accept().unwrap();
                    let _ = stream.write_all(bytes);
                    if hold {
                        thread::sleep(Duration::from_millis(350));
                    }
                    drop(stream);
                    "226 complete\r".to_string()
                }
                "QUIT" => {
                    let _ = writeln!(control, "221 bye\r");
                    break;
                }
                _ => "200 okay\r".to_string(),
            };
            if writeln!(control, "{reply}").is_err() {
                break;
            }
        }
    }

    fn fixture(hold: bool) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "ftp://127.0.0.1:{}/fixture.bin",
            listener.local_addr().unwrap().port()
        );
        let worker = thread::spawn(move || serve(listener, b"BAM anonymous fixture", hold));
        (url, worker)
    }
    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("bam-ftp-{}-{name}", std::process::id()))
    }
    #[test]
    fn downloads_anonymous_ftp_fixture() {
        let (url, worker) = fixture(false);
        let path = temp("download");
        let control = AtomicU8::new(0);
        let progress = AtomicU64::new(0);
        let result = transfer(
            &url,
            File::create(&path).unwrap(),
            &control,
            |_| true,
            |bytes, _| {
                progress.store(bytes, Ordering::Relaxed);
            },
        );
        worker.join().unwrap();
        assert_eq!(result, Ok(21));
        assert_eq!(std::fs::read(&path).unwrap(), b"BAM anonymous fixture");
        assert_eq!(progress.load(Ordering::Relaxed), 21);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn cancels_stalled_ftp_fixture() {
        let (url, worker) = fixture(true);
        let path = temp("cancel");
        let control = AtomicU8::new(0);
        thread::scope(|s| {
            s.spawn(|| {
                thread::sleep(Duration::from_millis(150));
                control.store(2, Ordering::Relaxed);
            });
            assert_eq!(
                transfer(
                    &url,
                    File::create(&path).unwrap(),
                    &control,
                    |_| true,
                    |_, _| {}
                ),
                Err(Error::Stopped)
            );
        });
        worker.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }
}
