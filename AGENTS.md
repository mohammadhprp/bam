# BAM engineering guide

BAM is a native download manager. Preserve the Comic Instrument design and use real
transfer measurements, not invented progress.

## Boundaries
- `src/ui.rs`: Rune views and native dialogs; no blocking network/file scans in render functions.
- `src/queue.rs`: persisted jobs, safe destination planning, explicit user actions, worker scheduling and progress.
- `src/engine.rs`: protocol validation, safe range/retry/resume and atomic finalization.
- `src/traffic.rs`: shared aggregate payload limit; no sleeping on the UI thread.
- `src/batch_suggestion.rs`: conservative offline folder suggestions and collision-safe path allocation.
- `src/ftp.rs`, `src/mirrors.rs`: anonymous FTP(S) and checksum-verified mirror adapter. Never mix origins or publish failed verification.
- `src/torrent.rs`: explicit direct-peer single-file v1 metainfo and bounded piece verification; no discovery or upload.
- `src/schedule.rs`: local daily start admission windows, never implicit restart.
- `src/removal.rs`: capture final file identity at publication; guarded native Trash only after explicit confirmation. Never retrospectively trust old paths or delete directories.
- `src/video_convert.rs`, `src/zip_extract.rs`, `src/local_output.rs`: bounded derived files, atomic no-overwrite publication, quarantine preservation.
- `src/workflows.rs`: explicit completed-file preview, bounded archive metadata and local conversion; off UI thread when blocking.
- `src/integration.rs`: disabled-by-default authenticated same-account control. Never expose TCP or accept external URLs.
- `src/blood/`, `src/segment.rs`, `src/ranking.rs`: optional pure kernels, validated against a Rust reference. Keep protocol, TLS, trust and filesystem boundaries in Rust.

## Non-negotiable safety
Never log full URLs, signed query parameters, credentials or private file paths. Clipboard reads are explicit paste actions, never background monitoring. Preserve valid partial data on pause, remove only BAM-owned partial data on cancel, and atomically publish without overwriting. Require existing destination folders unless the user explicitly chooses a safe new subfolder. Persist the queue before starting transfers. Do not automatically open or execute downloads; preview, local control or OS actions must be explicit and locally scoped. No network starts on restart. Shutdown requests require a session opt-in and a second explicit confirmation; tests must not perform actual shutdown. Native Trash testing is explicit, synthetic-owned fixtures only.

## Verification
Use Rust 1.99.0, pinned lockfile, local offline release tests and synthetic loopback HTTP fixtures. Test byte integrity, exact 206 bounds/strong validators, fallback, cancellation, no-overwrite, persistence, throttling and scheduled starts. Also verify native right-click menu, per-file persisted priority/connections, checksum failover, local IPC lifecycle. Verify keyboard focus, native dialog flow and compact/wide rendered screenshots with fictitious data. Keep Blood opt-in unless benchmarks show a credible benefit.

Run `cargo fmt --check`, `cargo test --locked --offline --release`, optional Blood tests, and `sh scripts/bundle.sh` after a release build. Favor local verification to avoid unnecessary GitHub Actions runs. Use conventional atomic commits on main; never add CI-skip directives to a commit message or bypass configured checks. Do not change repository visibility or publish releases to a broader audience without explicit owner authorization. Preserve existing user downloads and active running sessions.

## Outstanding verification and scope
Verify FTPS interoperability, native downloaded-file quarantine, and the explicit shutdown confirmation through safe controlled tests before claiming end-to-end coverage. Never execute an actual shutdown in automated tests. Direct-peer torrent is deliberately not general swarm/magnet support; network control, remote partial-archive access, broader codec/language support, and cross-platform distribution are future work. No public binary release until explicitly authorized.

## Release and transfer specifics

- Build the default Rust engine with the pinned lockfile; Blood is opt-in and not
  the default release. Run `cargo fmt --check`, `cargo test --locked --offline --release`,
  and `cargo build --locked --offline --release`. Bundle with `sh scripts/bundle.sh`,
  then package with `sh scripts/package.sh`. For public artifacts use `sh scripts/build-release.sh` to remap machine-local absolute paths. Match Cargo version, plist version
  and release tag. Verify the mounted DMG's strict code signature, executable
  architecture and checksum before publishing. Ad-hoc signatures are not
  Developer ID notarization.
- Clipboard batches are newline-delimited; mixed invalid/duplicate input opens
  review while a focused text field receives normal paste. Folder suggestions
  must be optional, and each filename/destination editable.
- Limit HTTP transfers to two files total, one per original origin and at
  most four range workers per file. Strong ETag, exact 206 Content-Range and
  Content-Length are required before using segmented resume; changed
  representations restart safely. No-range and FTP transfers restart on resume.
  Shared payload bandwidth limits apply to active streams. A stalled blocking
  read may take up to 120 seconds to acknowledge pause. There is no fixed total
  transfer deadline.
- Persist signed URLs only in the private queue; never expose query parameters.
  Segmented assembly can temporarily require two file copies. Never overwrite
  an existing destination, including after a crash between finalization and
  history persistence.
- Verified mirrors are two to eight HTTP(S) endpoints with a trusted SHA-256;
  try independently and publish only verified bytes. Anonymous FTP is
  unencrypted; implicit FTPS uses operating-system transport. No FTP credentials.
- Local tools are explicit: Quick Look, bounded ZIP32 Store/Deflate inspection and
  extraction, native WAV/AIFF/CAF to M4A and MP4/MOV/M4V to up-to-720p M4V.
  Direct-peer single-file v1 torrent accepts a user-provided numeric complete
  seeder; no trackers, DHT, magnets, upload or discovery. Local control is a
  disabled-by-default, authenticated same-account Unix socket.
- Daily time windows and 15m/1h/24h start holds govern new work only. No automatic
  start after reopening. Session shutdown is explicitly confirmed again;
  no forced shutdown. Remove from BAM preserves files; guarded Trash relies
  on recorded unchanged publication identity, never legacy or partial files.

## Historical local measurements

The exact earlier 4,194,311-byte synthetic loopback workload was verified:
one range 26 ms vs four ranges 31 ms unthrottled; with artificial 12 ms per
64 KiB per stream, one range 924 ms vs four ranges 264 ms. These are simulated
limits, not Internet speed guarantees. One million scalar plan widths: Rust
0.539 ms, validated Blood 5.861 ms. 300 × 100,000 synthetic priorities: Rust
65.8 ms, validated Blood 94.9 ms. Keep the Rust defaults; these measurements
do not establish an intrinsic Blood performance advantage.
