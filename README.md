# BAM

A fast, native macOS download manager built with Rust and Rune.

![BAM native preview](assets/preview.png)

Manage HTTP(S) transfers in a compact comic-instrument workspace: grouped receipts, selected-file byte progress, real per-transfer speed history, queue, pause, resume, retry and destination. BAM uses up to four verified byte ranges for a file, otherwise it streams the original response sequentially. No browser extension, no cloud account, no automatic execution of downloaded files.

## Build

macOS 15+, Apple Silicon recommended. Rust 1.99.0 is pinned for the Rune revision.

```sh
cargo test --locked
cargo build --locked --release
sh scripts/bundle.sh
open dist/BAM.app
```

The optional experimental Blood planner is scalar-only and validates its result against Rust. TLS, HTTP validation, filesystem writing, and scheduling remain Rust. Install Blood then run `cargo test --features blood-kernel`; set `BLOOD_BIN` if not on PATH.

## Transfer behavior

- Paste one or more HTTP(S) links (one per line) with Cmd/Ctrl+V in the queue to start downloads using your saved destination. Mixed invalid or duplicate links open for review. Pasting into a text field edits that field normally. In the composer, related URLs suggest an optional safe folder name; review and edit each filename/destination before enqueuing.

- Strong ETag, exact Content-Range and Content-Length required for segmented resume. If representation changes, BAM discards the old chunks and restarts sequentially. No-range transfers restart on resume.
- Two files maximum; one per original HTTP origin, up to four connections per file. Optional shared payload bandwidth presets apply immediately to active streams. Hold new starts for 15 minutes, one hour, or 24 hours; active transfers continue. BAM must remain open for delayed starts. No automatic transfer starts on app restart.
- Private partial folder alongside destination. Atomic hard-link finalization never overwrites an existing file. Segmented assembly can temporarily require two copies of the file; a disk-full failure is reported without replacing existing data.
- Queue state is stored locally with restricted file permissions; full signed URLs must be retained to resume, but are not shown in history or errors. No telemetry.
- If a crash occurs after finalization before history is saved, the original destination is never overwritten on retry; keep the existing file and add a new download if necessary.

## Tests

`cargo test --locked` runs loopback HTTP fixtures for ranges, fallback, changed validator, cancellation, pause/resume and no-overwrite. `cargo test measured_local_throughput -- --ignored --nocapture` compares one versus four local streams with exact byte checks; the per-stream delay is simulated, not a promise of Internet speed.

## License

MIT. See [LICENSE](LICENSE) and [SECURITY.md](SECURITY.md).

### Measured local results

On Apple Silicon, 4,194,311-byte synthetic file, byte-for-byte verified:
- Unthrottled loopback: one range 26 ms, four ranges 31 ms.
- Artificial 12 ms delay per 64 KiB per stream: one range 924 ms, four ranges 264 ms (~3.5×). This is a simulation, not an Internet throughput guarantee.
- One million scalar plan widths: Rust 0.539 ms; validated Blood 5.861 ms. The optional Blood path is slower for this tiny kernel; it is an experimental integration, not the source of transfer acceleration.

A stalled connection may take up to the blocking client's 120-second read timeout to acknowledge a pause; no fixed total transfer deadline is applied.

## Feature roadmap

See [BAM feature scope](docs/features.md) for current capabilities, limitations, and planned improvements.
