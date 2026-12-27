//! Private staging and no-overwrite publication for explicit local workflows.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

fn leaf(name: &Path) -> bool {
    let mut parts = name.components();
    matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none()
}
pub(crate) struct PendingOutput {
    dir: PathBuf,
    path: PathBuf,
    destination: PathBuf,
}
impl PendingOutput {
    pub(crate) fn new(destination: &Path, staged_name: &str) -> io::Result<Self> {
        if !leaf(Path::new(staged_name)) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Invalid stage name",
            ));
        }
        if fs::symlink_metadata(destination).is_ok() {
            return Err(io::Error::from(ErrorKind::AlreadyExists));
        }
        let parent = destination
            .parent()
            .ok_or(ErrorKind::InvalidInput)?
            .canonicalize()?;
        let name = destination.file_name().ok_or(ErrorKind::InvalidInput)?;
        let destination = parent.join(name);
        let dir = parent.join(format!(".bam-derived-{}", uuid::Uuid::new_v4()));
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let path = dir.join(staged_name);
        Ok(Self {
            dir,
            path,
            destination,
        })
    }
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
    pub(crate) fn create(&self) -> io::Result<File> {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&self.path)
    }
    /// Preserve existing quarantine metadata, keep derived files non-executable,
    /// sync contents, and publish without overwriting any destination.
    pub(crate) fn publish(self, source: &Path) -> io::Result<PathBuf> {
        if !fs::symlink_metadata(&self.path).is_ok_and(|m| m.is_file()) {
            return Err(io::Error::from(ErrorKind::InvalidData));
        }
        fs::set_permissions(&self.path, fs::Permissions::from_mode(0o600))?;
        preserve_quarantine(source, &self.path)?;
        File::open(&self.path)?.sync_all()?;
        fs::hard_link(&self.path, &self.destination)?;
        if let Some(parent) = self.destination.parent() {
            let _ = File::open(parent).and_then(|f| f.sync_all());
        }
        Ok(self.destination.clone())
    }
}
impl Drop for PendingOutput {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[cfg(target_os = "macos")]
fn preserve_quarantine(source: &Path, dest: &Path) -> io::Result<()> {
    const ATTRIBUTE: &str = "com.apple.quarantine";
    let list = Command::new("/usr/bin/xattr")
        .arg(source)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    if !list.status.success() {
        return Err(io::Error::other("Cannot inspect quarantine metadata"));
    }
    if !list
        .stdout
        .split(|b| *b == b'\n')
        .any(|n| n == ATTRIBUTE.as_bytes())
    {
        return Ok(());
    }
    let value = Command::new("/usr/bin/xattr")
        .args(["-px", ATTRIBUTE])
        .arg(source)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    if !value.status.success() || value.stdout.len() > 4096 {
        return Err(io::Error::other("Cannot read quarantine metadata"));
    }
    let hex: Vec<u8> = value
        .stdout
        .into_iter()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if hex.is_empty() || !hex.len().is_multiple_of(2) || !hex.iter().all(|b| b.is_ascii_hexdigit())
    {
        return Err(io::Error::other("Invalid quarantine metadata"));
    }
    let hex =
        std::str::from_utf8(&hex).map_err(|_| io::Error::other("Invalid quarantine metadata"))?;
    let status = Command::new("/usr/bin/xattr")
        .args(["-wx", ATTRIBUTE, hex])
        .arg(dest)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other("Cannot preserve quarantine metadata"))
    }
}
#[cfg(not(target_os = "macos"))]
fn preserve_quarantine(_source: &Path, _dest: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn temp() -> PathBuf {
        std::env::temp_dir().join(format!("bam-derived-test-{}", uuid::Uuid::new_v4()))
    }
    #[test]
    fn publication_never_overwrites_and_removes_scratch() {
        let source = temp();
        let dest = temp();
        fs::write(&source, b"source").unwrap();
        let pending = PendingOutput::new(&dest, "output").unwrap();
        let stage = pending.path().to_owned();
        pending.create().unwrap().write_all(b"new").unwrap();
        fs::write(&dest, b"existing").unwrap();
        assert_eq!(
            pending.publish(&source).unwrap_err().kind(),
            ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&dest).unwrap(), b"existing");
        assert!(!stage.exists());
        fs::remove_file(source).unwrap();
        fs::remove_file(dest).unwrap();
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn retains_existing_quarantine_and_never_grants_execute() {
        let source = temp();
        let dest = temp();
        fs::write(&source, b"source").unwrap();
        let value = "0081;00000000;BAMFixture;";
        let xattr = |path: &Path| {
            Command::new("/usr/bin/xattr")
                .args(["-p", "com.apple.quarantine"])
                .arg(path)
                .output()
                .unwrap()
        };
        assert!(
            Command::new("/usr/bin/xattr")
                .args(["-w", "com.apple.quarantine", value])
                .arg(&source)
                .status()
                .unwrap()
                .success()
        );
        let pending = PendingOutput::new(&dest, "output").unwrap();
        pending.create().unwrap().write_all(b"derived").unwrap();
        pending.publish(&source).unwrap();
        assert_eq!(xattr(&source).stdout, xattr(&dest).stdout);
        assert_eq!(
            fs::metadata(&dest).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_file(source).unwrap();
        fs::remove_file(dest).unwrap();
    }
}
