//! Conservative BEP 3 direct-peer client. Supports explicitly selected
//! single-file v1 metainfo and a user-entered numeric seeder address only.
//! No trackers, DHT, PEX, magnets, listener, uploads, or background activity.
//! SHA-1 is mandated by the v1 wire protocol, not a provenance guarantee.
//! Source: https://www.bittorrent.org/beps/bep_0003.html
use sha1::{Digest, Sha1};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    net::{IpAddr, SocketAddr, TcpStream},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::atomic::{AtomicU8, Ordering},
    time::{Duration, Instant},
};

const MAX_META: usize = 8 * 1024 * 1024;
const MAX_NODES: usize = 50_000;
const MAX_DEPTH: usize = 16;
const MAX_TOTAL: u64 = 64 * 1024 * 1024 * 1024;
const MAX_PIECE: u64 = 4 * 1024 * 1024;
const BLOCK: usize = 16 * 1024;
const MAX_FRAME: usize = 128 * 1024;
const IO_DEADLINE: Duration = Duration::from_secs(15);
const PROTOCOL: &[u8; 20] = b"\x13BitTorrent protocol";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidMetainfo,
    UnsupportedMetainfo,
    InvalidPeer,
    Protocol,
    Timeout,
    Network,
    MissingPiece,
    DigestMismatch,
    Disk,
    Stopped,
}
impl Error {
    pub fn message(self) -> &'static str {
        match self {
            Self::InvalidMetainfo => "Invalid or oversized .torrent metadata.",
            Self::UnsupportedMetainfo => {
                "Direct peer mode supports one regular v1 torrent file, up to 64 GiB."
            }
            Self::InvalidPeer => "Enter the numeric address and port of a trusted complete seeder.",
            Self::Protocol => "Peer returned invalid BitTorrent protocol data.",
            Self::Timeout => "Peer did not respond in time.",
            Self::Network => "Peer connection was interrupted.",
            Self::MissingPiece => "Peer does not currently offer the requested piece.",
            Self::DigestMismatch => "Piece integrity verification failed.",
            Self::Disk => "Cannot read or write the local file.",
            Self::Stopped => "Transfer stopped.",
        }
    }
}

struct Value<'a> {
    start: usize,
    end: usize,
    kind: Kind<'a>,
}
enum Kind<'a> {
    Int(i64),
    Bytes(&'a [u8]),
    Dict(Vec<(&'a [u8], Value<'a>)>),
    List,
}
impl<'a> Value<'a> {
    fn get(&self, k: &[u8]) -> Option<&Self> {
        match &self.kind {
            Kind::Dict(d) => d.iter().find_map(|(key, v)| (*key == k).then_some(v)),
            _ => None,
        }
    }
    fn integer(&self) -> Option<i64> {
        if let Kind::Int(i) = self.kind {
            Some(i)
        } else {
            None
        }
    }
    fn bytes(&self) -> Option<&'a [u8]> {
        if let Kind::Bytes(b) = self.kind {
            Some(b)
        } else {
            None
        }
    }
}
struct Decoder<'a> {
    input: &'a [u8],
    pos: usize,
    nodes: usize,
}
impl<'a> Decoder<'a> {
    fn byte(&self) -> Result<u8, Error> {
        self.input
            .get(self.pos)
            .copied()
            .ok_or(Error::InvalidMetainfo)
    }
    fn node(&mut self) -> Result<(), Error> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            Err(Error::InvalidMetainfo)
        } else {
            Ok(())
        }
    }
    fn bytes(&mut self) -> Result<&'a [u8], Error> {
        self.node()?;
        let begin = self.pos;
        while self.byte()?.is_ascii_digit() {
            self.pos += 1;
            if self.pos - begin > 9 {
                return Err(Error::InvalidMetainfo);
            }
        }
        let digits = &self.input[begin..self.pos];
        if digits.is_empty() || (digits.len() > 1 && digits[0] == b'0') || self.byte()? != b':' {
            return Err(Error::InvalidMetainfo);
        }
        let n = std::str::from_utf8(digits)
            .map_err(|_| Error::InvalidMetainfo)?
            .parse::<usize>()
            .map_err(|_| Error::InvalidMetainfo)?;
        self.pos += 1;
        let end = self.pos.checked_add(n).ok_or(Error::InvalidMetainfo)?;
        let bytes = self
            .input
            .get(self.pos..end)
            .ok_or(Error::InvalidMetainfo)?;
        self.pos = end;
        Ok(bytes)
    }
    fn value(&mut self, depth: usize) -> Result<Value<'a>, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::InvalidMetainfo);
        }
        let start = self.pos;
        self.node()?;
        let kind = match self.byte()? {
            b'0'..=b'9' => Kind::Bytes(self.bytes()?),
            b'i' => {
                self.pos += 1;
                let begin = self.pos;
                if self.byte()? == b'-' {
                    self.pos += 1;
                }
                let digits = self.pos;
                while self.byte()?.is_ascii_digit() {
                    self.pos += 1;
                    if self.pos - digits > 19 {
                        return Err(Error::InvalidMetainfo);
                    }
                }
                let raw = &self.input[begin..self.pos];
                if self.pos == digits
                    || self.byte()? != b'e'
                    || (self.pos - digits > 1 && self.input[digits] == b'0')
                    || raw == b"-0"
                {
                    return Err(Error::InvalidMetainfo);
                }
                let value = std::str::from_utf8(raw)
                    .map_err(|_| Error::InvalidMetainfo)?
                    .parse::<i64>()
                    .map_err(|_| Error::InvalidMetainfo)?;
                self.pos += 1;
                Kind::Int(value)
            }
            b'l' => {
                self.pos += 1;
                while self.byte()? != b'e' {
                    self.value(depth + 1)?;
                }
                self.pos += 1;
                Kind::List
            }
            b'd' => {
                self.pos += 1;
                let mut d = Vec::new();
                let mut previous: Option<&[u8]> = None;
                while self.byte()? != b'e' {
                    let key = self.bytes()?;
                    if previous.is_some_and(|p| p >= key) {
                        return Err(Error::InvalidMetainfo);
                    }
                    previous = Some(key);
                    d.push((key, self.value(depth + 1)?));
                }
                self.pos += 1;
                Kind::Dict(d)
            }
            _ => return Err(Error::InvalidMetainfo),
        };
        Ok(Value {
            start,
            end: self.pos,
            kind,
        })
    }
}

/// Parsed, bounded, validated v1 metainfo. Only the suggested name is exposed;
/// consumers must still use BAM's chosen destination and private scratch file.
#[derive(Clone, Debug)]
pub struct Torrent {
    pub name: String,
    pub total: u64,
    piece_length: usize,
    hashes: Vec<[u8; 20]>,
    info_hash: [u8; 20],
}
impl Torrent {
    /// Stable v1 wire identity; queue should persist and recheck before resume.
    pub fn info_hash(&self) -> [u8; 20] {
        self.info_hash
    }
    pub fn piece_count(&self) -> usize {
        self.hashes.len()
    }
}
fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 180
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':'])
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
pub fn parse_metainfo(bytes: &[u8]) -> Result<Torrent, Error> {
    if bytes.is_empty() || bytes.len() > MAX_META {
        return Err(Error::InvalidMetainfo);
    }
    let mut d = Decoder {
        input: bytes,
        pos: 0,
        nodes: 0,
    };
    let root = d.value(0)?;
    if d.pos != bytes.len() {
        return Err(Error::InvalidMetainfo);
    }
    let info = root.get(b"info").ok_or(Error::InvalidMetainfo)?;
    if info.get(b"files").is_some()
        || info.get(b"meta version").is_some()
        || info.get(b"file tree").is_some()
        || info.get(b"symlink path").is_some()
        || info
            .get(b"attr")
            .and_then(Value::bytes)
            .is_some_and(|x| x.contains(&b'l'))
    {
        return Err(Error::UnsupportedMetainfo);
    }
    let name = info
        .get(b"name")
        .and_then(Value::bytes)
        .ok_or(Error::InvalidMetainfo)?;
    let name = std::str::from_utf8(name).map_err(|_| Error::InvalidMetainfo)?;
    if !safe_name(name) {
        return Err(Error::UnsupportedMetainfo);
    }
    let total = info
        .get(b"length")
        .and_then(Value::integer)
        .and_then(|v| u64::try_from(v).ok())
        .filter(|v| *v > 0 && *v <= MAX_TOTAL)
        .ok_or(Error::UnsupportedMetainfo)?;
    let piece_length = info
        .get(b"piece length")
        .and_then(Value::integer)
        .and_then(|v| u64::try_from(v).ok())
        .filter(|v| *v >= BLOCK as u64 && *v <= MAX_PIECE && v.is_power_of_two())
        .ok_or(Error::UnsupportedMetainfo)?;
    let pieces = info
        .get(b"pieces")
        .and_then(Value::bytes)
        .ok_or(Error::InvalidMetainfo)?;
    let count = total.div_ceil(piece_length);
    if count > usize::MAX as u64
        || count.checked_mul(20) != Some(pieces.len() as u64)
        || count.div_ceil(8) + 1 > MAX_FRAME as u64
    {
        return Err(Error::InvalidMetainfo);
    }
    let hashes = pieces.as_chunks::<20>().0.to_vec();
    let info_hash = Sha1::digest(&bytes[info.start..info.end]).into();
    Ok(Torrent {
        name: name.to_owned(),
        total,
        piece_length: piece_length as usize,
        hashes,
        info_hash,
    })
}
pub fn read_metainfo(path: &Path) -> Result<Torrent, Error> {
    if !path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("torrent"))
        || !fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() <= MAX_META as u64)
    {
        return Err(Error::InvalidMetainfo);
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(target_os = "macos")]
    opts.custom_flags(0x100);
    #[cfg(target_os = "linux")]
    opts.custom_flags(0x20000);
    let f = opts.open(path).map_err(|_| Error::Disk)?;
    if !f.metadata().is_ok_and(|m| m.is_file()) {
        return Err(Error::InvalidMetainfo);
    }
    let mut bytes = Vec::new();
    f.take((MAX_META + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Disk)?;
    parse_metainfo(&bytes)
}
pub fn parse_peer(raw: &str) -> Result<SocketAddr, Error> {
    let addr: SocketAddr = raw.trim().parse().map_err(|_| Error::InvalidPeer)?;
    let ip = addr.ip().to_canonical();
    if addr.port() == 0
        || ip.is_unspecified()
        || ip.is_multicast()
        || matches!(ip,IpAddr::V4(x) if x.is_broadcast())
    {
        return Err(Error::InvalidPeer);
    }
    Ok(addr)
}

fn stopped(control: &AtomicU8) -> bool {
    control.load(Ordering::Relaxed) != 0
}
fn check(control: &AtomicU8, deadline: Instant) -> Result<(), Error> {
    if stopped(control) {
        Err(Error::Stopped)
    } else if Instant::now() >= deadline {
        Err(Error::Timeout)
    } else {
        Ok(())
    }
}
fn read_exact(
    stream: &mut TcpStream,
    mut data: &mut [u8],
    control: &AtomicU8,
    deadline: Instant,
) -> Result<(), Error> {
    while !data.is_empty() {
        check(control, deadline)?;
        match stream.read(data) {
            Ok(0) => return Err(Error::Network),
            Ok(n) => data = &mut data[n..],
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::Interrupted
                        | std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => return Err(Error::Network),
        }
    }
    Ok(())
}
fn send(
    stream: &mut TcpStream,
    mut data: &[u8],
    control: &AtomicU8,
    deadline: Instant,
) -> Result<(), Error> {
    while !data.is_empty() {
        check(control, deadline)?;
        match stream.write(data) {
            Ok(0) => return Err(Error::Network),
            Ok(n) => data = &data[n..],
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::Interrupted
                        | std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => return Err(Error::Network),
        }
    }
    Ok(())
}
fn frame(stream: &mut TcpStream, control: &AtomicU8, deadline: Instant) -> Result<Vec<u8>, Error> {
    let mut header = [0u8; 4];
    read_exact(stream, &mut header, control, deadline)?;
    let len = u32::from_be_bytes(header) as usize;
    if len > MAX_FRAME {
        return Err(Error::Protocol);
    }
    let mut out = vec![0; len];
    read_exact(stream, &mut out, control, deadline)?;
    Ok(out)
}
fn word(data: &[u8]) -> u32 {
    u32::from_be_bytes(data.try_into().unwrap())
}

struct PeerState {
    choked: bool,
    bitfield_seen: bool,
    have: Vec<u8>,
    count: usize,
}
impl PeerState {
    fn new(count: usize) -> Self {
        Self {
            choked: true,
            bitfield_seen: false,
            have: vec![0; count.div_ceil(8)],
            count,
        }
    }
    fn has(&self, index: usize) -> bool {
        self.have[index / 8] & (0x80 >> (index % 8)) != 0
    }
    fn command(&mut self, msg: &[u8]) -> Result<(), Error> {
        let Some((&id, payload)) = msg.split_first() else {
            return Ok(());
        };
        match (id, payload.len()) {
            (0, 0) => self.choked = true,
            (1, 0) => self.choked = false,
            (2 | 3, 0) => {} // Ignore peer interest. We never unchoke or upload.
            (4, 4) => {
                let idx = word(payload) as usize;
                if idx >= self.count {
                    return Err(Error::Protocol);
                }
                self.have[idx / 8] |= 0x80 >> (idx % 8);
            }
            (5, len) if !self.bitfield_seen && len == self.have.len() => {
                let rem = self.count % 8;
                if rem > 0 && payload[len - 1] & ((1u8 << (8 - rem)) - 1) != 0 {
                    return Err(Error::Protocol);
                }
                self.have.copy_from_slice(payload);
                self.bitfield_seen = true;
            }
            (6 | 8, 12) => {} // Requests and cancels are ignored: peer stays choked.
            _ => return Err(Error::Protocol), // no extension negotiation
        }
        Ok(())
    }
}

/// Download verified pieces from one explicit complete seeder. Caller supplies
/// securely opened, truncated private scratch file. Pause restarts from zero.
/// acquire() is the shared BAM byte limiter; verified progress only is emitted.
pub fn transfer(
    torrent: &Torrent,
    peer: SocketAddr,
    mut output: File,
    control: &AtomicU8,
    acquire: impl Fn(usize) -> bool,
    progress: impl Fn(u64, u64, f64),
) -> Result<u64, Error> {
    if stopped(control) {
        return Err(Error::Stopped);
    }
    parse_peer(&peer.to_string())?;
    let mut stream = TcpStream::connect_timeout(&peer, Duration::from_secs(5)).map_err(|_| {
        if stopped(control) {
            Error::Stopped
        } else {
            Error::Network
        }
    })?;
    stream
        .set_read_timeout(Some(Duration::from_millis(200)))
        .map_err(|_| Error::Network)?;
    stream
        .set_write_timeout(Some(Duration::from_millis(200)))
        .map_err(|_| Error::Network)?;
    let mut handshake = [0u8; 68];
    handshake[..20].copy_from_slice(PROTOCOL);
    handshake[28..48].copy_from_slice(&torrent.info_hash);
    handshake[48..56].copy_from_slice(b"-BA0001-");
    handshake[56..].copy_from_slice(&uuid::Uuid::new_v4().as_bytes()[..12]);
    let deadline = Instant::now() + IO_DEADLINE;
    send(&mut stream, &handshake, control, deadline)?;
    let mut response = [0u8; 68];
    read_exact(&mut stream, &mut response, control, deadline)?;
    if &response[..20] != PROTOCOL
        || response[28..48] != torrent.info_hash
        || response[48..] == handshake[48..]
    {
        return Err(Error::Protocol);
    }
    // Interested; local and remote start choked by default.
    send(
        &mut stream,
        &[0, 0, 0, 1, 2],
        control,
        Instant::now() + IO_DEADLINE,
    )?;
    let start = Instant::now();
    let mut state = PeerState::new(torrent.hashes.len());
    let mut completed = 0u64;
    progress(0, torrent.total, 0.);
    for (index, hash) in torrent.hashes.iter().enumerate() {
        let len = (torrent.total - completed).min(torrent.piece_length as u64) as usize;
        let mut piece = Vec::with_capacity(len);
        while piece.len() < len {
            let deadline = Instant::now() + IO_DEADLINE;
            while state.choked || !state.has(index) {
                if state.bitfield_seen && !state.has(index) {
                    return Err(Error::MissingPiece);
                }
                let message = frame(&mut stream, control, deadline)?;
                state.command(&message)?;
            }
            let offset = piece.len();
            let n = (len - offset).min(BLOCK);
            if !acquire(n) || stopped(control) {
                return Err(Error::Stopped);
            }
            let mut request = [0u8; 17];
            request[..4].copy_from_slice(&13u32.to_be_bytes());
            request[4] = 6;
            request[5..9].copy_from_slice(&(index as u32).to_be_bytes());
            request[9..13].copy_from_slice(&(offset as u32).to_be_bytes());
            request[13..17].copy_from_slice(&(n as u32).to_be_bytes());
            let deadline = Instant::now() + IO_DEADLINE;
            send(&mut stream, &request, control, deadline)?;
            loop {
                let msg = frame(&mut stream, control, deadline)?;
                if msg.first() == Some(&7) {
                    if msg.len() != n + 9
                        || word(&msg[1..5]) != index as u32
                        || word(&msg[5..9]) != offset as u32
                    {
                        return Err(Error::Protocol);
                    }
                    piece.extend_from_slice(&msg[9..]);
                    break;
                }
                state.command(&msg)?;
                // A choked outstanding block is intentionally restarted via
                // explicit retry rather than speculatively requesting duplicates.
                if state.choked {
                    return Err(Error::MissingPiece);
                }
            }
        }
        let digest: [u8; 20] = Sha1::digest(&piece).into();
        if &digest != hash {
            return Err(Error::DigestMismatch);
        }
        if stopped(control) {
            return Err(Error::Stopped);
        }
        output.write_all(&piece).map_err(|_| Error::Disk)?;
        completed += piece.len() as u64;
        progress(
            completed,
            torrent.total,
            completed as f64 / start.elapsed().as_secs_f64().max(0.1),
        );
    }
    if completed != torrent.total {
        return Err(Error::Protocol);
    }
    if stopped(control) {
        return Err(Error::Stopped);
    }
    output.sync_all().map_err(|_| Error::Disk)?;
    // No have/bitfield announcements or seeding; close immediately.
    Ok(completed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, path::PathBuf, thread};
    fn meta(name: &str, bytes: &[u8]) -> Vec<u8> {
        let mut out = format!(
            "d4:infod6:lengthi{}e4:name{}:{}12:piece lengthi16384e6:pieces{}:",
            bytes.len(),
            name.len(),
            name,
            bytes.len().div_ceil(BLOCK) * 20
        )
        .into_bytes();
        for piece in bytes.chunks(BLOCK) {
            out.extend_from_slice(&Sha1::digest(piece));
        }
        out.extend_from_slice(b"ee");
        out
    }
    fn temp() -> PathBuf {
        std::env::temp_dir().join(format!("bam-torrent-{}", uuid::Uuid::new_v4()))
    }
    #[test]
    fn validates_canonical_metainfo_and_only_safe_single_path() {
        let t = parse_metainfo(&meta("fixture.bin", b"hello")).unwrap();
        assert_eq!(t.name, "fixture.bin");
        assert_eq!(t.total, 5);
        assert!(parse_metainfo(&meta("../fixture.bin", b"hello")).is_err());
        assert!(
            parse_metainfo(b"d4:infod6:lengthi01e4:name1:a12:piece lengthi16384e6:pieces0:ee")
                .is_err()
        );
        assert!(parse_metainfo(b"d4:infod5:fileslee").is_err());
        let mut bad = meta("fixture.bin", b"hello");
        bad.pop();
        assert!(parse_metainfo(&bad).is_err());
        assert!(parse_peer("localhost:123").is_err());
        assert!(parse_peer("0.0.0.0:0").is_err());
        assert!(parse_peer("224.0.0.1:123").is_err());
    }
    enum Fixture {
        Good,
        Corrupt,
        Stalled,
    }
    fn seed(t: &Torrent, data: Vec<u8>, mode: Fixture) -> (SocketAddr, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let hash = t.info_hash;
        let count = t.hashes.len();
        let worker = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let (mut stream, _) = loop {
                match listener.accept() {
                    Ok(p) => break p,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(10))
                    }
                    Err(e) => panic!("fixture accept {e}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut h = [0; 68];
            stream.read_exact(&mut h).unwrap();
            assert_eq!(&h[..20], PROTOCOL);
            assert_eq!(h[28..48], hash);
            h[48..68].copy_from_slice(b"-TEST00-local-seeder");
            stream.write_all(&h).unwrap();
            let mut bitfield = vec![0u8; count.div_ceil(8)];
            for i in 0..count {
                bitfield[i / 8] |= 0x80 >> (i % 8);
            }
            stream
                .write_all(&((bitfield.len() + 1) as u32).to_be_bytes())
                .unwrap();
            stream.write_all(&[5]).unwrap();
            stream.write_all(&bitfield).unwrap();
            stream.write_all(&[0, 0, 0, 1, 1]).unwrap();
            let mut requests = 0usize;
            loop {
                let mut header = [0; 4];
                if stream.read_exact(&mut header).is_err() {
                    break;
                }
                let len = u32::from_be_bytes(header) as usize;
                assert!(len <= 13);
                let mut msg = vec![0; len];
                if stream.read_exact(&mut msg).is_err() {
                    break;
                }
                if msg.first() == Some(&2) {
                    continue;
                }
                assert_eq!(msg.first(), Some(&6));
                let index = word(&msg[1..5]) as usize;
                let offset = word(&msg[5..9]) as usize;
                let n = word(&msg[9..13]) as usize;
                let a = index * BLOCK + offset;
                assert!(n > 0 && n <= BLOCK && a + n <= data.len());
                if matches!(mode, Fixture::Stalled) {
                    thread::sleep(Duration::from_millis(450));
                    break;
                }
                let mut response = Vec::new();
                response.extend_from_slice(&((n + 9) as u32).to_be_bytes());
                response.push(7);
                response.extend_from_slice(&(index as u32).to_be_bytes());
                response.extend_from_slice(&(offset as u32).to_be_bytes());
                response.extend_from_slice(&data[a..a + n]);
                if matches!(mode, Fixture::Corrupt) {
                    response[13] ^= 1;
                }
                if stream.write_all(&response).is_err() {
                    break;
                }
                requests += 1;
            }
            if matches!(mode, Fixture::Good) {
                assert_eq!(requests, count);
            }
        });
        (addr, worker)
    }
    #[test]
    fn transfers_owned_mult_piece_fixture_from_explicit_local_seeder() {
        let bytes: Vec<u8> = (0..(BLOCK * 2 + 123)).map(|i| (i % 251) as u8).collect();
        let t = parse_metainfo(&meta("fixture.bin", &bytes)).unwrap();
        let (peer, worker) = seed(&t, bytes.clone(), Fixture::Good);
        let p = temp();
        let c = AtomicU8::new(0);
        let mut_verified = std::cell::Cell::new(0);
        let paid = std::cell::Cell::new(0usize);
        let result = transfer(
            &t,
            peer,
            File::create(&p).unwrap(),
            &c,
            |n| {
                paid.set(paid.get() + n);
                true
            },
            |done, _, _| mut_verified.set(done),
        );
        worker.join().unwrap();
        assert_eq!(result, Ok(bytes.len() as u64));
        assert_eq!(fs::read(&p).unwrap(), bytes);
        assert_eq!(mut_verified.get(), bytes.len() as u64);
        assert_eq!(paid.get(), bytes.len());
        fs::remove_file(p).unwrap();
    }
    #[test]
    fn rejects_corrupt_piece_without_writing_it() {
        let bytes = b"fixture".to_vec();
        let t = parse_metainfo(&meta("fixture.bin", &bytes)).unwrap();
        let (peer, worker) = seed(&t, bytes, Fixture::Corrupt);
        let p = temp();
        assert_eq!(
            transfer(
                &t,
                peer,
                File::create(&p).unwrap(),
                &AtomicU8::new(0),
                |_| true,
                |_, _, _| {}
            ),
            Err(Error::DigestMismatch)
        );
        worker.join().unwrap();
        assert_eq!(fs::metadata(&p).unwrap().len(), 0);
        fs::remove_file(p).unwrap();
    }
    #[test]
    fn rejects_unsolicited_or_oversized_peer_frames() {
        let bytes = b"fixture".to_vec();
        let t = parse_metainfo(&meta("fixture.bin", &bytes)).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut hello = [0; 68];
            stream.read_exact(&mut hello).unwrap();
            hello[48..68].copy_from_slice(b"-TEST00-local-seeder");
            stream.write_all(&hello).unwrap();
            stream
                .write_all(&((MAX_FRAME + 1) as u32).to_be_bytes())
                .unwrap();
        });
        let p = temp();
        assert_eq!(
            transfer(
                &t,
                addr,
                File::create(&p).unwrap(),
                &AtomicU8::new(0),
                |_| true,
                |_, _, _| {}
            ),
            Err(Error::Protocol)
        );
        worker.join().unwrap();
        assert_eq!(fs::metadata(&p).unwrap().len(), 0);
        fs::remove_file(p).unwrap();
    }
    #[test]
    fn cancels_stalled_peer() {
        let bytes = b"fixture".to_vec();
        let t = parse_metainfo(&meta("fixture.bin", &bytes)).unwrap();
        let (peer, worker) = seed(&t, bytes, Fixture::Stalled);
        let p = temp();
        let c = AtomicU8::new(0);
        thread::scope(|s| {
            s.spawn(|| {
                thread::sleep(Duration::from_millis(150));
                c.store(2, Ordering::Relaxed);
            });
            assert_eq!(
                transfer(
                    &t,
                    peer,
                    File::create(&p).unwrap(),
                    &c,
                    |_| true,
                    |_, _, _| {}
                ),
                Err(Error::Stopped)
            );
        });
        worker.join().unwrap();
        fs::remove_file(p).unwrap();
    }
}
