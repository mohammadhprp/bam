//! Stable release discovery and verified, user-initiated DMG downloads.
//! No silent executable replacement: BAM is ad-hoc signed, not notarized.
use reqwest::blocking::Client;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
    process::Command,
    sync::mpsc,
    thread,
    time::Duration,
};
use url::Url;

const API: &str = "https://api.github.com/repos/mohammadhprp/bam/releases/latest";
const ROOT: &str = "https://github.com/mohammadhprp/bam/releases/download";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const MAX_DMG: u64 = 256 * 1024 * 1024;
const MAX_METADATA: u64 = 2 * 1024 * 1024;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    name: String,
    url: String,
    sha256: String,
    size: u64,
}
#[derive(Deserialize)]
struct Metadata {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
    size: u64,
    state: String,
}

fn version(s: &str) -> Option<[u64; 3]> {
    let mut parts = s.split('.');
    let mut v = [0; 3];
    for p in &mut v {
        let n = parts.next()?;
        if n.is_empty()
            || n.len() > 10
            || (n.len() > 1 && n.starts_with('0'))
            || !n.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        *p = n.parse().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(v)
}
fn parse_release(bytes: &[u8], current: &str) -> Result<Option<Release>> {
    let meta: Metadata = serde_json::from_slice(bytes).map_err(|_| "Invalid release metadata.")?;
    if meta.draft || meta.prerelease {
        return Err("No stable release available.");
    }
    let offered = meta
        .tag_name
        .strip_prefix('v')
        .and_then(version)
        .ok_or("Invalid release version.")?;
    if offered <= version(current).ok_or("Invalid installed version.")? {
        return Ok(None);
    }
    let v = &meta.tag_name[1..];
    let name = format!("BAM-{v}-macos-arm64.dmg");
    let expected_url = format!("{ROOT}/{}/{name}", meta.tag_name);
    let mut assets = meta.assets.iter().filter(|a| a.name == name);
    let asset = assets
        .next()
        .ok_or("The new release has no macOS installer.")?;
    if assets.next().is_some()
        || asset.browser_download_url != expected_url
        || asset.state != "uploaded"
        || asset.size == 0
        || asset.size > MAX_DMG
    {
        return Err("Invalid installer metadata.");
    }
    let hash = asset
        .digest
        .as_deref()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or("The installer has no verified SHA-256 digest.")?;
    Ok(Some(Release {
        version: v.into(),
        name,
        url: expected_url,
        sha256: hash.to_ascii_lowercase(),
        size: asset.size,
    }))
}

fn trusted_asset_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
                    | "github-releases.githubusercontent.com"
            )
        )
}
fn client(assets: bool) -> Result<Client> {
    let policy = if assets {
        reqwest::redirect::Policy::custom(|a| {
            if a.previous().len() < 5 && trusted_asset_url(a.url()) {
                a.follow()
            } else {
                a.stop()
            }
        })
    } else {
        reqwest::redirect::Policy::none()
    };
    Client::builder()
        .user_agent(concat!("BAM/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(if assets { 300 } else { 20 }))
        .redirect(policy)
        .build()
        .map_err(|_| "Cannot initialize update connection.")
}
fn check() -> Result<Option<Release>> {
    let response = client(false)?
        .get(API)
        .header("Accept", "application/vnd.github+json")
        .send()
        .map_err(|_| "Cannot reach GitHub. Try again later.")?;
    if !response.status().is_success() {
        return Err("GitHub release check unavailable. Try again later.");
    }
    let mut data = Vec::new();
    response
        .take(MAX_METADATA + 1)
        .read_to_end(&mut data)
        .map_err(|_| "Cannot read release information.")?;
    if data.len() as u64 > MAX_METADATA {
        return Err("Release information is too large.");
    }
    parse_release(&data, CURRENT)
}

fn copy_verified(
    mut input: impl Read,
    mut output: impl Write,
    expected_size: u64,
    expected_hash: &str,
) -> Result<()> {
    let mut hash = Sha256::new();
    let mut total = 0u64;
    let mut buf = [0u8; 65536];
    loop {
        let count = input
            .read(&mut buf)
            .map_err(|_| "Installer download interrupted.")?;
        if count == 0 {
            break;
        }
        total = total
            .checked_add(count as u64)
            .ok_or("Invalid installer size.")?;
        if total > expected_size {
            return Err("Installer size does not match release information.");
        }
        hash.update(&buf[..count]);
        output
            .write_all(&buf[..count])
            .map_err(|_| "Cannot save installer.")?;
    }
    if total != expected_size || format!("{:x}", hash.finalize()) != expected_hash {
        return Err("Installer checksum or size mismatch. Nothing opened.");
    }
    Ok(())
}
fn download(release: &Release) -> Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("bam-update-{}", uuid::Uuid::new_v4()));
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700);
    builder
        .create(&dir)
        .map_err(|_| "Cannot create private update folder.")?;
    let path = dir.join(&release.name);
    let result = (|| {
        let response = client(true)?
            .get(&release.url)
            .send()
            .map_err(|_| "Installer download interrupted.")?;
        if response.status() != reqwest::StatusCode::OK
            || !trusted_asset_url(response.url())
            || response.content_length().is_some_and(|n| n != release.size)
        {
            return Err("Invalid installer response.");
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|_| "Cannot save installer.")?;
        copy_verified(response, &mut file, release.size, &release.sha256)?;
        file.sync_all().map_err(|_| "Cannot save installer.")?;
        // Preserve macOS security prompts. Do not remove quarantine or disable Gatekeeper.
        let quarantine = format!(
            "0081;{:x};BAM;",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
        );
        if !Command::new("/usr/bin/xattr")
            .args(["-w", "com.apple.quarantine", &quarantine])
            .arg(&path)
            .status()
            .is_ok_and(|s| s.success())
        {
            return Err("Cannot set installer security metadata.");
        }
        Ok(path.clone())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir(&dir);
    }
    result
}
fn open_verified(release: &Release, path: PathBuf) -> Result<()> {
    let file = File::open(&path).map_err(|_| "Verified installer is no longer available.")?;
    copy_verified(file, std::io::sink(), release.size, &release.sha256)?;
    if !Command::new("/usr/bin/hdiutil")
        .arg("verify")
        .arg(&path)
        .output()
        .is_ok_and(|s| s.status.success())
    {
        return Err("Disk image verification failed.");
    }
    if !Command::new("/usr/bin/open")
        .arg(&path)
        .status()
        .is_ok_and(|s| s.success())
    {
        return Err("Cannot open verified installer.");
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub enum View {
    Idle,
    Checking,
    Current,
    Available(Release),
    Downloading,
    Ready(Release, PathBuf),
    Opening,
    Opened,
    Error(&'static str),
}
pub struct Updater {
    pub view: View,
    result: Option<mpsc::Receiver<View>>,
}
impl Updater {
    pub fn new() -> Self {
        Self {
            view: View::Idle,
            result: None,
        }
    }
    fn start(&mut self, view: View, task: impl FnOnce() -> View + Send + 'static) {
        if self.result.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.view = view;
        self.result = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(task());
        });
    }
    pub fn check(&mut self) {
        self.start(View::Checking, || match check() {
            Ok(Some(r)) => View::Available(r),
            Ok(None) => View::Current,
            Err(e) => View::Error(e),
        });
    }
    pub fn download(&mut self) {
        let View::Available(r) = self.view.clone() else {
            return;
        };
        self.start(View::Downloading, move || match download(&r) {
            Ok(p) => View::Ready(r, p),
            Err(e) => View::Error(e),
        });
    }
    pub fn open(&mut self) {
        let View::Ready(r, p) = self.view.clone() else {
            return;
        };
        self.start(View::Opening, move || match open_verified(&r, p) {
            Ok(()) => View::Opened,
            Err(e) => View::Error(e),
        });
    }
    pub fn dismiss(&mut self) {
        if self.result.is_none() {
            self.view = View::Idle;
        }
    }
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.result else {
            return false;
        };
        match rx.try_recv() {
            Ok(view) => {
                self.view = view;
                self.result = None;
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.view = View::Error("Update task stopped.");
                self.result = None;
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn release(tag: &str, digest: &str, url: &str) -> Vec<u8> {
        let name = format!("BAM-{}-macos-arm64.dmg", &tag[1..]);
        serde_json::to_vec(&serde_json::json!({"tag_name":tag,"draft":false,"prerelease":false,"assets":[{"name":name,"browser_download_url": url,"digest":digest,"size":3,"state":"uploaded"}]})).unwrap()
    }
    #[test]
    fn release_requires_monotonic_version_correct_repo_and_digest() {
        let good = format!("{ROOT}/v0.10.0/BAM-0.10.0-macos-arm64.dmg");
        let digest = format!("sha256:{}", "a".repeat(64));
        assert!(
            parse_release(&release("v0.10.0", &digest, &good), "0.9.0")
                .unwrap()
                .is_some()
        );
        assert!(
            parse_release(&release("v0.10.0", &digest, &good), "0.10.0")
                .unwrap()
                .is_none()
        );
        assert!(
            parse_release(&release("v0.10.0", &digest, &good), "1.0.0")
                .unwrap()
                .is_none()
        );
        assert!(
            parse_release(
                &release("v0.10.0", &digest, "https://others.invalid/bam.dmg"),
                "0.9.0"
            )
            .is_err()
        );
        assert!(parse_release(&release("v0.10.0", "sha256:fake", &good), "0.9.0").is_err());
        assert!(parse_release(&release("v0.10.0-beta", &digest, &good), "0.9.0").is_err());
        assert!(trusted_asset_url(
            &Url::parse("https://release-assets.githubusercontent.com/asset?token=1").unwrap()
        ));
        assert!(!trusted_asset_url(
            &Url::parse("http://github.com/file").unwrap()
        ));
        assert!(!trusted_asset_url(
            &Url::parse("https://github.com.bad.invalid/file").unwrap()
        ));
    }
    #[test]
    fn streamed_verification_rejects_truncation_overflow_and_tampering() {
        let hash = format!("{:x}", Sha256::digest(b"bam"));
        let mut out = vec![];
        assert!(copy_verified(&b"bam"[..], &mut out, 3, &hash).is_ok());
        assert_eq!(out, b"bam");
        for data in [&b"ba"[..], &b"bam!"[..], &b"bad"[..]] {
            assert!(copy_verified(data, std::io::sink(), 3, &hash).is_err());
        }
    }
}
