//! Bounded selected-member extraction for completed ZIP32 archives. No remote
//! range preview, bulk extraction, archive paths, symlinks, executable modes,
//! or overwrite. Store/Deflate only. Verify local/central metadata, exact
//! compressed and uncompressed lengths and CRC-32 before atomic publication.
use crate::local_output::PendingOutput;
use crc32fast::Hasher;
use flate2::read::DeflateDecoder;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
const MAX_CENTRAL: u64 = 16 * 1024 * 1024;
const MAX_ENTRIES: usize = 50_000;
const MAX_MEMBER: u64 = 512 * 1024 * 1024;
const MAX_RATIO: u64 = 200;
const RATIO_GRACE: u64 = 1024 * 1024;
const BUFFER: usize = 64 * 1024;
const EOCD: usize = 22;
const ALLOWED_FLAGS: u16 = 0x080e; // UTF-8, descriptor, deflate option bits.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtractError {
    Invalid,
    Unsupported,
    Unsafe,
    TooLarge,
    Changed,
    Integrity,
    Exists,
    Io,
    Cancelled,
    Timeout,
}
impl ExtractError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Invalid => "Invalid, split, partial or ZIP64 archive.",
            Self::Unsupported => {
                "Only regular, unencrypted Store or Deflate members are supported."
            }
            Self::Unsafe => "This entry has an unsafe path or is not a regular file.",
            Self::TooLarge => "This member exceeds the extraction size or expansion safety limit.",
            Self::Changed => "The selected archive entry changed. Inspect the archive again.",
            Self::Integrity => "ZIP data length or CRC verification failed.",
            Self::Exists => "The destination already exists.",
            Self::Io => "Cannot read or publish the selected file.",
            Self::Cancelled => "Extraction cancelled.",
            Self::Timeout => "Extraction exceeded its time limit.",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub index: usize,
    pub name: String,
    pub filename: String,
    pub compressed: u64,
    pub uncompressed: u64,
    pub crc32: u32,
    method: u16,
    flags: u16,
    data_start: u64,
    local_offset: u64,
    directory_offset: u64,
}
fn u16le(b: &[u8], p: usize) -> u16 {
    u16::from_le_bytes(b[p..p + 2].try_into().unwrap())
}
fn u32le(b: &[u8], p: usize) -> u32 {
    u32::from_le_bytes(b[p..p + 4].try_into().unwrap())
}
fn read_exact(f: &mut File, b: &mut [u8]) -> Result<(), ExtractError> {
    f.read_exact(b).map_err(|_| ExtractError::Invalid)
}
fn seek(f: &mut File, p: u64) -> Result<(), ExtractError> {
    f.seek(SeekFrom::Start(p))
        .map(|_| ())
        .map_err(|_| ExtractError::Io)
}
fn open_archive(path: &Path) -> Result<File, ExtractError> {
    if !path
        .extension()
        .and_then(|x| x.to_str())
        .is_some_and(|x| x.eq_ignore_ascii_case("zip"))
        || !fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
    {
        return Err(ExtractError::Invalid);
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(target_os = "macos")]
    opts.custom_flags(0x100);
    #[cfg(target_os = "linux")]
    opts.custom_flags(0x20000);
    let f = opts.open(path).map_err(|_| ExtractError::Io)?;
    if !f.metadata().is_ok_and(|m| m.is_file()) {
        return Err(ExtractError::Invalid);
    }
    Ok(f)
}
fn safe_name(raw: &[u8]) -> Result<(&str, &str), ExtractError> {
    let name = std::str::from_utf8(raw).map_err(|_| ExtractError::Unsafe)?;
    if name.is_empty()
        || name.len() > 1024
        || name.starts_with('/')
        || name.ends_with('/')
        || name.contains(['\\', ':'])
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
    {
        return Err(ExtractError::Unsafe);
    }
    let mut leaf = "";
    for part in name.split('/') {
        if part.is_empty() || matches!(part, "." | "..") {
            return Err(ExtractError::Unsafe);
        }
        leaf = part;
    }
    if leaf.starts_with('.') || leaf.len() > 180 {
        return Err(ExtractError::Unsafe);
    }
    Ok((name, leaf))
}
fn central(f: &mut File, index: usize) -> Result<Member, ExtractError> {
    let size = f.metadata().map_err(|_| ExtractError::Io)?.len();
    if size < EOCD as u64 {
        return Err(ExtractError::Invalid);
    }
    let tail_len = size.min((65_535 + EOCD) as u64) as usize;
    let tail_base = size - tail_len as u64;
    seek(f, tail_base)?;
    let mut tail = vec![0; tail_len];
    read_exact(f, &mut tail)?;
    let end = (0..=tail_len - EOCD)
        .rev()
        .find(|&p| {
            &tail[p..p + 4] == b"PK\x05\x06" && p + EOCD + u16le(&tail, p + 20) as usize == tail_len
        })
        .ok_or(ExtractError::Invalid)?;
    let e = &tail[end..];
    let count = u16le(e, 10) as usize;
    let central_size = u32le(e, 12) as u64;
    let offset = u32le(e, 16) as u64;
    if u16le(e, 4) != 0
        || u16le(e, 6) != 0
        || u16le(e, 8) as usize != count
        || count == u16::MAX as usize
        || offset == u32::MAX as u64
        || central_size == u32::MAX as u64
        || offset.checked_add(central_size) != Some(size - e.len() as u64)
    {
        return Err(ExtractError::Invalid);
    }
    if count > MAX_ENTRIES || central_size > MAX_CENTRAL {
        return Err(ExtractError::TooLarge);
    }
    if index >= count {
        return Err(ExtractError::Invalid);
    }
    let directory_end = offset + central_size;
    let mut pos = offset;
    seek(f, pos)?;
    let mut chosen = None;
    for i in 0..count {
        if pos + 46 > directory_end {
            return Err(ExtractError::Invalid);
        }
        let mut h = [0; 46];
        read_exact(f, &mut h)?;
        if &h[..4] != b"PK\x01\x02" || u16le(&h, 34) != 0 {
            return Err(ExtractError::Invalid);
        }
        let compressed = u32le(&h, 20) as u64;
        let uncompressed = u32le(&h, 24) as u64;
        let local = u32le(&h, 42) as u64;
        if [compressed, uncompressed, local].contains(&(u32::MAX as u64)) || local >= offset {
            return Err(ExtractError::Invalid);
        }
        let name_len = u16le(&h, 28) as usize;
        let next = pos + 46 + name_len as u64 + u16le(&h, 30) as u64 + u16le(&h, 32) as u64;
        if next > directory_end {
            return Err(ExtractError::Invalid);
        }
        if i == index {
            let flags = u16le(&h, 8);
            let method = u16le(&h, 10);
            if flags & !ALLOWED_FLAGS != 0
                || !matches!(method, 0 | 8)
                || (method == 0 && (flags & 0x0006 != 0 || compressed != uncompressed))
                || (method == 8 && compressed == 0)
            {
                return Err(ExtractError::Unsupported);
            }
            let attrs = u32le(&h, 38);
            let file_type = (attrs >> 16) & 0o170000;
            if attrs & 0x10 != 0 || !matches!(file_type, 0 | 0o100000) {
                return Err(ExtractError::Unsafe);
            }
            if compressed > MAX_MEMBER
                || uncompressed > MAX_MEMBER
                || uncompressed
                    > compressed
                        .saturating_mul(MAX_RATIO)
                        .saturating_add(RATIO_GRACE)
            {
                return Err(ExtractError::TooLarge);
            }
            if name_len > 1024 {
                return Err(ExtractError::Unsafe);
            }
            let mut raw = vec![0; name_len];
            read_exact(f, &mut raw)?;
            let (name, filename) = safe_name(&raw)?;
            chosen = Some(Member {
                index,
                name: name.to_owned(),
                filename: filename.to_owned(),
                compressed,
                uncompressed,
                crc32: u32le(&h, 16),
                method,
                flags,
                data_start: 0,
                local_offset: local,
                directory_offset: offset,
            });
        }
        seek(f, next)?;
        pos = next;
    }
    if pos != directory_end {
        return Err(ExtractError::Invalid);
    }
    let mut chosen = chosen.ok_or(ExtractError::Invalid)?;
    local_header(f, &mut chosen)?;
    Ok(chosen)
}
fn local_header(f: &mut File, m: &mut Member) -> Result<(), ExtractError> {
    if m.local_offset + 30 > m.directory_offset {
        return Err(ExtractError::Invalid);
    }
    seek(f, m.local_offset)?;
    let mut h = [0; 30];
    read_exact(f, &mut h)?;
    if &h[..4] != b"PK\x03\x04" || u16le(&h, 6) != m.flags || u16le(&h, 8) != m.method {
        return Err(ExtractError::Invalid);
    }
    let crc = u32le(&h, 14);
    let compressed = u32le(&h, 18) as u64;
    let uncompressed = u32le(&h, 22) as u64;
    let descriptor = m.flags & 8 != 0;
    if descriptor {
        if (crc != 0 && crc != m.crc32)
            || (compressed != 0 && compressed != m.compressed)
            || (uncompressed != 0 && uncompressed != m.uncompressed)
        {
            return Err(ExtractError::Invalid);
        }
    } else if crc != m.crc32 || compressed != m.compressed || uncompressed != m.uncompressed {
        return Err(ExtractError::Invalid);
    }
    let name_len = u16le(&h, 26) as usize;
    if name_len != m.name.len() {
        return Err(ExtractError::Invalid);
    }
    let start = m.local_offset + 30 + name_len as u64 + u16le(&h, 28) as u64;
    let end = start
        .checked_add(m.compressed)
        .ok_or(ExtractError::Invalid)?;
    if end > m.directory_offset {
        return Err(ExtractError::Invalid);
    }
    let mut name = vec![0; name_len];
    read_exact(f, &mut name)?;
    if name != m.name.as_bytes() {
        return Err(ExtractError::Invalid);
    }
    if descriptor {
        seek(f, end)?;
        if end + 12 > m.directory_offset {
            return Err(ExtractError::Invalid);
        }
        let mut first = [0; 4];
        read_exact(f, &mut first)?;
        let first = u32::from_le_bytes(first);
        let desc_crc = if first == 0x08074b50 {
            if end + 16 > m.directory_offset {
                return Err(ExtractError::Invalid);
            }
            let mut b = [0; 4];
            read_exact(f, &mut b)?;
            u32::from_le_bytes(b)
        } else {
            first
        };
        let mut sizes = [0; 8];
        read_exact(f, &mut sizes)?;
        if desc_crc != m.crc32
            || u32le(&sizes, 0) as u64 != m.compressed
            || u32le(&sizes, 4) as u64 != m.uncompressed
        {
            return Err(ExtractError::Invalid);
        }
    }
    m.data_start = start;
    Ok(())
}

/// Inspect a selected central directory index; caller can show filename/size
/// and use this exact snapshot with extract_member after explicit user action.
pub fn inspect_member(archive: &Path, index: usize) -> Result<Member, ExtractError> {
    central(&mut open_archive(archive)?, index)
}
fn output_err(e: io::Error) -> ExtractError {
    if e.kind() == io::ErrorKind::AlreadyExists {
        ExtractError::Exists
    } else {
        ExtractError::Io
    }
}
fn checkpoint(cancel: &AtomicBool, deadline: Instant) -> Result<(), ExtractError> {
    if cancel.load(Ordering::Relaxed) {
        Err(ExtractError::Cancelled)
    } else if Instant::now() >= deadline {
        Err(ExtractError::Timeout)
    } else {
        Ok(())
    }
}
fn copy_verified(
    mut input: impl Read,
    output: &mut File,
    m: &Member,
    cancel: &AtomicBool,
    deadline: Instant,
    progress: &impl Fn(u64, u64),
) -> Result<(), ExtractError> {
    let mut hash = Hasher::new();
    let mut done = 0u64;
    let mut buf = [0; BUFFER];
    progress(0, m.uncompressed);
    loop {
        checkpoint(cancel, deadline)?;
        let n = input.read(&mut buf).map_err(|_| ExtractError::Integrity)?;
        if n == 0 {
            break;
        }
        done = done.checked_add(n as u64).ok_or(ExtractError::Integrity)?;
        if done > m.uncompressed || done > MAX_MEMBER {
            return Err(ExtractError::Integrity);
        }
        hash.update(&buf[..n]);
        output.write_all(&buf[..n]).map_err(|_| ExtractError::Io)?;
        progress(done, m.uncompressed);
    }
    if done != m.uncompressed || hash.finalize() != m.crc32 {
        return Err(ExtractError::Integrity);
    }
    Ok(())
}

/// Extract one explicitly selected member into the explicit local destination.
/// The archive name is never interpreted as an output path. All writes are
/// limited to private scratch until CRC, sizes and cancellation are checked.
pub fn extract_member(
    archive: &Path,
    selected: &Member,
    destination: &Path,
    cancel: &AtomicBool,
    progress: impl Fn(u64, u64),
) -> Result<PathBuf, ExtractError> {
    let deadline = Instant::now() + Duration::from_secs(120);
    checkpoint(cancel, deadline)?;
    let mut f = open_archive(archive)?;
    let m = central(&mut f, selected.index)?;
    if &m != selected {
        return Err(ExtractError::Changed);
    }
    let pending = PendingOutput::new(destination, "member").map_err(output_err)?;
    let mut output = pending.create().map_err(output_err)?;
    seek(&mut f, m.data_start)?;
    let input = (&mut f).take(m.compressed);
    match m.method {
        0 => {
            let mut stored = input;
            copy_verified(&mut stored, &mut output, &m, cancel, deadline, &progress)?;
            if stored.limit() != 0 {
                return Err(ExtractError::Integrity);
            }
        }
        8 => {
            let mut decoder = DeflateDecoder::new(input);
            copy_verified(&mut decoder, &mut output, &m, cancel, deadline, &progress)?;
            if decoder.total_in() != m.compressed || decoder.into_inner().limit() != 0 {
                return Err(ExtractError::Integrity);
            }
        }
        _ => return Err(ExtractError::Unsupported),
    }
    output.sync_all().map_err(|_| ExtractError::Io)?;
    drop(output);
    checkpoint(cancel, deadline)?;
    let archive_path = archive.canonicalize().map_err(|_| ExtractError::Io)?;
    pending.publish(&archive_path).map_err(output_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::DeflateEncoder};
    fn temp(ext: &str) -> PathBuf {
        std::env::temp_dir().join(format!("bam-extract-test-{}.{}", uuid::Uuid::new_v4(), ext))
    }
    fn put16(b: &mut [u8], p: usize, x: u16) {
        b[p..p + 2].copy_from_slice(&x.to_le_bytes());
    }
    fn put32(b: &mut [u8], p: usize, x: u32) {
        b[p..p + 4].copy_from_slice(&x.to_le_bytes());
    }
    struct Fixture<'a> {
        name: &'a str,
        data: &'a [u8],
        method: u16,
        descriptor: bool,
        corrupt: bool,
        declared_size: Option<u32>,
        mode: u32,
    }
    fn fixture(entries: &[Fixture<'_>]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut directory = Vec::new();
        for e in entries {
            let name = e.name.as_bytes();
            let crc = crc32fast::hash(e.data);
            let mut payload = if e.method == 8 {
                let mut z = DeflateEncoder::new(Vec::new(), Compression::default());
                z.write_all(e.data).unwrap();
                z.finish().unwrap()
            } else {
                e.data.to_vec()
            };
            let comp = payload.len() as u32;
            let un = e.declared_size.unwrap_or(e.data.len() as u32);
            if e.corrupt {
                payload[0] ^= 1;
            }
            let local = bytes.len() as u32;
            let flags = if e.descriptor { 8 } else { 0 };
            let mut h = [0; 30];
            h[..4].copy_from_slice(b"PK\x03\x04");
            put16(&mut h, 4, 20);
            put16(&mut h, 6, flags);
            put16(&mut h, 8, e.method);
            if !e.descriptor {
                put32(&mut h, 14, crc);
                put32(&mut h, 18, comp);
                put32(&mut h, 22, un);
            }
            put16(&mut h, 26, name.len() as u16);
            bytes.extend_from_slice(&h);
            bytes.extend_from_slice(name);
            bytes.extend_from_slice(&payload);
            if e.descriptor {
                bytes.extend_from_slice(b"PK\x07\x08");
                bytes.extend_from_slice(&crc.to_le_bytes());
                bytes.extend_from_slice(&comp.to_le_bytes());
                bytes.extend_from_slice(&un.to_le_bytes());
            }
            let mut h = [0; 46];
            h[..4].copy_from_slice(b"PK\x01\x02");
            put16(&mut h, 4, 0x0314);
            put16(&mut h, 6, 20);
            put16(&mut h, 8, flags);
            put16(&mut h, 10, e.method);
            put32(&mut h, 16, crc);
            put32(&mut h, 20, comp);
            put32(&mut h, 24, un);
            put16(&mut h, 28, name.len() as u16);
            put32(&mut h, 38, e.mode << 16);
            put32(&mut h, 42, local);
            directory.extend_from_slice(&h);
            directory.extend_from_slice(name);
        }
        let offset = bytes.len() as u32;
        let size = directory.len() as u32;
        bytes.extend_from_slice(&directory);
        let mut e = [0; 22];
        e[..4].copy_from_slice(b"PK\x05\x06");
        put16(&mut e, 8, entries.len() as u16);
        put16(&mut e, 10, entries.len() as u16);
        put32(&mut e, 12, size);
        put32(&mut e, 16, offset);
        bytes.extend_from_slice(&e);
        bytes
    }
    fn regular<'a>(name: &'a str, data: &'a [u8]) -> Fixture<'a> {
        Fixture {
            name,
            data,
            method: 0,
            descriptor: false,
            corrupt: false,
            declared_size: None,
            mode: 0o100644,
        }
    }
    #[test]
    fn extracts_only_selected_deflate_member_with_descriptor_and_exact_crc() {
        let archive = temp("zip");
        let output = temp("txt");
        let first = regular("ignored.txt", b"ignore me");
        let payload = (0..128 * 1024)
            .map(|i| (i % 251) as u8)
            .collect::<Vec<u8>>();
        let second = Fixture {
            method: 8,
            descriptor: true,
            ..regular("nested/selected.txt", &payload)
        };
        fs::write(&archive, fixture(&[first, second])).unwrap();
        let selected = inspect_member(&archive, 1).unwrap();
        assert_eq!(selected.name, "nested/selected.txt");
        assert_eq!(selected.filename, "selected.txt");
        let done = std::cell::Cell::new(0u64);
        let p = extract_member(
            &archive,
            &selected,
            &output,
            &AtomicBool::new(false),
            |n, _| done.set(n),
        )
        .unwrap();
        assert_eq!(p, output.canonicalize().unwrap());
        assert_eq!(fs::read(&output).unwrap(), payload);
        assert_eq!(done.get(), payload.len() as u64);
        assert_eq!(
            extract_member(
                &archive,
                &selected,
                &output,
                &AtomicBool::new(false),
                |_, _| {}
            ),
            Err(ExtractError::Exists)
        );
        assert_eq!(fs::read(&output).unwrap(), payload);
        fs::remove_file(archive).unwrap();
        fs::remove_file(output).unwrap();
    }
    #[test]
    fn rejects_bad_crc_without_publication() {
        let archive = temp("zip");
        let output = temp("txt");
        let e = Fixture {
            corrupt: true,
            ..regular("bad.txt", b"original")
        };
        fs::write(&archive, fixture(&[e])).unwrap();
        let selected = inspect_member(&archive, 0).unwrap();
        assert_eq!(
            extract_member(
                &archive,
                &selected,
                &output,
                &AtomicBool::new(false),
                |_, _| {}
            ),
            Err(ExtractError::Integrity)
        );
        assert!(!output.exists());
        fs::remove_file(archive).unwrap();
    }
    #[test]
    fn rejects_zip_slip_symlink_bomb_and_partial() {
        let archive = temp("zip");
        for e in [
            regular("../escape.txt", b"x"),
            regular("/absolute.txt", b"x"),
            regular("C:\\escape.txt", b"x"),
            Fixture {
                mode: 0o120777,
                ..regular("symlink.txt", b"destination")
            },
            Fixture {
                method: 8,
                declared_size: Some((MAX_MEMBER + 1) as u32),
                ..regular("bomb.txt", b"x")
            },
            Fixture {
                method: 8,
                declared_size: Some(10_000_000),
                ..regular("ratio.txt", b"x")
            },
        ] {
            fs::write(&archive, fixture(&[e])).unwrap();
            assert!(inspect_member(&archive, 0).is_err());
        }
        let mut partial = fixture(&[regular("fixture.txt", b"hello")]);
        partial.truncate(partial.len() - 3);
        fs::write(&archive, partial).unwrap();
        assert_eq!(inspect_member(&archive, 0), Err(ExtractError::Invalid));
        fs::remove_file(archive).unwrap();
    }
    #[test]
    fn changed_selection_and_cancel_never_publish() {
        let archive = temp("zip");
        let output = temp("txt");
        fs::write(&archive, fixture(&[regular("a.txt", b"first")])).unwrap();
        let selected = inspect_member(&archive, 0).unwrap();
        fs::write(&archive, fixture(&[regular("a.txt", b"other")])).unwrap();
        assert_eq!(
            extract_member(
                &archive,
                &selected,
                &output,
                &AtomicBool::new(false),
                |_, _| {}
            ),
            Err(ExtractError::Changed)
        );
        let new = inspect_member(&archive, 0).unwrap();
        let cancel = AtomicBool::new(true);
        assert_eq!(
            extract_member(&archive, &new, &output, &cancel, |_, _| {}),
            Err(ExtractError::Cancelled)
        );
        assert!(!output.exists());
        fs::remove_file(archive).unwrap();
    }
    #[test]
    fn accepts_empty_stored_member_without_false_failure() {
        let archive = temp("zip");
        let output = temp("txt");
        fs::write(&archive, fixture(&[regular("empty.txt", b"")])).unwrap();
        let m = inspect_member(&archive, 0).unwrap();
        extract_member(&archive, &m, &output, &AtomicBool::new(false), |_, _| {}).unwrap();
        assert_eq!(fs::metadata(&output).unwrap().len(), 0);
        fs::remove_file(archive).unwrap();
        fs::remove_file(output).unwrap();
    }
}
