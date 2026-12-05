//! One installed interface fallback for U+FFFD and other missing glyphs that the same face
//! covers. Read at runtime, never embedded or shipped (AGENTS.md §1.4).
//! `PDFCRAFT_SYSTEM_FONTS=0` turns it off.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use craft::ui::fonts::{FontCandidates as _, SystemCandidates};
use egui::FontData;
use egui::epaint::text::{FallbackRequest, FontInsert, FontPriority, InsertFontFamily};
use skrifa::MetadataProvider as _;

const REPLACEMENT: char = '\u{FFFD}';
/// Larger files are not read: a font path is still untrusted input.
const MAX_BYTES: u64 = 32 << 20;

/// The last fallback for a character absent from the interface's configured families.
pub fn provider(request: &FallbackRequest<'_>) -> Option<FontInsert> {
    insert(request, face)
}

fn insert(request: &FallbackRequest<'_>, face: impl FnOnce() -> Option<Arc<FontData>>) -> Option<FontInsert> {
    let character = request.cluster.chars().next()?;
    let data = face()?;
    let font = skrifa::FontRef::from_index(data.font.as_ref().as_ref(), data.index).ok()?;
    font.charmap().map(character)?;
    let family = InsertFontFamily { family: request.family.clone(), priority: FontPriority::Lowest };
    Some(FontInsert::new("system-replacement-fallback", (*data).clone(), vec![family]))
}

fn face() -> Option<Arc<FontData>> {
    static CACHE: OnceLock<Option<Arc<FontData>>> = OnceLock::new();
    CACHE.get_or_init(|| load(std::env::var_os("PDFCRAFT_SYSTEM_FONTS").as_deref(), &candidates())).clone()
}

/// The first candidate that has U+FFFD, unless `PDFCRAFT_SYSTEM_FONTS` is `0`.
fn load(setting: Option<&std::ffi::OsStr>, paths: &[PathBuf]) -> Option<Arc<FontData>> {
    if setting.is_some_and(|v| v == "0") {
        return None;
    }
    paths.iter().find_map(|path| read(path))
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
        windows_candidates()
    } else if cfg!(target_os = "macos") {
        macos_candidates()
    } else {
        linux_candidates()
    }
}

fn windows_candidates() -> Vec<PathBuf> {
    let dir = std::env::var_os("WINDIR").or_else(|| std::env::var_os("SystemRoot")).map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    ["segoeui.ttf", "arial.ttf", "tahoma.ttf"].iter().map(|f| dir.join("Fonts").join(f)).collect()
}

fn macos_candidates() -> Vec<PathBuf> {
    ["/Library/Fonts/Arial Unicode.ttf", "/System/Library/Fonts/Supplemental/Arial.ttf"].iter().map(PathBuf::from).collect()
}

fn linux_candidates() -> Vec<PathBuf> {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A bundled face that has U+FFFD (the proportional ones do not).
    fn with_replacement() -> PathBuf {
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/fonts/JetBrainsMono-Regular.ttf"))
    }

    fn without_replacement() -> PathBuf {
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/fonts/Inter-Regular.ttf"))
    }

    #[test]
    fn candidates_are_absolute_font_files() {
        let list = candidates();
        assert!(!list.is_empty());
        assert!(list.iter().all(|p| p.is_absolute() || cfg!(windows)), "{list:?}");
        assert!(list.iter().all(|p| p.extension().is_some_and(|e| e == "ttf")), "{list:?}");
    }

    #[test]
    fn every_platform_names_font_files() {
        for list in [windows_candidates(), macos_candidates(), linux_candidates()] {
            assert!(!list.is_empty());
            assert!(list.iter().all(|p| p.extension().is_some_and(|e| e == "ttf")), "{list:?}");
        }
        assert!(windows_candidates().iter().any(|p| p.file_name().is_some_and(|n| n == "segoeui.ttf")));
        assert!(macos_candidates().iter().all(|p| p.is_absolute()));
    }

    #[test]
    fn the_same_face_can_supply_other_glyphs_and_declines_missing_ones() {
        let family = egui::FontFamily::Proportional;
        let face = read(&with_replacement()).unwrap();
        for (cluster, covered) in [("a", true), ("", false), ("\u{10FFFF}", false)] {
            assert_eq!(insert(&FallbackRequest { cluster, family: &family }, || Some(face.clone())).is_some(), covered);
        }
    }

    #[test]
    fn a_missing_glyph_uses_the_same_face_on_the_first_frame() {
        let mut defs = egui::FontDefinitions::empty();
        let inter = pdfcraft_fonts::INTER_REGULAR;
        assert!(SystemCandidates.covers(inter, 'ℂ').is_none());
        defs.font_data.insert("Inter".into(), Arc::new(FontData::from_static(inter)));
        for family in defs.families.values_mut() {
            family.push("Inter".into());
        }
        let fallback = read(&with_replacement()).unwrap();
        let ctx = egui::Context::default();
        ctx.set_fonts(defs);
        ctx.set_font_providers(vec![Arc::new(move |request: &FallbackRequest<'_>| {
            if request.cluster != "ℂ" {
                return None;
            }
            insert(request, || Some(fallback.clone()))
        })]);
        ctx.set_missing_glyph_policy(egui::epaint::text::MissingGlyphPolicy::Panic);
        ctx.run_ui(egui::RawInput::default(), |ui| {
            let text = ui.painter().layout_no_wrap("ℂ".to_owned(), egui::FontId::proportional(13.0), egui::Color32::WHITE);
            assert!(text.size().x > 0.0);
        })
        .textures_delta
        .clear();
    }

    #[test]
    fn the_first_lao_menu_frame_can_use_the_installed_fallback() {
        let family = egui::FontFamily::Proportional;
        let Some(face) = face() else { return };
        let font = skrifa::FontRef::from_index(face.font.as_ref().as_ref(), face.index).unwrap();
        if font.charmap().map('ໄ').is_none() {
            return;
        }
        let ctx = egui::Context::default();
        ctx.set_missing_glyph_policy(egui::epaint::text::MissingGlyphPolicy::Panic);
        crate::fonts::ui_fonts(crate::i18n::Lang::EN).install(&ctx);
        ctx.run_ui(egui::RawInput::default(), |ui| {
            let text = ui.painter().layout_no_wrap("ໄ".to_owned(), egui::FontId::new(13.0, family.clone()), egui::Color32::WHITE);
            assert!(text.size().x > 0.0);
        })
        .textures_delta
        .clear();
    }

    #[test]
    fn the_replacement_character_gets_the_face_found() {
        let family = egui::FontFamily::Proportional;
        let request = FallbackRequest { cluster: "\u{FFFD}", family: &family };
        let data = read(&with_replacement());
        assert!(data.is_some(), "the bundled monospace face covers U+FFFD");
        assert!(insert(&request, || data).is_some());
        assert!(insert(&request, || None).is_none(), "no installed face, no insert");
        // The real provider answers as the machine's own faces allow.
        assert_eq!(provider(&request).is_some(), face().is_some());
    }

    #[test]
    fn a_face_must_be_small_present_and_have_the_character() {
        assert!(read(&without_replacement()).is_none(), "a face without U+FFFD is no use");
        assert!(read(&PathBuf::from("/no/such/font.ttf")).is_none());
        let dir = std::env::temp_dir().join(format!("replacement-face-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let big = dir.join("big.ttf");
        std::fs::File::create(&big).unwrap().set_len(MAX_BYTES + 1).unwrap();
        assert!(read(&big).is_none(), "larger than the limit is not read");
        let junk = dir.join("junk.ttf");
        std::fs::write(&junk, b"not a font").unwrap();
        assert!(read(&junk).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_first_usable_candidate_wins_and_zero_turns_it_off() {
        let paths = [PathBuf::from("/no/such/font.ttf"), without_replacement(), with_replacement()];
        assert!(load(None, &paths).is_some());
        assert!(load(Some("1".as_ref()), &paths).is_some());
        assert!(load(Some("0".as_ref()), &paths).is_none());
        assert!(load(None, &paths[..2]).is_none());
    }
}
