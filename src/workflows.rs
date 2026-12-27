//! Explicit, local file workflows. Call only for completed downloads; these
//! helpers never fetch data, extract archives, overwrite files or run downloads.
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkflowError {
    NotRegularFile,
    UnsupportedFormat,
    MalformedArchive,
    ArchiveTooLarge,
    Io,
    DestinationExists,
    ConversionFailed,
    Cancelled,
}

impl WorkflowError {
    pub fn message(self) -> &'static str {
        match self {
            Self::NotRegularFile => "The completed file is unavailable or not a regular file.",
            Self::UnsupportedFormat => "This file format is not supported by this workflow.",
            Self::MalformedArchive => {
                "This ZIP directory is invalid, split, or uses unsupported ZIP64 records."
            }
            Self::ArchiveTooLarge => "The archive index exceeds the safe inspection limit.",
            Self::Io => "The file could not be read or written.",
            Self::DestinationExists => "The output file already exists.",
            Self::ConversionFailed => "The local converter could not complete the operation.",
            Self::Cancelled => "Conversion cancelled.",
        }
    }
}

fn regular(path: &Path) -> Result<PathBuf, WorkflowError> {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return Err(WorkflowError::NotRegularFile);
    }
    path.canonicalize().map_err(|_| WorkflowError::Io)
}
fn ext(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// Native Quick Look supports common raster, PDF, text, and A/V formats.
/// Do not delegate HTML/SVG, scripts, installers, disk images or executables.
pub fn can_preview(path: &Path) -> bool {
    matches!(
        ext(path).as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "heic"
            | "tif"
            | "tiff"
            | "pdf"
            | "txt"
            | "md"
            | "csv"
            | "wav"
            | "aif"
            | "aiff"
            | "m4a"
            | "mp3"
            | "aac"
            | "flac"
            | "mp4"
            | "mov"
            | "m4v"
    ) && fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

/// Starts a native local preview on explicit user action. It does not open the
/// associated application or remove Gatekeeper quarantine. Reap preview process.
pub fn preview(path: &Path) -> Result<(), WorkflowError> {
    if !can_preview(path) {
        return Err(WorkflowError::UnsupportedFormat);
    }
    let path = regular(path)?;
    let mut child = Command::new("/usr/bin/qlmanage")
        .arg("-p")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| WorkflowError::Io)?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveEntry {
    pub name: String,
    pub compressed: u64,
    pub uncompressed: u64,
    pub encrypted: bool,
    pub directory: bool,
    pub unsafe_path: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveSummary {
    pub entries: Vec<ArchiveEntry>,
    pub count: usize,
    pub compressed: u64,
    pub uncompressed: u64,
    pub encrypted_count: usize,
    pub unsafe_count: usize,
}
const MAX_CENTRAL: u64 = 16 * 1024 * 1024;
const MAX_ENTRIES: usize = 50_000;
const DISPLAY_ENTRIES: usize = 100;
const EOCD: usize = 22;
fn u16le(b: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([b[offset], b[offset + 1]])
}
fn u32le(b: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(b[offset..offset + 4].try_into().unwrap())
}
fn read_exact(f: &mut File, b: &mut [u8]) -> Result<(), WorkflowError> {
    f.read_exact(b).map_err(|_| WorkflowError::MalformedArchive)
}
fn unsafe_name(name: &str) -> bool {
    name.is_empty()
        || name.starts_with('/')
        || name.starts_with('\\')
        || name.contains('\\')
        || name.contains(':')
        || name.chars().any(char::is_control)
        || name.split('/').any(|p| p == "..")
}

/// Inspect ZIP32 central directory metadata only. No decompression, metadata
/// execution, or file extraction. Not a CRC/content integrity check. Bounds
/// keep malformed/bomb archives from allocating arbitrary RAM or writing disk.
pub fn inspect_zip(path: &Path) -> Result<ArchiveSummary, WorkflowError> {
    if ext(path) != "zip" {
        return Err(WorkflowError::UnsupportedFormat);
    }
    let path = regular(path)?;
    let mut f = File::open(path).map_err(|_| WorkflowError::Io)?;
    if !f.metadata().map_err(|_| WorkflowError::Io)?.is_file() {
        return Err(WorkflowError::NotRegularFile);
    }
    let len = f.metadata().map_err(|_| WorkflowError::Io)?.len();
    if len < EOCD as u64 {
        return Err(WorkflowError::MalformedArchive);
    }
    let tail_len = len.min((65_535 + EOCD) as u64) as usize;
    let tail_base = len - tail_len as u64;
    f.seek(SeekFrom::Start(tail_base))
        .map_err(|_| WorkflowError::Io)?;
    let mut tail = vec![0; tail_len];
    read_exact(&mut f, &mut tail)?;
    // EOCD is at the end after its optional bounded comment.
    let end = (0..=tail_len - EOCD)
        .rev()
        .find(|&p| {
            &tail[p..p + 4] == b"PK\x05\x06" && p + EOCD + u16le(&tail, p + 20) as usize == tail_len
        })
        .ok_or(WorkflowError::MalformedArchive)?;
    let end = &tail[end..];
    let count = u16le(end, 10) as usize;
    let offset = u32le(end, 16) as u64;
    let size = u32le(end, 12) as u64;
    if u16le(end, 4) != 0
        || u16le(end, 6) != 0
        || u16le(end, 8) as usize != count
        || count == u16::MAX as usize
        || offset == u32::MAX as u64
        || size == u32::MAX as u64
        || offset.checked_add(size) != Some(len - end.len() as u64)
    {
        return Err(WorkflowError::MalformedArchive);
    }
    if count > MAX_ENTRIES || size > MAX_CENTRAL {
        return Err(WorkflowError::ArchiveTooLarge);
    }
    let directory_end = offset + size;
    f.seek(SeekFrom::Start(offset))
        .map_err(|_| WorkflowError::Io)?;
    let mut position = offset;
    let mut summary = ArchiveSummary {
        entries: Vec::with_capacity(count.min(DISPLAY_ENTRIES)),
        count,
        compressed: 0,
        uncompressed: 0,
        encrypted_count: 0,
        unsafe_count: 0,
    };
    for _ in 0..count {
        if position + 46 > directory_end {
            return Err(WorkflowError::MalformedArchive);
        }
        let mut h = [0; 46];
        read_exact(&mut f, &mut h)?;
        if &h[..4] != b"PK\x01\x02" || u16le(&h, 34) != 0 {
            return Err(WorkflowError::MalformedArchive);
        }
        let compressed = u32le(&h, 20) as u64;
        let uncompressed = u32le(&h, 24) as u64;
        let local_offset = u32le(&h, 42) as u64;
        if [compressed, uncompressed, local_offset].contains(&(u32::MAX as u64))
            || local_offset >= offset
        {
            return Err(WorkflowError::MalformedArchive);
        }
        let name_len = u16le(&h, 28) as usize;
        let extra = u16le(&h, 30) as u64;
        let comment = u16le(&h, 32) as u64;
        let next = position + 46 + name_len as u64 + extra + comment;
        if next > directory_end {
            return Err(WorkflowError::MalformedArchive);
        }
        let mut name = vec![0; name_len];
        read_exact(&mut f, &mut name)?;
        let raw = String::from_utf8_lossy(&name);
        let encrypted = u16le(&h, 8) & 1 != 0;
        let unsafe_path = unsafe_name(&raw);
        summary.encrypted_count += usize::from(encrypted);
        summary.unsafe_count += usize::from(unsafe_path);
        summary.compressed += compressed;
        summary.uncompressed += uncompressed;
        if summary.entries.len() < DISPLAY_ENTRIES {
            let mut visible: String = raw
                .chars()
                .take(256)
                .map(|c| if c.is_control() { '�' } else { c })
                .collect();
            if raw.chars().count() > 256 {
                visible.push('…');
            }
            summary.entries.push(ArchiveEntry {
                name: visible,
                compressed,
                uncompressed,
                encrypted,
                directory: raw.ends_with('/'),
                unsafe_path,
            });
        }
        f.seek(SeekFrom::Start(next))
            .map_err(|_| WorkflowError::Io)?;
        position = next;
    }
    if position != directory_end {
        return Err(WorkflowError::MalformedArchive);
    }
    Ok(summary)
}

/// Can explicitly transcode supported uncompressed audio inputs with Apple's
/// local AudioToolbox command. No external service/dependencies; source retained.
pub fn can_convert_audio(path: &Path) -> bool {
    matches!(ext(path).as_str(), "wav" | "aif" | "aiff" | "caf")
        && fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}
pub fn convert_to_m4a(
    input: &Path,
    destination: &Path,
    cancel: &AtomicBool,
) -> Result<PathBuf, WorkflowError> {
    use std::os::unix::fs::DirBuilderExt;
    if !can_convert_audio(input) || ext(destination) != "m4a" {
        return Err(WorkflowError::UnsupportedFormat);
    }
    let input = regular(input)?;
    if fs::symlink_metadata(destination).is_ok() {
        return Err(WorkflowError::DestinationExists);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(WorkflowError::Cancelled);
    }
    let parent = destination
        .parent()
        .ok_or(WorkflowError::Io)?
        .canonicalize()
        .map_err(|_| WorkflowError::Io)?;
    let output = parent.join(destination.file_name().ok_or(WorkflowError::Io)?);
    let dir = parent.join(format!(".bam-convert-{}", uuid::Uuid::new_v4()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|_| WorkflowError::Io)?;
    let tmp = dir.join("converted.m4a");
    let run = (|| {
        let mut child = Command::new("/usr/bin/afconvert")
            .args(["-f", "m4af", "-d", "aac", "-b", "192000"])
            .arg(&input)
            .arg(&tmp)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| WorkflowError::ConversionFailed)?;
        let start = Instant::now();
        loop {
            if cancel.load(Ordering::Relaxed) || start.elapsed() > Duration::from_secs(30 * 60) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(if cancel.load(Ordering::Relaxed) {
                    WorkflowError::Cancelled
                } else {
                    WorkflowError::ConversionFailed
                });
            }
            match child.try_wait() {
                Ok(Some(s)) if s.success() => break,
                Ok(Some(_)) => return Err(WorkflowError::ConversionFailed),
                Ok(None) => thread::sleep(Duration::from_millis(100)),
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(WorkflowError::ConversionFailed);
                }
            }
        }
        let f = File::open(&tmp).map_err(|_| WorkflowError::ConversionFailed)?;
        if !f.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
            return Err(WorkflowError::ConversionFailed);
        }
        f.sync_all().map_err(|_| WorkflowError::Io)?;
        if cancel.load(Ordering::Relaxed) {
            return Err(WorkflowError::Cancelled);
        }
        fs::hard_link(&tmp, &output).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                WorkflowError::DestinationExists
            } else {
                WorkflowError::Io
            }
        })?;
        let _ = File::open(&parent).and_then(|f| f.sync_all());
        Ok(output)
    })();
    let _ = fs::remove_dir_all(&dir);
    run
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn temp(ext: &str) -> PathBuf {
        std::env::temp_dir().join(format!("bam-workflow-{}.{}", uuid::Uuid::new_v4(), ext))
    }
    fn put16(b: &mut [u8], p: usize, x: u16) {
        b[p..p + 2].copy_from_slice(&x.to_le_bytes());
    }
    fn put32(b: &mut [u8], p: usize, x: u32) {
        b[p..p + 4].copy_from_slice(&x.to_le_bytes());
    }
    fn zip_fixture(name: &[u8]) -> Vec<u8> {
        let mut local = [0u8; 30];
        local[..4].copy_from_slice(b"PK\x03\x04");
        put16(&mut local, 4, 20);
        put32(&mut local, 18, 5);
        put32(&mut local, 22, 5);
        put32(&mut local, 14, 0x3610a686);
        put16(&mut local, 26, name.len() as u16);
        let mut bytes = local.to_vec();
        bytes.extend_from_slice(name);
        bytes.extend_from_slice(b"hello");
        let offset = bytes.len() as u32;
        let mut h = [0u8; 46];
        h[..4].copy_from_slice(b"PK\x01\x02");
        put16(&mut h, 4, 20);
        put16(&mut h, 6, 20);
        put32(&mut h, 16, 0x3610a686);
        put32(&mut h, 20, 5);
        put32(&mut h, 24, 5);
        put16(&mut h, 28, name.len() as u16);
        bytes.extend_from_slice(&h);
        bytes.extend_from_slice(name);
        let size = bytes.len() as u32 - offset;
        let mut end = [0u8; 22];
        end[..4].copy_from_slice(b"PK\x05\x06");
        put16(&mut end, 8, 1);
        put16(&mut end, 10, 1);
        put32(&mut end, 12, size);
        put32(&mut end, 16, offset);
        bytes.extend_from_slice(&end);
        bytes
    }
    #[test]
    fn zip_lists_real_metadata_and_flags_traversal() {
        let path = temp("zip");
        fs::write(&path, zip_fixture(b"../fixture.txt")).unwrap();
        let summary = inspect_zip(&path).unwrap();
        assert_eq!(summary.count, 1);
        assert_eq!(summary.entries[0].name, "../fixture.txt");
        assert_eq!(summary.uncompressed, 5);
        assert_eq!(summary.compressed, 5);
        assert_eq!(summary.unsafe_count, 1);
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn zip_rejects_partial_and_invalid_records() {
        let path = temp("zip");
        let bytes = zip_fixture(b"fixture.txt");
        fs::write(&path, &bytes[..bytes.len() - 3]).unwrap();
        assert_eq!(inspect_zip(&path), Err(WorkflowError::MalformedArchive));
        let mut invalid = bytes;
        let end = invalid.len() - 22;
        put32(&mut invalid, end + 16, u32::MAX);
        fs::write(&path, invalid).unwrap();
        assert_eq!(inspect_zip(&path), Err(WorkflowError::MalformedArchive));
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn explicit_preview_allowlist_and_symlink_rejection() {
        let good = temp("txt");
        let executable = temp("command");
        let link = temp("txt");
        fs::write(&good, b"hello").unwrap();
        fs::write(&executable, b"hello").unwrap();
        std::os::unix::fs::symlink(&good, &link).unwrap();
        assert!(can_preview(&good));
        assert!(!can_preview(&executable));
        assert!(!can_preview(&link));
        for p in [good, executable, link] {
            fs::remove_file(p).unwrap();
        }
    }
    // An owned, silent PCM fixture tests conversion without any copyrighted media.
    #[test]
    fn converts_own_pcm_and_never_overwrites() {
        let input = temp("wav");
        let output = temp("m4a");
        let samples = vec![0u8; 44100 * 2];
        let mut f = File::create(&input).unwrap();
        f.write_all(b"RIFF").unwrap();
        f.write_all(&(36u32 + samples.len() as u32).to_le_bytes())
            .unwrap();
        f.write_all(b"WAVEfmt ").unwrap();
        f.write_all(&16u32.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap();
        f.write_all(&44100u32.to_le_bytes()).unwrap();
        f.write_all(&88200u32.to_le_bytes()).unwrap();
        f.write_all(&2u16.to_le_bytes()).unwrap();
        f.write_all(&16u16.to_le_bytes()).unwrap();
        f.write_all(b"data").unwrap();
        f.write_all(&(samples.len() as u32).to_le_bytes()).unwrap();
        f.write_all(&samples).unwrap();
        drop(f);
        let cancel = AtomicBool::new(false);
        let actual = convert_to_m4a(&input, &output, &cancel).unwrap();
        assert_eq!(actual, output.canonicalize().unwrap());
        let converted = fs::read(&output).unwrap();
        assert_eq!(&converted[4..8], b"ftyp");
        assert_eq!(
            convert_to_m4a(&input, &output, &cancel),
            Err(WorkflowError::DestinationExists)
        );
        assert_eq!(fs::read(&output).unwrap(), converted);
        assert!(input.exists());
        fs::remove_file(input).unwrap();
        fs::remove_file(output).unwrap();
    }
}
