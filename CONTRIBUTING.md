# Contributing

## Local setup

Use macOS 15+, Apple Silicon, pinned Rust 1.99.0 and the checked-in Cargo lockfile.

```sh
cargo fmt --check
cargo test --locked --offline --release
cargo build --locked --offline --release
sh scripts/bundle.sh
```

After the first dependency fetch, these commands run entirely locally. Optional Blood
kernels require a compatible compiler (`BLOOD_BIN` or PATH):
`cargo test --locked --release --features blood-kernel`.

## Design and changes

Keep transport correctness, queue persistence, path validation, traffic limits and native
views separated. Preserve keyboard focus, clear state/empty/error presentation and
accessibility. Add a regression test for behavior changes. No hidden background clipboard
reads, implicit remote listeners, automatic execution, or unapproved filesystem writes.
Always avoid credentials, private URLs and user records in fixtures, docs and screenshots.
Use third-party dependencies only when their licenses and maintenance fit the project.

## Verification

Use synthetic loopback servers for protocol tests and compare every output byte; exercise
range mismatches, no-range fallback, changed validators, interrupted transfers, shared
bandwidth limits and no-overwrite behavior. Test persistence, delayed starts, verified mirrors, anonymous FTP, safe local file tools and authenticated local control with temporary directories. Run `node browser/tests/chromium.test.cjs` for the mocked explicit menu handoff; never install the extension or native host automatically. For UI changes, render actual native demo/replay screenshots at
compact and wide sizes; never include real download history. Benchmarks must disclose
their workload and compare against a reference implementation; do not claim network
speedups from synthetic caps as guaranteed Internet performance.

## Publishing

Use conventional commit messages and keep changes small, formatted and verified. Avoid
unnecessary CI runs; local builds are the default. Do not create a public release or change
repository visibility without explicit approval. See [LICENSE](LICENSE),
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md), and [SECURITY.md](SECURITY.md).
