use rune::{Color, El, Shape, canvas_with};
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Kind {
    Archive,
    Disk,
    Document,
    Pdf,
    Image,
    Video,
    Audio,
    Code,
    Other,
}
impl Kind {
    pub fn from_extension(ext: &str) -> Self {
        match ext.to_ascii_lowercase().as_str() {
            "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz" | "zst" => Self::Archive,
            "dmg" | "iso" | "img" | "pkg" => Self::Disk,
            "pdf" => Self::Pdf,
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "svg" | "tiff" => Self::Image,
            "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v" => Self::Video,
            "mp3" | "wav" | "flac" | "aac" | "ogg" | "m4a" | "opus" => Self::Audio,
            "rs" | "js" | "ts" | "py" | "go" | "php" | "json" | "xml" | "html" | "css" | "sh"
            | "c" | "h" | "swift" => Self::Code,
            "doc" | "docx" | "txt" | "md" | "rtf" | "xls" | "xlsx" | "csv" | "ppt" | "pptx"
            | "odt" => Self::Document,
            _ => Self::Other,
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::Archive => "Archives",
            Self::Disk => "Disk images",
            Self::Document => "Documents",
            Self::Pdf => "PDFs",
            Self::Image => "Images",
            Self::Video => "Videos",
            Self::Audio => "Audio",
            Self::Code => "Code",
            Self::Other => "Other files",
        }
    }
    fn tone(self) -> u32 {
        match self {
            Self::Archive => 0xa57400,
            Self::Disk => 0x514b3c,
            Self::Pdf => 0xb12e2b,
            Self::Image => 0x2b6c69,
            Self::Video => 0x73518c,
            Self::Audio => 0x497738,
            Self::Code => 0x32638d,
            Self::Document => 0x485a8c,
            Self::Other => 0x171511,
        }
    }
}
pub fn icon(ext: &str, size: f32) -> El {
    let kind = Kind::from_extension(ext);
    let label = format!("{} file", ext.to_uppercase());
    let dark = crate::ui::palette_dark();
    canvas_with(move |sz, _| {
        let w = sz[0];
        let h = sz[1];
        let p = |x: f32, y: f32| [x * w, y * h];
        let ink = Color::srgb(if dark { 0xf6eddb } else { 0x171511 });
        let tone = if dark {
            Color::srgb(match kind {
                Kind::Archive => 0xf0c373,
                Kind::Disk => 0xc7bba6,
                Kind::Pdf => 0xf48b86,
                Kind::Image => 0x8fcdc5,
                Kind::Video => 0xd1a9ef,
                Kind::Audio => 0x96cfa1,
                Kind::Code => 0x91bbef,
                Kind::Document => 0xa6b9ed,
                Kind::Other => 0xf6eddb,
            })
        } else {
            Color::srgb(kind.tone())
        };
        let mut s = Shape::new()
            .stroke(
                vec![
                    p(0.16, 0.08),
                    p(0.59, 0.08),
                    p(0.84, 0.30),
                    p(0.84, 0.88),
                    p(0.16, 0.88),
                    p(0.16, 0.08),
                ],
                2.2,
                ink,
            )
            .stroke(vec![p(0.59, 0.08), p(0.59, 0.30), p(0.84, 0.30)], 1.8, ink);
        let line = |shape: Shape, coords: Vec<(f32, f32)>| {
            shape.stroke(
                coords.into_iter().map(|(x, y)| p(x, y)).collect::<Vec<_>>(),
                2.,
                tone,
            )
        };
        let circle = |shape: Shape, x: f32, y: f32, r: f32| {
            shape.stroke(
                (0..24)
                    .map(|i| {
                        let a = i as f32 * std::f32::consts::TAU / 23.;
                        p(x + r * a.cos(), y + r * a.sin())
                    })
                    .collect::<Vec<_>>(),
                1.8,
                tone,
            )
        };
        match kind {
            Kind::Archive => {
                for i in 0..5 {
                    let x = if i % 2 == 0 { 0.43 } else { 0.49 };
                    let y = 0.28 + i as f32 * 0.087;
                    s = line(s, vec![(x, y), (x + 0.1, y)]);
                }
                s = line(s, vec![(0.46, 0.74), (0.54, 0.74)]);
            }
            Kind::Disk => {
                s = circle(s, 0.5, 0.59, 0.19);
                s = circle(s, 0.5, 0.59, 0.05);
            }
            Kind::Pdf => {
                s = line(
                    s,
                    vec![
                        (0.32, 0.74),
                        (0.50, 0.39),
                        (0.63, 0.72),
                        (0.34, 0.62),
                        (0.69, 0.55),
                    ],
                );
            }
            Kind::Image => {
                s = line(
                    s,
                    vec![
                        (0.28, 0.39),
                        (0.72, 0.39),
                        (0.72, 0.76),
                        (0.28, 0.76),
                        (0.28, 0.39),
                    ],
                );
                s = line(
                    s,
                    vec![
                        (0.30, 0.69),
                        (0.43, 0.51),
                        (0.56, 0.65),
                        (0.62, 0.55),
                        (0.70, 0.62),
                    ],
                );
                s = circle(s, 0.60, 0.46, 0.035);
            }
            Kind::Video => {
                s = line(
                    s,
                    vec![
                        (0.28, 0.40),
                        (0.72, 0.40),
                        (0.72, 0.76),
                        (0.28, 0.76),
                        (0.28, 0.40),
                    ],
                );
                s = s.fill(vec![p(0.44, 0.49), p(0.44, 0.67), p(0.62, 0.58)], tone);
            }
            Kind::Audio => {
                s = line(
                    s,
                    vec![(0.45, 0.68), (0.45, 0.43), (0.64, 0.37), (0.64, 0.60)],
                );
                s = circle(s, 0.39, 0.69, 0.075);
                s = circle(s, 0.58, 0.62, 0.075);
            }
            Kind::Code => {
                s = line(s, vec![(0.39, 0.45), (0.27, 0.57), (0.39, 0.69)]);
                s = line(s, vec![(0.61, 0.45), (0.73, 0.57), (0.61, 0.69)]);
                s = line(s, vec![(0.55, 0.42), (0.45, 0.73)]);
            }
            Kind::Document => {
                for y in [0.42, 0.54, 0.66, 0.75] {
                    s = line(s, vec![(0.30, y), (if y == 0.75 { 0.54 } else { 0.70 }, y)]);
                }
            }
            Kind::Other => {
                s = line(s, vec![(0.32, 0.56), (0.68, 0.56)]);
                s = line(s, vec![(0.5, 0.38), (0.5, 0.74)]);
            }
        }
        s
    })
    .size(size, size)
    .label(label)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extension_categories() {
        assert_eq!(Kind::from_extension("JPG"), Kind::Image);
        assert_eq!(Kind::from_extension("mp4"), Kind::Video);
        assert_eq!(Kind::from_extension("flac"), Kind::Audio);
        assert_eq!(Kind::from_extension("dmg"), Kind::Disk);
        assert_ne!(Kind::from_extension("pdf"), Kind::from_extension("docx"));
        assert_eq!(Kind::from_extension("rs"), Kind::Code);
    }
}
