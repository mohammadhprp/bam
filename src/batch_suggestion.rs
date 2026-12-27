//! Conservative, local-only batch destination planning.
//!
//! URL suggestions are advisory only. This module does not create directories,
//! write files, inspect query strings, or contact any network service.
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};
use url::Url;

const MAX_NAME_BYTES: usize = 140;

/// A safe single file/folder name rather than a path. Preserve user-entered
/// Unicode and spaces, but reject hidden/relative path components and portable
/// path separators, control characters, and reserved names.
pub fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > MAX_NAME_BYTES
        || name.trim() != name
        || name.starts_with('.')
        || name.ends_with('.')
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
        })
    {
        return Err(
            "Use a single file or folder name, without separators or hidden paths (max 140 bytes)."
                .into(),
        );
    }
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
    {
        return Err("Choose a different file or folder name.".into());
    }
    Ok(())
}

/// Suggest the deepest meaningful shared directory component. If the URLs
/// share only a generic path or root, use a meaningful common filename prefix,
/// then the common hostname. Different origins or a single link never produce
/// an automatic folder suggestion. Queries/fragments/credentials are ignored.
pub fn suggest_folder(urls: &[Url]) -> Option<String> {
    let first = urls.first()?;
    if urls.len() < 2
        || first.host_str().is_none()
        || urls.iter().any(|u| {
            u.host_str() != first.host_str()
                || u.port_or_known_default() != first.port_or_known_default()
                || !matches!(u.scheme(), "http" | "https" | "ftp" | "ftps")
                || !u.username().is_empty()
                || u.password().is_some()
        })
    {
        return None;
    }
    let paths: Vec<Vec<Option<String>>> = urls
        .iter()
        .map(|u| {
            u.path_segments()
                .map(|p| p.map(decode_component).collect())
                .unwrap_or_default()
        })
        .collect();
    let min_len = paths.iter().map(|p| p.len().saturating_sub(1)).min()?;
    let mut deepest = None;
    for i in 0..min_len {
        let component = paths[0].get(i)?.as_ref();
        // Stop on malformed/encoded separators and mismatched levels rather
        // than skipping them and accidentally joining unrelated path segments.
        let Some(component) = component else { break };
        if paths
            .iter()
            .any(|p| p.get(i).and_then(Option::as_ref) != Some(component))
        {
            break;
        }
        if meaningful(component) {
            deepest = Some(component.clone());
        }
    }
    deepest.or_else(|| common_file_prefix(&paths)).or_else(|| {
        let host = first.host_str()?;
        // Locally scoped/IP hostnames don't make useful folder labels.
        if host.contains(':') || host.parse::<std::net::IpAddr>().is_ok() || !host.contains('.') {
            return None;
        }
        validate_name(host).ok()?;
        Some(host.to_owned())
    })
}

fn decode_component(raw: &str) -> Option<String> {
    let mut out = Vec::with_capacity(raw.len());
    let mut bytes = raw.as_bytes().iter().copied();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let digit = |b: u8| (b as char).to_digit(16).map(|x| x as u8);
            out.push((digit(bytes.next()?)? << 4) | digit(bytes.next()?)?);
        } else {
            out.push(b);
        }
    }
    let name = String::from_utf8(out).ok()?;
    // A decoded "%" could allow confusing double encoding. Do not suggest it.
    if name.contains('%') || validate_name(&name).is_err() {
        return None;
    }
    Some(name)
}

fn meaningful(s: &str) -> bool {
    let lower = s.to_lowercase();
    if s.chars().count() < 3
        || s.len() > 96
        || matches!(
            lower.as_str(),
            "api"
                | "file"
                | "files"
                | "download"
                | "downloads"
                | "dl"
                | "assets"
                | "asset"
                | "static"
                | "public"
                | "data"
                | "content"
                | "media"
                | "release"
                | "releases"
                | "dist"
                | "bin"
                | "raw"
                | "storage"
                | "objects"
                | "secure"
                | "private"
                | "token"
                | "signed"
                | "uploads"
                | "upload"
        )
    {
        return false;
    }
    // Avoid numeric IDs, version markers, UUIDs and opaque long token-like
    // components. This is conservative heuristics, not secret detection.
    if lower
        .chars()
        .all(|c| c.is_ascii_digit() || c == '.' || c == '-' || c == '_')
        || lower
            .strip_prefix('v')
            .is_some_and(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == '.'))
        || (s.len() >= 16 && lower.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))
        || (s.len() >= 24
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
    {
        return false;
    }
    true
}

fn common_file_prefix(paths: &[Vec<Option<String>>]) -> Option<String> {
    let stems: Vec<_> = paths
        .iter()
        .map(|p| {
            let name = p.last()?.as_ref()?;
            Path::new(name).file_stem()?.to_str()
        })
        .collect::<Option<Vec<_>>>()?;
    // The common stem must differ in filenames and end at a meaningful
    // delimiter (never guess from arbitrary partial words).
    let mut prefix = *stems.first()?;
    for stem in &stems[1..] {
        prefix = &prefix[..prefix
            .chars()
            .zip(stem.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum::<usize>()];
    }
    if stems.iter().all(|stem| *stem == prefix) {
        return None;
    }
    let end = prefix
        .char_indices()
        .rev()
        .find(|(_, c)| matches!(c, ' ' | '-' | '_' | '.'))
        .map(|(i, _)| i)?;
    let name = prefix[..end].trim_end_matches([' ', '-', '_', '.']);
    if meaningful(name) && validate_name(name).is_ok() {
        Some(name.to_owned())
    } else {
        None
    }
}

/// Reserve a unique destination in an *existing* absolute folder, including
/// queued paths and dangling symlinks. Canonicalize directories to catch aliases.
/// Case-insensitive comparison is conservative across common macOS volumes.
/// The engine still must perform its final atomic no-overwrite publication.
pub fn allocate_path(
    dir: &Path,
    name: &str,
    reserved: &mut HashSet<PathBuf>,
) -> Result<PathBuf, String> {
    validate_name(name)?;
    if !dir.is_absolute() || !dir.is_dir() {
        return Err("Choose an existing absolute destination folder.".into());
    }
    let dir = fs::canonicalize(dir).map_err(|_| "Cannot access destination folder.".to_string())?;
    // Compare existing reservations even if earlier jobs stored an alias.
    let canonical_reservations: HashSet<_> = reserved
        .iter()
        .filter_map(|p| {
            let parent = fs::canonicalize(p.parent()?).ok()?;
            Some((parent, p.file_name()?.to_string_lossy().to_lowercase()))
        })
        .collect();
    let path = Path::new(name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    let ext = path.extension().and_then(|s| s.to_str());
    for i in 0..10_000 {
        let actual = match (i, ext) {
            (0, _) => name.to_owned(),
            (_, Some(ext)) => format!("{stem} ({i}).{ext}"),
            (_, None) => format!("{name} ({i})"),
        };
        let candidate = dir.join(&actual);
        if reserved.contains(&candidate)
            || canonical_reservations.contains(&(dir.clone(), actual.to_lowercase()))
        {
            continue;
        }
        match fs::symlink_metadata(&candidate) {
            Ok(_) => continue, // includes a dangling symlink
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                reserved.insert(candidate.clone());
                return Ok(candidate);
            }
            Err(_) => return Err("Cannot check the destination filename.".into()),
        }
    }
    Err("Too many files with the same name; choose another filename.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn urls(strings: &[&str]) -> Vec<Url> {
        strings.iter().map(|s| Url::parse(s).unwrap()).collect()
    }

    #[test]
    fn deepest_common_decoded_folder() {
        assert_eq!(
            suggest_folder(&urls(&[
                "https://cdn.example.org/downloads/Studio%20Assets/textures/a.zip?secret=abcd",
                "https://cdn.example.org/downloads/Studio%20Assets/audio/b.zip?token=xyz#private"
            ]))
            .as_deref(),
            Some("Studio Assets")
        );
    }
    #[test]
    fn shared_file_pattern_not_query() {
        assert_eq!(
            suggest_folder(&urls(&[
                "https://cdn.example.org/files/Project-X_part01.zip?token=MySecret",
                "https://cdn.example.org/files/Project-X_part02.zip?token=MySecret"
            ]))
            .as_deref(),
            Some("Project-X")
        );
        assert_eq!(
            suggest_folder(&urls(&[
                "https://cdn.example.org/files/alpha.zip?token=private",
                "https://cdn.example.org/files/beta.zip?token=private"
            ]))
            .as_deref(),
            Some("cdn.example.org")
        );
    }
    #[test]
    fn rejects_mixed_hosts_single_and_credentials() {
        assert_eq!(
            suggest_folder(&urls(&["https://x.example.org/Project/a.zip"])),
            None
        );
        assert_eq!(
            suggest_folder(&urls(&[
                "https://x.example.org/Project/a.zip",
                "https://y.example.org/Project/b.zip"
            ])),
            None
        );
        assert_eq!(
            suggest_folder(&urls(&[
                "https://person:password@x.example.org/Project/a.zip",
                "https://x.example.org/Project/b.zip"
            ])),
            None
        );
    }
    #[test]
    fn encoded_separators_and_opaque_ids_do_not_become_folders() {
        for component in [
            "foo%2Fbar",
            "foo%5Cbar",
            "%252e%252e",
            "f9f4e961fe25dbbe402bd92389",
            "445634733",
            "v2.1.0",
            "12345678-1234-5678-9abc-123456789abc",
        ] {
            let a = format!("https://cdn.example.org/files/{component}/a.zip");
            let b = format!("https://cdn.example.org/files/{component}/b.zip");
            assert_eq!(
                suggest_folder(&urls(&[&a, &b])).as_deref(),
                Some("cdn.example.org"),
                "{component}"
            );
        }
    }
    #[test]
    fn strict_single_component_validation() {
        for name in [
            "", ".", "..", "../a", "a/b", "a\\b", "/tmp/x", "a\n", ".hidden", "a:", "foo.", " foo",
            "foo ", "CON.txt", "NUL", "COM1.zip", "LPT3",
        ] {
            assert!(validate_name(name).is_err(), "{name:?}");
        }
        assert!(validate_name(&"é".repeat(100)).is_err());
        for name in [
            "Photo 1.jpg",
            "پروژه.zip",
            "東京",
            "my_project",
            "book-v1.2.pdf",
        ] {
            assert!(validate_name(name).is_ok(), "{name:?}");
        }
    }
    #[test]
    fn collision_safe_paths_across_batches_and_aliases() {
        let root = std::env::temp_dir().join(format!(
            "bam-batch-fixture-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir(&root).unwrap();
        let a = root.join("a");
        let b = root.join("b");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        fs::write(a.join("photo.png"), b"existing").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(a.join("absent"), a.join("photo (1).png")).unwrap();
            std::os::unix::fs::symlink(&a, root.join("alias")).unwrap();
        }
        let mut reserved = HashSet::new();
        let one = allocate_path(&a, "photo.png", &mut reserved).unwrap();
        #[cfg(unix)]
        assert_eq!(one.file_name().unwrap(), "photo (2).png");
        let two = allocate_path(&a, "photo.png", &mut reserved).unwrap();
        assert_ne!(one, two);
        let three = allocate_path(&b, "photo.png", &mut reserved).unwrap();
        assert_eq!(three.file_name().unwrap(), "photo.png");
        assert!(!three.exists()); // planning does not create files
        #[cfg(unix)]
        {
            let via_alias = allocate_path(&root.join("alias"), "photo.png", &mut reserved).unwrap();
            assert_ne!(via_alias, one);
            assert_ne!(via_alias, two);
            assert_eq!(via_alias.parent().unwrap(), one.parent().unwrap());
        }
        let reserved_upper = allocate_path(&a, "CASE.txt", &mut reserved).unwrap();
        let reserved_lower = allocate_path(&a, "case.txt", &mut reserved).unwrap();
        assert_ne!(
            reserved_upper
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_lowercase(),
            reserved_lower
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_lowercase()
        );
        assert!(allocate_path(&root.join("missing"), "a.zip", &mut reserved).is_err());
        assert!(allocate_path(&a, "../a", &mut reserved).is_err());
        assert_eq!(fs::read(a.join("photo.png")).unwrap(), b"existing");
        fs::remove_dir_all(root).unwrap();
    }
}
