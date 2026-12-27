//! Explicit native video conversion for completed local files. No network,
//! external encoder install, shell, arbitrary preset, or autoplay.
use crate::local_output::PendingOutput;
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoError {
    Unsupported,
    Unavailable,
    Exists,
    Io,
    Conversion,
    Cancelled,
}
impl VideoError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Unsupported => "Only completed MP4, MOV, and M4V input files can be converted.",
            Self::Unavailable => "The native macOS video converter is unavailable.",
            Self::Exists => "The output file already exists.",
            Self::Io => "Cannot read or publish the local video.",
            Self::Conversion => "The native converter could not decode or encode this media.",
            Self::Cancelled => "Conversion cancelled.",
        }
    }
}
fn ext(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}
pub fn can_convert_video(path: &Path) -> bool {
    cfg!(target_os = "macos")
        && matches!(ext(path).as_str(), "mp4" | "mov" | "m4v")
        && fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
        && Path::new("/usr/bin/avconvert").is_file()
}
fn output_err(e: io::Error) -> VideoError {
    if e.kind() == io::ErrorKind::AlreadyExists {
        VideoError::Exists
    } else {
        VideoError::Io
    }
}
/// Convert to native H.264/AAC M4V using the up-to-720p preset. Run on a
/// worker thread. Native metadata filtering remains enabled.
pub fn convert_to_m4v(
    input: &Path,
    destination: &Path,
    cancel: &AtomicBool,
) -> Result<PathBuf, VideoError> {
    if !cfg!(target_os = "macos") || !Path::new("/usr/bin/avconvert").is_file() {
        return Err(VideoError::Unavailable);
    }
    if !can_convert_video(input) || ext(destination) != "m4v" {
        return Err(VideoError::Unsupported);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(VideoError::Cancelled);
    }
    let input = input.canonicalize().map_err(|_| VideoError::Io)?;
    let pending = PendingOutput::new(destination, "converted.m4v").map_err(output_err)?;
    let mut child = Command::new("/usr/bin/avconvert")
        .arg("--source")
        .arg(&input)
        .args(["--preset", "PresetAppleM4V720pHD", "--output"])
        .arg(pending.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| VideoError::Conversion)?;
    let start = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) || start.elapsed() > Duration::from_secs(30 * 60) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(if cancel.load(Ordering::Relaxed) {
                VideoError::Cancelled
            } else {
                VideoError::Conversion
            });
        }
        match child.try_wait() {
            Ok(Some(s)) if s.success() => break,
            Ok(Some(_)) => return Err(VideoError::Conversion),
            Ok(None) => thread::sleep(Duration::from_millis(100)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(VideoError::Conversion);
            }
        }
    }
    // Native encoder success alone is not enough to publish an empty file.
    let mut f = File::open(pending.path()).map_err(|_| VideoError::Conversion)?;
    let mut header = [0; 8];
    f.read_exact(&mut header)
        .map_err(|_| VideoError::Conversion)?;
    if &header[4..8] != b"ftyp" || f.metadata().map_err(|_| VideoError::Io)?.len() < 16 {
        return Err(VideoError::Conversion);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(VideoError::Cancelled);
    }
    drop(f);
    pending.publish(&input).map_err(output_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn temp(ext: &str) -> PathBuf {
        std::env::temp_dir().join(format!("bam-video-{}.{}", uuid::Uuid::new_v4(), ext))
    }
    #[test]
    fn explicit_native_conversion_of_own_silent_video_fixture() {
        let input = temp("mp4");
        let output = temp("m4v");
        fs::write(
            &input,
            include_bytes!("../tests/fixtures/bam-silent-video.mp4"),
        )
        .unwrap();
        let cancel = AtomicBool::new(false);
        let actual = convert_to_m4v(&input, &output, &cancel).unwrap();
        assert_eq!(actual, output.canonicalize().unwrap());
        let bytes = fs::read(&output).unwrap();
        assert_eq!(&bytes[4..8], b"ftyp");
        assert_eq!(
            convert_to_m4v(&input, &output, &cancel),
            Err(VideoError::Exists)
        );
        assert_eq!(fs::read(&output).unwrap(), bytes);
        assert_eq!(
            fs::read(&input).unwrap(),
            include_bytes!("../tests/fixtures/bam-silent-video.mp4")
        );
        fs::remove_file(input).unwrap();
        fs::remove_file(output).unwrap();
    }
    #[test]
    fn cancellation_does_not_publish_and_symlinks_are_not_supported() {
        let input = temp("mp4");
        let output = temp("m4v");
        let link = temp("mov");
        fs::write(
            &input,
            include_bytes!("../tests/fixtures/bam-silent-video.mp4"),
        )
        .unwrap();
        std::os::unix::fs::symlink(&input, &link).unwrap();
        assert!(!can_convert_video(&link));
        assert_eq!(
            convert_to_m4v(&input, &output, &AtomicBool::new(true)),
            Err(VideoError::Cancelled)
        );
        assert!(!output.exists());
        fs::remove_file(input).unwrap();
        fs::remove_file(link).unwrap();
    }
}
