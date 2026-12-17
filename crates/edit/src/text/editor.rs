use super::blocks::{BlockStyle, TextBlock};
use super::fallback::MAX_TYPE3_GLYPHS;
use super::lines::{page_dict, text_lines};
use super::rewrite::rewrite_block_from;
use super::{DecodeBudget, Dict, Document, EditError, Object, TextLine, TextSession};

/// An embedded source font or an approved bundled document-font choice.
/// Source bytes stay in memory and are never installed or copied into another document.
#[derive(Clone, Debug)]
pub struct TextEditorFont {
    pub resource: String,
    pub face: String,
    pub bytes: Vec<u8>,
    /// A selectable replacement, rather than a source/matching preview face. Merely listing
    /// this choice must not reload an open editor's font atlas.
    pub choice_only: bool,
}

/// Reserved document-font choice for explicitly replacing text with the bundled Thai face.
/// This is a selector, never a font resource written into a PDF.
const BUILTIN_THAI_FONT: &str = "builtin:thai";

pub(super) fn builtin_thai_choice(fonts: &Dict) -> String {
    let mut choice = BUILTIN_THAI_FONT.to_owned();
    while fonts.contains(choice.as_bytes()) {
        choice.push('_');
    }
    choice
}

pub fn text_editor_fonts(doc: &Document, page: usize) -> Result<Vec<TextEditorFont>, EditError> {
    let p = page_dict(doc, page)?;
    let resources = p.dict.get(b"Resources").and_then(|o| doc.dict(o)).unwrap_or_default();
    let fonts = resources.get(b"Font").and_then(|o| doc.dict(o)).unwrap_or_default();
    let mut budget = 32_usize << 20;
    // Every program decoded counts, usable or not, so aliases of one program can't repeat the work.
    let mut decode = DecodeBudget::new(2 * budget, 0);
    let mut result = Vec::new();
    for (name, font) in fonts.iter().take(128) {
        let Some(font) = doc.dict(font) else { continue };
        let Some(bytes) = pdfcraft_fonts::pdf::embedded_sfnt_within(doc, &font, &mut decode) else { continue };
        if bytes.len() > budget {
            continue;
        }
        budget -= bytes.len();
        result.push(TextEditorFont {
            resource: String::from_utf8_lossy(name).into_owned(),
            face: pdfcraft_fonts::pdf::base_font_name(doc, &font).rsplit('+').next().unwrap_or_default().to_owned(),
            bytes,
            choice_only: false,
        });
    }
    // The approved full face follows all source subsets in the editor's font stack. It can
    // display newly inserted glyphs before Apply without changing the source text's face.
    let source_faces: Vec<_> = result.iter().map(|p| p.face.clone()).collect();
    for face in source_faces {
        for full in pdfcraft_fonts::embedding::matching_faces(&face) {
            if full.bytes.len() > budget || result.iter().any(|p| p.resource == format!("PCApproved{}", full.name())) {
                continue;
            }
            budget -= full.bytes.len();
            result.push(TextEditorFont {
                resource: format!("PCApproved{}", full.name()),
                face: face.clone(),
                bytes: full.bytes.to_vec(),
                choice_only: false,
            });
        }
    }
    // A missing source family must not make the bundled Thai replacement undiscoverable.
    // Offering it does not change the source; callers explicitly select this choice to replace it.
    if let Some(thai) = pdfcraft_fonts::document_thai_font()
        && thai.bytes.len() <= budget
    {
        result.push(TextEditorFont {
            resource: builtin_thai_choice(&fonts),
            face: thai.family.into(),
            bytes: thai.bytes.to_vec(),
            choice_only: true,
        });
    }
    Ok(result)
}

/// Load an explicit full face into this page's resources. Nothing on the page is replaced;
/// the new resource can complete matching source subsets or be chosen in a text style.
pub fn register_text_font(doc: &mut Document, page: usize, bytes: &[u8]) -> Result<String, EditError> {
    pdfcraft_fonts::embedding::validate_document_input(bytes).map_err(EditError::Invalid)?;
    let (_, postscript) = pdfcraft_fonts::embedding::names(bytes).map_err(EditError::Invalid)?;
    let p = page_dict(doc, page)?;
    let mut resources = p.dict.get(b"Resources").and_then(|o| doc.dict(o)).unwrap_or_default();
    let mut fonts = resources.get(b"Font").and_then(|o| doc.dict(o)).unwrap_or_default();
    let name = pdfcraft_fonts::embedding::embed(doc, &mut fonts, bytes, &postscript).map_err(EditError::Invalid)?;
    resources.set(b"Font".to_vec(), Object::Dict(fonts));
    doc.update_dict(p.obj, |d| d.set(b"Resources".to_vec(), Object::Dict(resources)))?;
    Ok(name)
}

/// Read-only draft bounds, measured with the same PDF rewrite used by Apply/Save.
#[derive(Clone, Debug, PartialEq)]
pub struct TextEditLayout {
    pub source_rect: [f64; 4],
    pub draft_rect: Option<[f64; 4]>,
    pub overflow: bool,
}

pub fn text_edit_layout(doc: &Document, page: usize, block: usize, text: &str, style: &BlockStyle) -> Result<TextEditLayout, EditError> {
    TextSession::open(doc, page, block)?.layout(text, style)
}

/// A draft of paragraph `source` (number `block` among the page's `lines`) laid out by the rewrite
/// Apply runs, on a copy of `doc`.
pub(crate) fn layout_draft(
    doc: &Document,
    page: usize,
    lines: &[TextLine],
    source: &TextBlock,
    block: usize,
    text: &str,
    style: &BlockStyle,
) -> Result<TextEditLayout, EditError> {
    if text == source.editor_text && *style == BlockStyle::default() {
        return Ok(TextEditLayout { source_rect: source.rect, draft_rect: Some(source.rect), overflow: false });
    }
    // Subtract the untouched runs by value, rather than by operator offsets: a rewrite may
    // split BT/ET or add font resources. A multiset also handles coincident repeated text.
    let key =
        |line: &TextLine| (line.text.clone(), line.font.clone(), line.rect.map(f64::to_bits), line.size.to_bits(), line.color.map(f64::to_bits));
    let mut untouched = std::collections::BTreeMap::new();
    for (index, line) in lines.iter().enumerate() {
        if !source.lines.contains(&index) {
            *untouched.entry(key(line)).or_insert(0_usize) += 1;
        }
    }
    let mut draft = doc.clone();
    rewrite_block_from(&mut draft, page, lines.to_vec(), block, Some(text), style, MAX_TYPE3_GLYPHS)?;
    let mut rect: Option<[f64; 4]> = None;
    for line in text_lines(&draft, page)? {
        if let Some(count) = untouched.get_mut(&key(&line))
            && *count > 0
        {
            *count -= 1;
            continue;
        }
        // Spaces typed after a row's last word are drawn but show nothing, so an upright row is
        // measured to the end of its last word: they don't make a draft overflow (#4199).
        let mut r = line.rect;
        if line.upright() && !line.ink.is_empty() {
            if crate::bidi::rtl_base(&line.text) {
                r[0] = r[0].max(line.ink.iter().map(|i| i[0]).fold(f64::INFINITY, f64::min));
            } else {
                r[2] = r[2].min(line.ink.iter().map(|i| i[2]).fold(f64::NEG_INFINITY, f64::max));
            }
        }
        rect = Some(rect.map_or(r, |a| [a[0].min(r[0]), a[1].min(r[1]), a[2].max(r[2]), a[3].max(r[3])]));
    }
    let overflow = rect
        .is_some_and(|r| r[0] < source.rect[0] - 0.5 || r[1] < source.rect[1] - 0.5 || r[2] > source.rect[2] + 0.5 || r[3] > source.rect[3] + 0.5);
    Ok(TextEditLayout { source_rect: source.rect, draft_rect: rect, overflow })
}

#[cfg(test)]
mod cov_tests {
    use pdfcraft_cos::Stream;

    use super::{BUILTIN_THAI_FONT, BlockStyle, Dict, Document, Object, builtin_thai_choice, text_edit_layout, text_editor_fonts};

    fn page_with(content: &[u8], fonts: Dict) -> Document {
        let mut doc = Document::new_empty();
        let s = doc.add(Object::Stream(Stream::from_raw(Dict::new(), content.to_vec())));
        let res = Dict::from_iter([(b"Font".to_vec(), Object::Dict(fonts))]);
        let p = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Page")),
            (b"MediaBox".to_vec(), Object::Array([0, 0, 200, 200].into_iter().map(Object::Int).collect())),
            (b"Resources".to_vec(), Object::Dict(res)),
            (b"Contents".to_vec(), Object::Ref(s)),
        ])));
        let pages = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Pages")),
            (b"Kids".to_vec(), Object::Array(vec![Object::Ref(p)])),
            (b"Count".to_vec(), Object::Int(1)),
        ])));
        doc.update_dict(p, |d| d.set(b"Parent".to_vec(), Object::Ref(pages))).expect("parent");
        let cat = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Catalog")), (b"Pages".to_vec(), Object::Ref(pages))])));
        doc.trailer_mut().set(b"Root".to_vec(), Object::Ref(cat));
        doc
    }

    fn embedded_font(doc: &mut Document, base_font: &str, bytes: &[u8]) -> Object {
        let ff = doc.add(Object::Stream(Stream::flate(Dict::new(), bytes)));
        let desc =
            doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("FontDescriptor")), (b"FontFile2".to_vec(), Object::Ref(ff))])));
        let font = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Font")),
            (b"Subtype".to_vec(), Object::name("TrueType")),
            (b"BaseFont".to_vec(), Object::name(base_font)),
            (b"FontDescriptor".to_vec(), Object::Ref(desc)),
        ])));
        Object::Ref(font)
    }

    #[test]
    fn builtin_thai_choice_disambiguates_existing_name() {
        let mut fonts = Dict::new();
        fonts.set(BUILTIN_THAI_FONT.as_bytes().to_vec(), Object::Null);
        assert_eq!(builtin_thai_choice(&fonts), format!("{BUILTIN_THAI_FONT}_"));
    }

    #[test]
    fn text_editor_fonts_enforces_budget_and_deduplicates_matching_faces() {
        // Duplicate matching source faces add each approved full face once.
        let mut doc = page_with(b"", Dict::new());
        let f1 = embedded_font(&mut doc, "ABCDEF+NotoSansThai", pdfcraft_fonts::INTER_REGULAR);
        let f2 = embedded_font(&mut doc, "GHIJKL+NotoSansThai", pdfcraft_fonts::INTER_REGULAR);
        let fonts = Dict::from_iter([(b"F1".to_vec(), f1), (b"F2".to_vec(), f2)]);
        let p = pdfcraft_model::pages(&doc)[0].obj;
        doc.update_dict(p, |d| d.set(b"Resources".to_vec(), Object::Dict(Dict::from_iter([(b"Font".to_vec(), Object::Dict(fonts))])))).expect("res");
        let list = text_editor_fonts(&doc, 0).expect("editor fonts");
        let approved = list.iter().filter(|f| f.resource.starts_with("PCApproved")).count();
        assert_eq!(approved, pdfcraft_fonts::embedding::matching_faces("NotoSansThai").len());

        // Exhausting the 32 MiB budget skips oversized source fonts and omits the builtin Thai choice.
        let padded = |size: usize| {
            let mut buf = pdfcraft_fonts::INTER_REGULAR.to_vec();
            buf.resize(size, 0);
            buf
        };
        let mut doc_cap = page_with(b"", Dict::new());
        let b15 = padded(15 << 20);
        let b3 = padded(3 << 20);
        let b2 = padded(2 << 20);
        let cap_fonts = Dict::from_iter([
            (b"F1".to_vec(), embedded_font(&mut doc_cap, "CapOne", &b15)),
            (b"F2".to_vec(), embedded_font(&mut doc_cap, "CapTwo", &b15)),
            (b"F3".to_vec(), embedded_font(&mut doc_cap, "CapSkip", &b3)),
            (b"F4".to_vec(), embedded_font(&mut doc_cap, "CapExact", &b2)),
        ]);
        let p_cap = pdfcraft_model::pages(&doc_cap)[0].obj;
        doc_cap
            .update_dict(p_cap, |d| d.set(b"Resources".to_vec(), Object::Dict(Dict::from_iter([(b"Font".to_vec(), Object::Dict(cap_fonts))]))))
            .expect("cap res");
        let capped = text_editor_fonts(&doc_cap, 0).expect("capped fonts");
        assert_eq!(capped.len(), 3);
        assert!(capped.iter().all(|f| !f.choice_only && f.resource != "F3"));
    }

    #[test]
    fn layout_draft_trims_trailing_spaces_on_rtl_line() {
        let mut doc = page_with(b"BT /F1 12 Tf 100 100 Td (DCBA) Tj ET", Dict::new());
        let tu = doc.add(Object::Stream(Stream::from_raw(
            Dict::new(),
            b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap 1 begincodespacerange <00> <ff> endcodespacerange 5 beginbfchar <20> <0020> <41> <05e9> <42> <05dc> <43> <05d5> <44> <05dd> endbfchar endcmap end end".to_vec(),
        )));
        let heb = Dict::from_iter([
            (b"Type".to_vec(), Object::name("Font")),
            (b"Subtype".to_vec(), Object::name("Type1")),
            (b"BaseFont".to_vec(), Object::name("HebrewCustom")),
            (b"ToUnicode".to_vec(), Object::Ref(tu)),
        ]);
        let p = pdfcraft_model::pages(&doc)[0].obj;
        doc.update_dict(p, |d| {
            d.set(
                b"Resources".to_vec(),
                Object::Dict(Dict::from_iter([(b"Font".to_vec(), Object::Dict(Dict::from_iter([(b"F1".to_vec(), Object::Dict(heb))])))])),
            )
        })
        .expect("heb res");
        let layout = text_edit_layout(&doc, 0, 0, "\u{05E9}\u{05DC}\u{05D5}\u{05DD}   ", &BlockStyle::default()).expect("rtl layout");
        assert!(layout.draft_rect.is_some());
    }
}
