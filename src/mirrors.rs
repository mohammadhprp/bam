//! Verified failover for manually supplied equivalent artifact mirrors.
//! Each mirror is fetched into private scratch; never splice bytes across
//! origins, trust a server-supplied digest, or publish failed verification.
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::Read,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU8, Ordering},
};
use url::Url;

const MAX_MIRRORS: usize = 8;
const BUFFER: usize = 64 * 1024;
#[derive(Clone)]
pub struct MirrorSet {
    urls: Vec<Url>,
    expected: [u8; 32],
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MirrorError {
    InvalidInput,
    Exhausted,
    Disk,
    Existing,
    Stopped,
    DigestMismatch,
    Transfer,
}
impl MirrorError {
    pub fn message(self) -> &'static str {
        match self {
            Self::InvalidInput => {
                "Supply two to eight different HTTP(S) mirrors and a trusted SHA-256 digest."
            }
            Self::Exhausted => "None of the mirrors could supply a verified artifact.",
            Self::Disk => "Cannot write the verified artifact.",
            Self::Existing => "The destination already exists.",
            Self::Stopped => "Transfer stopped.",
            Self::DigestMismatch => "Artifact SHA-256 does not match.",
            Self::Transfer => "Mirror transfer failed.",
        }
    }
}
impl MirrorSet {
    pub fn parse(lines: &str, sha256: &str) -> Result<Self, MirrorError> {
        if lines.len() > 64 * 1024 || lines.lines().any(|line| line.len() > 8192) {
            return Err(MirrorError::InvalidInput);
        }
        let sha256 = sha256.trim();
        if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(MirrorError::InvalidInput);
        }
        let mut expected = [0; 32];
        for (i, pair) in sha256.as_bytes().chunks_exact(2).enumerate() {
            expected[i] = u8::from_str_radix(
                std::str::from_utf8(pair).map_err(|_| MirrorError::InvalidInput)?,
                16,
            )
            .map_err(|_| MirrorError::InvalidInput)?;
        }
        let mut seen = HashSet::new();
        let mut urls = Vec::new();
        for raw in lines.lines().map(str::trim).filter(|s| !s.is_empty()) {
            if raw.chars().any(char::is_control) {
                return Err(MirrorError::InvalidInput);
            }
            let u = Url::parse(raw).map_err(|_| MirrorError::InvalidInput)?;
            if !matches!(u.scheme(), "http" | "https")
                || u.host_str().is_none()
                || !u.username().is_empty()
                || u.password().is_some()
                || u.fragment().is_some()
            {
                return Err(MirrorError::InvalidInput);
            }
            if seen.insert(u.clone()) {
                urls.push(u);
            }
            if urls.len() > MAX_MIRRORS {
                return Err(MirrorError::InvalidInput);
            }
        }
        if urls.len() < 2 {
            return Err(MirrorError::InvalidInput);
        }
        Ok(Self { urls, expected })
    }
    pub fn len(&self) -> usize {
        self.urls.len()
    }
}
fn stopped(control: &AtomicU8) -> bool {
    control.load(Ordering::Relaxed) != 0
}

fn verified(path: &Path, expected: &[u8; 32], control: &AtomicU8) -> Result<(), MirrorError> {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return Err(MirrorError::Disk);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "macos")]
    options.custom_flags(0x100); // O_NOFOLLOW
    #[cfg(target_os = "linux")]
    options.custom_flags(0x20000); // O_NOFOLLOW
    let mut file = options.open(path).map_err(|_| MirrorError::Disk)?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(MirrorError::Disk);
    }
    let mut hash = Sha256::new();
    let mut buf = [0u8; BUFFER];
    loop {
        if stopped(control) {
            return Err(MirrorError::Stopped);
        }
        let n = file.read(&mut buf).map_err(|_| MirrorError::Disk)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    let actual: [u8; 32] = hash.finalize().into();
    if &actual == expected {
        Ok(())
    } else {
        Err(MirrorError::DigestMismatch)
    }
}

/// Fetch callback must use BAM's normal isolated, throttled HTTP engine and
/// report Stopped on cancellation or pause. It receives an absolute URL only
/// to perform the transfer, never for logging. Every attempt has its own
/// private directory and fresh stage name. A paused mirror job restarts fresh.
pub fn fetch_verified(
    set: &MirrorSet,
    destination: &Path,
    control: &AtomicU8,
    mut fetch: impl FnMut(&Url, &Path) -> Result<(), MirrorError>,
    mut attempt: impl FnMut(usize, usize),
) -> Result<PathBuf, MirrorError> {
    if stopped(control) {
        return Err(MirrorError::Stopped);
    }
    if fs::symlink_metadata(destination).is_ok() {
        return Err(MirrorError::Existing);
    }
    let parent = destination
        .parent()
        .ok_or(MirrorError::Disk)?
        .canonicalize()
        .map_err(|_| MirrorError::Disk)?;
    let destination = parent.join(destination.file_name().ok_or(MirrorError::Disk)?);
    let dir = parent.join(format!(".bam-mirror-{}", uuid::Uuid::new_v4()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|_| MirrorError::Disk)?;
    let result = (|| {
        for (idx, url) in set.urls.iter().enumerate() {
            if stopped(control) {
                return Err(MirrorError::Stopped);
            }
            let workspace = dir.join(idx.to_string());
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&workspace)
                .map_err(|_| MirrorError::Disk)?;
            let stage = workspace.join("artifact");
            attempt(idx + 1, set.urls.len());
            let fetch_result = fetch(url, &stage);
            if stopped(control) || matches!(fetch_result, Err(MirrorError::Stopped)) {
                return Err(MirrorError::Stopped);
            }
            if matches!(fetch_result, Err(MirrorError::Disk | MirrorError::Existing)) {
                return Err(MirrorError::Disk);
            }
            if fetch_result.is_err() {
                fs::remove_dir_all(workspace).map_err(|_| MirrorError::Disk)?;
                continue;
            }
            match verified(&stage, &set.expected, control) {
                Ok(()) => {
                    if stopped(control) {
                        return Err(MirrorError::Stopped);
                    }
                    fs::hard_link(&stage, &destination).map_err(|e| {
                        if e.kind() == std::io::ErrorKind::AlreadyExists {
                            MirrorError::Existing
                        } else {
                            MirrorError::Disk
                        }
                    })?;
                    let _ = File::open(&parent).and_then(|f| f.sync_all());
                    return Ok(destination);
                }
                Err(MirrorError::DigestMismatch) => {
                    fs::remove_dir_all(workspace).map_err(|_| MirrorError::Disk)?;
                }
                Err(e) => return Err(e),
            }
        }
        Err(MirrorError::Exhausted)
    })();
    let _ = fs::remove_dir_all(dir);
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    const HELLO: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
    fn set() -> MirrorSet {
        MirrorSet::parse("https://example.test/a\nhttps://example.invalid/a", HELLO).unwrap()
    }
    fn dest() -> PathBuf {
        std::env::temp_dir().join(format!("bam-mirror-test-{}", uuid::Uuid::new_v4()))
    }
    #[test]
    fn requires_trusted_digest_and_distinct_safe_urls() {
        assert_eq!(set().len(), 2);
        assert!(MirrorSet::parse("https://x/a\nhttps://x/a", HELLO).is_err());
        assert!(MirrorSet::parse("https://user@x/a\nhttps://y/a", HELLO).is_err());
        assert!(MirrorSet::parse("https://x/a\nhttps://y/a", "not-a-digest").is_err());
    }
    #[test]
    fn wrong_mirror_falls_back_and_publishes_match() {
        let dst = dest();
        let mut reports = vec![];
        let result = fetch_verified(
            &set(),
            &dst,
            &AtomicU8::new(0),
            |u, path| {
                fs::write(
                    path,
                    if u.host_str() == Some("example.test") {
                        b"wrong"
                    } else {
                        b"hello"
                    },
                )
                .unwrap();
                Ok(())
            },
            |i, n| reports.push((i, n)),
        );
        assert_eq!(result.unwrap(), dst.canonicalize().unwrap());
        assert_eq!(fs::read(&dst).unwrap(), b"hello");
        assert_eq!(reports, vec![(1, 2), (2, 2)]);
        fs::remove_file(dst).unwrap();
    }
    #[test]
    fn bad_mirrors_and_cancel_never_publish_or_overwrite() {
        let dst = dest();
        let c = AtomicU8::new(0);
        let result = fetch_verified(
            &set(),
            &dst,
            &c,
            |_, p| {
                fs::write(p, b"wrong").unwrap();
                Ok(())
            },
            |_, _| {},
        );
        assert_eq!(result, Err(MirrorError::Exhausted));
        assert!(!dst.exists());
        let result = fetch_verified(
            &set(),
            &dst,
            &c,
            |_, p| {
                fs::write(p, b"hello").unwrap();
                c.store(2, Ordering::Relaxed);
                Ok(())
            },
            |_, _| {},
        );
        assert_eq!(result, Err(MirrorError::Stopped));
        assert!(!dst.exists());
        c.store(0, Ordering::Relaxed);
        fs::write(&dst, b"existing").unwrap();
        assert_eq!(
            fetch_verified(&set(), &dst, &c, |_, _| panic!("must not fetch"), |_, _| {}),
            Err(MirrorError::Existing)
        );
        assert_eq!(fs::read(&dst).unwrap(), b"existing");
        fs::remove_file(dst).unwrap();
    }
}
