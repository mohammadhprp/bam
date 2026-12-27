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

Run `cargo fmt --check`, `cargo test --locked --offline --release`, optional Blood tests, and `sh scripts/bundle.sh` after a release build. Avoid workflows consuming GitHub Actions. Use conventional atomic commits on main, private source only until the owner explicitly approves public release. Preserve existing user downloads and active running sessions.

## Outstanding verification and scope
Verify FTPS interoperability, native downloaded-file quarantine, and the explicit shutdown confirmation through safe controlled tests before claiming end-to-end coverage. Never execute an actual shutdown in automated tests. Direct-peer torrent is deliberately not general swarm/magnet support; network control, remote partial-archive access, broader codec/language support, and cross-platform distribution are future work. No public binary release until explicitly authorized.
