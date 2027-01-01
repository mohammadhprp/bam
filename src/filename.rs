//! Resolve advisory names without interpreting URLs or HTTP headers as paths.
use crate::batch_suggestion::validate_name;
use reqwest::header::{CONTENT_DISPOSITION, CONTENT_TYPE, HeaderMap};
use std::path::Path;
use url::Url;

fn decoded(raw: &str, separator: u8) -> Option<String> {
    let mut input = raw.bytes();
    let mut out = Vec::with_capacity(raw.len().min(280));
    while let Some(b) = input.next() {
        if b == separator {
            let high = (input.next()? as char).to_digit(16)? as u8;
            let low = (input.next()? as char).to_digit(16)? as u8;
            out.push(high * 16 + low);
        } else {
            out.push(b);
        }
        if out.len() > 140 {
            return None;
        }
    }
    let name = String::from_utf8(out).ok()?;
    // Never decode twice or accept encoded path separators or bidi overrides.
    if name.contains('%')
        || name
            .chars()
            .any(|c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    {
        return None;
    }
    validate_name(&name).ok()?;
    Some(name)
}

fn safe(raw: &str) -> Option<String> {
    decoded(raw, b'%')
}

fn suffix(name: &str) -> Option<&str> {
    let ext = Path::new(name).extension()?.to_str()?;
    (!ext.is_empty()
        && ext.len() <= 12
        && ext.bytes().all(|b| b.is_ascii_alphanumeric())
        && ext.bytes().any(|b| b.is_ascii_alphabetic()))
    .then_some(ext)
}

fn known_suffix(name: &str) -> bool {
    suffix(name).is_some_and(|e| {
        crate::files::Kind::from_extension(e) != crate::files::Kind::Other
            || matches!(
                e.to_ascii_lowercase().as_str(),
                "bin"
                    | "epub"
                    | "mobi"
                    | "exe"
                    | "apk"
                    | "deb"
                    | "rpm"
                    | "torrent"
                    | "srt"
                    | "vtt"
                    | "m2ts"
                    | "ts"
                    | "m4v"
                    | "mpg"
                    | "mpeg"
            )
    })
}

fn hex_name(raw: &str) -> Option<String> {
    if raw.len() < 8
        || raw.len() > 280
        || raw.len() % 2 != 0
        || !raw.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return None;
    }
    let bytes = raw
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            let a = (pair[0] as char).to_digit(16)? as u8;
            let b = (pair[1] as char).to_digit(16)? as u8;
            Some(a * 16 + b)
        })
        .collect::<Option<Vec<u8>>>()?;
    let name = String::from_utf8(bytes).ok()?;
    validate_name(&name).ok()?;
    (!name.contains('%')
        && known_suffix(&name)
        && !name
            .chars()
            .any(|c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')))
    .then_some(name)
}

/// Prefer a real, extension-bearing URL path component, even if the CDN puts
/// opaque tokens after it. Only decode hex when it demonstrably resembles a filename.
/// Never use query or fragment values, authentication tokens or IP addresses.
fn url_name(url: &Url) -> Option<String> {
    let parts = url.path_segments()?.collect::<Vec<_>>();
    for (i, raw) in parts.iter().rev().enumerate() {
        if let Some(name) = hex_name(raw) {
            return Some(name);
        }
        if let Some(name) = safe(raw) {
            if known_suffix(&name) || (i == 0 && suffix(&name).is_some()) {
                return Some(name);
            }
        }
    }
    // Keep meaningful ordinary terminal names, but not opaque CDN path tails.
    let raw = parts.last()?;
    let name = safe(raw)?;
    if name.len() <= 64
        && name.bytes().any(|c| c.is_ascii_alphabetic())
        && !name.bytes().all(|c| c.is_ascii_hexdigit())
        && !name.contains('=')
    {
        Some(name)
    } else {
        None
    }
}

pub fn suggested(url: &Url) -> String {
    url_name(url).unwrap_or_else(|| "download".into())
}

fn disposition(raw: &str) -> Option<String> {
    if raw.len() > 4096 {
        return None;
    }
    // Split only outside quoted strings. Escaped quotes and backslashes are
    // rejected by name validation instead of being interpreted as paths.
    let mut parts = vec![];
    let (mut start, mut quoted, mut escaped) = (0, false, false);
    for (i, c) in raw.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' && quoted {
            escaped = true;
            continue;
        }
        if c == '"' {
            quoted = !quoted;
        }
        if c == ';' && !quoted {
            parts.push(&raw[start..i]);
            start = i + 1;
        }
    }
    if quoted || escaped {
        return None;
    }
    parts.push(&raw[start..]);
    let (mut ordinary, mut extended) = (None, None);
    for part in parts.into_iter().skip(1) {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        let v = value.trim();
        if key.trim().eq_ignore_ascii_case("filename*") {
            if extended.is_some() {
                return None;
            }
            let Some((encoding, rest)) = v.split_once('\'') else {
                continue;
            };
            let Some((_, encoded)) = rest.split_once('\'') else {
                continue;
            };
            if encoding.eq_ignore_ascii_case("utf-8") {
                extended = safe(encoded);
            }
        } else if key.trim().eq_ignore_ascii_case("filename") {
            if ordinary.is_some() {
                return None;
            }
            let v = if let Some(inside) = v.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                inside
            } else {
                v
            };
            ordinary = safe(v);
        }
    }
    extended.or(ordinary)
}

fn mime_extension(headers: &HeaderMap) -> Option<&'static str> {
    let mime = headers
        .get(CONTENT_TYPE)?
        .to_str()
        .ok()?
        .split(';')
        .next()?
        .trim()
        .to_ascii_lowercase();
    Some(match mime.as_str() {
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/x-matroska" => "mkv",
        "video/webm" => "webm",
        "video/x-msvideo" => "avi",
        "audio/mpeg" => "mp3",
        "audio/mp4" => "m4a",
        "audio/flac" => "flac",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/ogg" => "ogg",
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/tiff" => "tiff",
        "image/heic" => "heic",
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        "application/x-7z-compressed" => "7z",
        "application/gzip" => "gz",
        "text/plain" => "txt",
        "text/csv" => "csv",
        _ => return None,
    })
}

/// Called for a successful response only. Explicit and already-persisted user
/// filenames are never passed here. Header metadata cannot escape the chosen directory.
pub fn response_name(original: &Url, final_url: &Url, headers: &HeaderMap) -> Option<String> {
    let name = headers
        .get(CONTENT_DISPOSITION)
        .and_then(|h| h.to_str().ok())
        .and_then(disposition)
        .or_else(|| url_name(final_url).filter(|n| suffix(n).is_some()))
        .or_else(|| url_name(original).filter(|n| suffix(n).is_some()))
        .or_else(|| url_name(final_url))
        .or_else(|| url_name(original))
        .unwrap_or_else(|| "download".into());
    if suffix(&name).is_some() {
        return Some(name);
    }
    let ext = mime_extension(headers)?;
    let candidate = format!("{name}.{ext}");
    validate_name(&candidate).ok()?;
    Some(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }
    #[test]
    fn cdn_path_and_percent_encoded_names() {
        let hex = "466978747572652e44656d6f2e31303830702e6d7034";
        assert_eq!(
            suggested(&url(&format!(
                "https://example.invalid/3a/opaque/{hex}/1234/192.0.2.1/1150/?token=secret.mp4"
            ))),
            "Fixture.Demo.1080p.mp4"
        );
        assert_eq!(
            suggested(&url("https://example.invalid/Some%20Video.mp4/token/")),
            "Some Video.mp4"
        );
        assert_eq!(
            suggested(&url(
                "https://example.invalid/path/2f6574632f7061737377642e6d7034/"
            )),
            "download"
        );
        assert_eq!(
            suggested(&url("https://example.invalid/%2e%2e%2fescape.mp4")),
            "download"
        );
        assert_eq!(
            suggested(&url("https://example.invalid/abcdef/1234/")),
            "download"
        );
        assert_eq!(
            suggested(&url("https://example.invalid/opaque/192.0.2.1/")),
            "download"
        );
    }
    #[test]
    fn response_precedence_and_safe_mime() {
        let u = url("https://example.invalid/opaque/");
        let mut h = HeaderMap::new();
        h.insert(CONTENT_TYPE, "video/mp4; charset=binary".parse().unwrap());
        assert_eq!(response_name(&u, &u, &h).as_deref(), Some("download.mp4"));
        h.insert(
            CONTENT_DISPOSITION,
            "attachment; filename=backup.mp4; filename*=UTF-8''Demo%20%E2%9C%93.mp4"
                .parse()
                .unwrap(),
        );
        assert_eq!(response_name(&u, &u, &h).as_deref(), Some("Demo ✓.mp4"));
        h.insert(
            CONTENT_DISPOSITION,
            "attachment; filename=../../bad.mp4".parse().unwrap(),
        );
        assert_eq!(response_name(&u, &u, &h).as_deref(), Some("download.mp4"));
        h.insert(
            CONTENT_DISPOSITION,
            "attachment; filename=\"sample; part.mp4\"".parse().unwrap(),
        );
        assert_eq!(
            response_name(&u, &u, &h).as_deref(),
            Some("sample; part.mp4")
        );
        h.clear();
        h.insert(CONTENT_TYPE, "application/octet-stream".parse().unwrap());
        assert_eq!(response_name(&u, &u, &h), None);
    }
}
