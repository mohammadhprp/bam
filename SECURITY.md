# Security

BAM uses Rust's reqwest/rustls for HTTP(S). Never disable TLS validation or store credentials in logs. The queue can contain signed URLs; keep its local state private. Filename derivation cannot escape its chosen destination; finalization never replaces a file. Report security issues privately to the repository owner. This is initial beta software; review downloads before using them.
