# BAM feature scope

Compared with [FDM's modern and legacy feature list](https://www.freedownloadmanager.org/features.htm) and [its feature guide](https://www.freedownloadmanager.org/landing.htm). This is a roadmap, not a claim of feature parity.

| Capability | BAM today / direction |
|---|---|
| Parallel HTTP downloads and resume | Verified stable ETag and precise ranges; streaming fallback for non-range responses. |
| Start/pause/retry/cancel | Individual and global pause/resume; persistent local queue, no auto-start after a restart. |
| Multiple links | Explicit multiline batch, validation, deduplication, label and destination chooser. |
| File management | Native Finder reveal; search by filename/host/batch; collapsible status/type/batch groups; distinct file icons. |
| Prioritization | High, normal, low queue order; does not interrupt an active transfer. |
| Safe downloading | TLS verification, no overwrites, no execution, macOS Launch Services quarantine opt-in. Actual quarantine marking depends on OS and is not yet end-to-end verified. |
| Traffic control / Snail mode | Planned; current limits are connections and concurrent transfers, not bandwidth throttling. |
| Scheduler / auto-start windows | Planned; no implicit scheduled background network requests. |
| Browser integration and supported-site add-ons | Planned as explicitly installed, authorized integrations; no scraping or credential access. |
| BitTorrent, FTP | Not implemented; separate protocol engines and security review required. |
| Remote control | Not implemented; no server/listening port. |
| Media playback, conversion and partial file preview | Planned; no media extraction or automatic execution. |
| Themes, localization, cross-platform distribution | Current native macOS Comic Instrument, English; others planned. |
| Auto-shutdown | Not implemented; would require explicit user opt-in and confirmation. |
| Legacy FDM 3.9: site explorer, HTML spider, multi-mirror, partial ZIP, portable mode, community reports | Not implemented; separate roadmap only, not modern core parity. |

BAM stays private in beta, with no public binary release. Network benchmarks use owned synthetic loopback fixtures only.
