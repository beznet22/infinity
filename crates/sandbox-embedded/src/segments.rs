//! Display segments: what a caller renders, rather than what a tool returns.
//!
//! `rap_protocol::DisplaySegment` is the fork's own vocabulary — `Text`, `Diff`
//! and `Image` — so this module produces those types rather than a parallel
//! shape. A file mutation that arrived as flat text would render as flat text;
//! that is the defect the EdApex audit catalogues as `L26`.

use rap_protocol::{DiffContent, DisplaySegment, ImageContent};
use sandbox_core::error::SandboxError;

/// Produce a `Diff` segment for a file that changed.
///
/// `patch` is a unified diff; an unchanged file yields `None` rather than an
/// empty diff, so a caller does not render a no-op.
pub fn diff(path: &str, before: &str, after: &str) -> Option<DisplaySegment> {
    if before == after {
        return None;
    }
    let diff = similar::TextDiff::from_lines(before, after);
    let patch = diff
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{path}"), &format!("b/{path}"))
        .to_string();
    Some(DisplaySegment::Diff(DiffContent {
        path: path.to_owned(),
        patch,
    }))
}

/// The image types the sandbox can return as an `Image` segment.
///
/// Detection is by magic bytes, never by extension: a `.txt` holding a PNG is a
/// PNG, and an image named `.dat` still renders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageKind {
    Png,
    Jpeg,
    Gif,
    WebP,
}

impl ImageKind {
    /// Identify an image from its leading bytes.
    pub fn detect(bytes: &[u8]) -> Option<Self> {
        const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        if bytes.starts_with(PNG) {
            return Some(Self::Png);
        }
        if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            return Some(Self::Jpeg);
        }
        if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            return Some(Self::Gif);
        }
        if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
            return Some(Self::WebP);
        }
        None
    }

    /// The MIME type an `Image` segment carries.
    pub fn media_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::WebP => "image/webp",
        }
    }
}

/// Build the segments for a file read: an `Image` when the bytes are an image,
/// else one `Text` segment.
///
/// Base64 is implemented here rather than pulled in: one dependency for
/// twenty lines would be the wrong trade in a crate measured against a byte
/// budget.
pub fn read_segments(_path: &str, bytes: &[u8]) -> Vec<DisplaySegment> {
    if let Some(kind) = ImageKind::detect(bytes) {
        return vec![DisplaySegment::Image(ImageContent {
            data: base64(bytes),
            media_type: kind.media_type().to_owned(),
        })];
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return vec![DisplaySegment::Text(text.to_owned())];
    }
    vec![DisplaySegment::Text(format!(
        "<{} bytes of binary data>",
        bytes.len()
    ))]
}

/// Standard base64 with padding, per RFC 4648.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(triple >> 18) as usize & 0x3f] as char);
        out.push(ALPHABET[(triple >> 12) as usize & 0x3f] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(triple >> 6) as usize & 0x3f] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[triple as usize & 0x3f] as char
        } else {
            '='
        });
    }
    out
}

/// Read a file and describe it as the caller should render it.
pub fn render_file(
    fs: &dyn crate::fs::SandboxFs,
    path: &crate::fs::SandboxPath,
) -> Result<Vec<DisplaySegment>, SandboxError> {
    let bytes = fs.read(path)?;
    Ok(read_segments(&path.as_virtual(), &bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_file_produces_a_diff_with_a_patch() {
        let segment = diff("notes.md", "one\ntwo\n", "one\nTWO\n").expect("a diff");
        match segment {
            DisplaySegment::Diff(content) => {
                assert_eq!(content.path, "notes.md");
                assert!(content.patch.contains("-two"), "{}", content.patch);
                assert!(content.patch.contains("+TWO"), "{}", content.patch);
            }
            other => panic!("expected Diff, got {other:?}"),
        }
    }

    #[test]
    fn an_unchanged_file_produces_no_segment() {
        assert!(diff("a.md", "same\n", "same\n").is_none());
    }

    #[test]
    fn an_image_is_detected_by_magic_bytes_not_extension() {
        let png = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0];
        let segments = read_segments("misleading.txt", &png);
        assert_eq!(segments.len(), 1);
        assert!(
            matches!(segments[0], DisplaySegment::Image(_)),
            "{segments:?}"
        );
    }

    #[test]
    fn text_reads_as_text() {
        let segments = read_segments("a.md", b"# heading\n");
        match &segments[0] {
            DisplaySegment::Text(text) => assert_eq!(text, "# heading\n"),
            other => panic!("expected Text, got {other:?}"),
        }
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn invalid_utf8_is_a_binary_summary_not_replacement_text() {
        let segments = read_segments("data.bin", &[0xff, 0xfe, 0x00, 0x01]);
        assert_eq!(segments.len(), 1);
        match &segments[0] {
            DisplaySegment::Text(text) => {
                assert_eq!(text, "<4 bytes of binary data>");
                assert!(!text.contains('\u{fffd}'));
            }
            other => panic!("expected binary text summary, got {other:?}"),
        }
        let empty = read_segments("empty", &[]);
        assert!(matches!(&empty[0], DisplaySegment::Text(text) if text.is_empty()));
    }

    #[test]
    fn every_image_kind_is_recognised() {
        let webp = b"RIFF\0\0\0\0WEBPVP8 ";
        assert_eq!(ImageKind::detect(webp), Some(ImageKind::WebP));
        assert_eq!(
            ImageKind::detect(&[0xff, 0xd8, 0xff, 0]),
            Some(ImageKind::Jpeg)
        );
        assert_eq!(ImageKind::detect(b"GIF89a"), Some(ImageKind::Gif));
        assert_eq!(ImageKind::detect(b"not an image"), None);
    }
}
