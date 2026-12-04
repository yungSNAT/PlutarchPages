//! U+FFFD, which the interface shows for bytes that are not text, drawn by a face already
//! installed on this machine. No bundled face has it in the proportional families, and craft's
//! on-demand fonts choose a face by script, which U+FFFD has none of. Read at runtime, never
//! embedded or shipped (AGENTS.md §1.4); `PDFCRAFT_SYSTEM_FONTS=0` turns it off.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use craft::ui::fonts::{FontCandidates as _, SystemCandidates};
use egui::FontData;
use egui::epaint::text::{FallbackRequest, FontInsert, FontPriority, InsertFontFamily};

const REPLACEMENT: char = '\u{FFFD}';
/// Larger files are not read: a font path is still untrusted input.
const MAX_BYTES: u64 = 32 << 20;

/// The provider [`crate::fonts::ui_fonts`] installs: a face only for a cluster that starts with
/// U+FFFD, nothing otherwise.
pub fn provider(request: &FallbackRequest<'_>) -> Option<FontInsert> {
    if !request.cluster.starts_with(REPLACEMENT) {
        return None;
    }
    let data = face()?;
    let family = InsertFontFamily { family: request.family.clone(), priority: FontPriority::Lowest };
    Some(FontInsert::new("system-replacement-fallback", (*data).clone(), vec![family]))
}

fn face() -> Option<Arc<FontData>> {
    static CACHE: OnceLock<Option<Arc<FontData>>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            if std::env::var_os("PDFCRAFT_SYSTEM_FONTS").is_some_and(|v| v == "0") {
                return None;
            }
            candidates().iter().find_map(|path| read(path))
        })
        .clone()
}

fn read(path: &std::path::Path) -> Option<Arc<FontData>> {
    if std::fs::metadata(path).ok()?.len() > MAX_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let index = SystemCandidates.covers(&bytes, REPLACEMENT)?;
    let mut data = FontData::from_owned(bytes);
    data.index = index;
    Some(Arc::new(data))
}

fn candidates() -> Vec<PathBuf> {
    if cfg!(windows) {
        let dir = std::env::var_os("WINDIR").or_else(|| std::env::var_os("SystemRoot")).map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        ["segoeui.ttf", "arial.ttf", "tahoma.ttf"].iter().map(|f| dir.join("Fonts").join(f)).collect()
    } else if cfg!(target_os = "macos") {
        ["/Library/Fonts/Arial Unicode.ttf", "/System/Library/Fonts/Supplemental/Arial.ttf"].iter().map(PathBuf::from).collect()
    } else {
        let files = [
            "truetype/dejavu/DejaVuSans.ttf",
            "TTF/DejaVuSans.ttf",
            "dejavu/DejaVuSans.ttf",
            "dejavu-sans-fonts/DejaVuSans.ttf",
            "truetype/noto/NotoSans-Regular.ttf",
            "noto/NotoSans-Regular.ttf",
            "google-noto/NotoSans-Regular.ttf",
        ];
        ["/usr/share/fonts", "/usr/local/share/fonts"].iter().flat_map(|dir| files.iter().map(move |f| PathBuf::from(dir).join(f))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_are_absolute_font_files() {
        let list = candidates();
        assert!(!list.is_empty());
        assert!(list.iter().all(|p| p.is_absolute() || cfg!(windows)), "{list:?}");
        assert!(list.iter().all(|p| p.extension().is_some_and(|e| e == "ttf")), "{list:?}");
    }

    #[test]
    fn only_the_replacement_character_is_answered() {
        let family = egui::FontFamily::Proportional;
        assert!(provider(&FallbackRequest { cluster: "a", family: &family }).is_none());
    }
}
