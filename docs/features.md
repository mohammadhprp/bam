# BAM feature scope

Current capabilities and planned improvements.

| Capability | BAM today / direction |
|---|---|
| Parallel HTTP downloads and resume | Verified stable ETag and precise ranges; streaming fallback for non-range responses. |
| Start/pause/retry/cancel | Individual and global pause/resume; persistent local queue, no auto-start after a restart. |
| Multiple links | Direct queue paste (Cmd/Ctrl+V), multiline batch, suggested folder (explicit opt-in), individual filename/destination review, validation, deduplication and label. |
| File management | Native Finder reveal; search by filename/host/batch; collapsible status/type/batch groups; distinct file icons. |
| Prioritization | High, normal, low queue order; does not interrupt an active transfer. |
| Safe downloading | TLS verification, no overwrites, no execution, macOS Launch Services quarantine opt-in. Actual quarantine marking depends on OS and is not yet end-to-end verified. |
| Bandwidth limits | Shared payload cap: unlimited, 256 KiB/s, 1 MiB/s, 5 MiB/s across all workers; no claim to cap network overhead. |
| Scheduler / auto-start windows | Explicit one-time hold for new starts (15m, 1h, 24h), persisted; active transfers unaffected. No background or automatic restart starts. Recurring schedules not implemented. |
| Browser integration and supported-site add-ons | Planned as explicitly installed, authorized integrations; no scraping or credential access. |
| BitTorrent, FTP | Not implemented; separate protocol engines and security review required. |
| Remote control | Not implemented; no server/listening port. |
| Media playback, conversion and partial file preview | Planned; no media extraction or automatic execution. |
| Themes, localization, cross-platform distribution | Current native macOS Comic Instrument, English; others planned. |
| Auto-shutdown | Not implemented; would require explicit user opt-in and confirmation. |
| Additional download workflows (multi-mirror, partial archives) | Not implemented; separate designs and security review required. |

BAM stays private in beta, with no public binary release. Network benchmarks use owned synthetic loopback fixtures only.
