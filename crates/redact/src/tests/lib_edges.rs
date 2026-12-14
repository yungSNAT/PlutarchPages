//! Small edges of the crate root: overlay looks read from a damaged `/DA`, clearing marks
//! from a document that has none, and following chains of references.

use pdfcraft_cos::{Dict, Document, Object, PdfString};

use super::super::{RedactError, clear_marks, overlay_look, resolve_chain};

#[test]
fn colour_operators_without_numbers_keep_the_default_colour() {
    let doc = Document::new_empty();
    let default = pdfcraft_annot::OverlayLook::default().color;
    for da in ["x 0 0 rg /Helv 12 Tf", "0 y 0 rg", "0 0 z rg", "grey g"] {
        let d = Dict::from_iter([(b"DA".to_vec(), Object::String(PdfString::literal(da.as_bytes().to_vec())))]);
        assert_eq!(overlay_look(&doc, &d).color, default, "{da}");
    }
    let d = Dict::from_iter([(b"DA".to_vec(), Object::String(PdfString::literal(b"0.5 g".to_vec())))]);
    assert_eq!(overlay_look(&doc, &d).color, [0.5; 3]);
}

#[test]
fn clearing_marks_from_a_document_without_any_is_refused() {
    let mut doc = Document::new_empty();
    assert!(matches!(clear_marks(&mut doc, None), Err(RedactError::NothingToApply)));
}

#[test]
fn chains_of_references_are_followed_and_cycles_end() {
    let mut doc = Document::new_empty();
    let end = doc.add(Object::Int(7));
    let middle = doc.add(Object::Ref(end));
    let start = doc.add(Object::Ref(middle));
    assert_eq!(*resolve_chain(&doc, &Object::Ref(start)), Object::Int(7));

    // A reference to itself ends after a bounded number of links, still a reference.
    let looped = doc.add(Object::Null);
    doc.set(looped, Object::Ref(looped));
    assert!(matches!(*resolve_chain(&doc, &Object::Ref(looped)), Object::Ref(_)));
    // A ring of references is no dictionary for the globals either.
    assert!(crate::globals::followed(&doc, &Object::Ref(looped)).as_dict().is_none());
}
