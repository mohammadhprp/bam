# BAM

Fast, native downloads for macOS. Built with Rust, Rune and optional Blood kernels.

![BAM](assets/preview.png)

## Features

- Parallel HTTP(S) downloads, verified resume and retry.
- Batch links, clipboard paste, priorities and a persistent queue.
- Bandwidth limits, scheduled starts and verified mirror failover.
- Anonymous FTP(S), direct-peer torrent beta, and local file tools.
- Comic Paper and Midnight Ink themes. No account or telemetry.

## Download

[Get BAM for Apple Silicon](https://github.com/mohammadhprp/bam/releases/latest) — macOS 15+.

Download the DMG and drag BAM into Applications. In BAM, use **BAM → Check for Updates…** to check for new stable versions and download a verified installer. Release builds are ad-hoc signed, not notarized; quit and replace BAM through Finder to install.

## Build

Requires Rust 1.99.1 and the macOS command-line tools.

```sh
cargo test --locked --release
cargo build --locked --release
sh scripts/bundle.sh
open dist/BAM.app
```

Run `sh scripts/build-release.sh` to create a release DMG and SHA-256 checksum.

## License

[MIT](LICENSE) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md)
