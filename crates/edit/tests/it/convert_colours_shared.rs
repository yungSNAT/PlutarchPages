//! Convert colours on some pages leaves the others as they were: a form or picture they share
//! is converted as a copy for the pages being converted, and the resource dictionary they
//! share is not changed.

use pdfcraft_cos::{Document, ObjRef, Object, Stream};
use pdfcraft_edit::{ColourTarget, ConvertColours, convert_colours};
use std::sync::Arc;

/// A document of `objs` (object k is `k + 1 0 obj`; object 1 is the catalog). A `{stream:...}`
/// entry is written as a stream holding the text after the colon, with its `/Length`.
fn pdf(objs: &[&str]) -> Document {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offs = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offs.push(out.len());
        let body = match o.split_once(">>stream:") {
            Some((dict, data)) => format!("{dict} /Length {} >>\nstream\n{data}\nendstream", data.len()),
            None => (*o).to_string(),
        };
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let x = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offs {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n", objs.len() + 1).as_bytes());
    Document::open(Arc::new(out)).unwrap()
}

fn flat(b: &[u8]) -> String {
    String::from_utf8_lossy(b).split_whitespace().collect::<Vec<_>>().join(" ")
}

fn stream_text(doc: &Document, r: ObjRef) -> String {
    match &*doc.get(r) {
        Object::Stream(s) => flat(&s.decoded().unwrap()),
        _ => panic!("not a stream"),
    }
}

fn no_images(_: &Document, _: &Stream, _: ColourTarget) -> Option<Stream> {
    None
}

/// Two pages sharing one resource dictionary (inherited from the page tree) whose form draws
/// red, and a form inside it that draws blue.
fn two_pages() -> Document {
    pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 600 800] /Resources 5 0 R >>",
        "<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>",
        "<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>",
        "<< /XObject << /Fm1 7 0 R >> >>",
        "<< >>stream:/Fm1 Do",
        "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /Fm2 8 0 R >> >> >>stream:1 0 0 rg 0 0 10 10 re f /Fm2 Do",
        "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] >>stream:0 0 1 rg 0 0 5 5 re f",
    ])
}

fn form_of(doc: &Document, page: usize, name: &[u8]) -> ObjRef {
    let p = pdfcraft_model::pages(doc).swap_remove(page);
    let res = doc.resolve(p.dict.get(b"Resources").unwrap());
    let xo = doc.resolve(res.as_dict().unwrap().get(b"XObject").unwrap());
    xo.as_dict().unwrap().get(name).and_then(Object::as_ref).unwrap()
}

fn inner_form(doc: &Document, outer: ObjRef) -> ObjRef {
    match &*doc.get(outer) {
        Object::Stream(s) => {
            let res = doc.resolve(s.dict.get(b"Resources").unwrap());
            let xo = doc.resolve(res.as_dict().unwrap().get(b"XObject").unwrap());
            xo.as_dict().unwrap().get(b"Fm2").and_then(Object::as_ref).unwrap()
        }
        _ => panic!("not a stream"),
    }
}

#[test]
fn a_shared_form_is_converted_as_a_copy() {
    let mut doc = two_pages();
    let done = convert_colours(&mut doc, &[0], &ConvertColours::default(), &mut no_images).unwrap();
    assert_eq!(done.colours, 2);
    // The other page still draws the original forms, in their colours.
    let kept = form_of(&doc, 1, b"Fm1");
    assert!(stream_text(&doc, kept).contains("1 0 0 rg 0 0 10 10 re f"), "{}", stream_text(&doc, kept));
    assert!(stream_text(&doc, inner_form(&doc, kept)).contains("0 0 1 rg 0 0 5 5 re f"));
    // The converted page draws copies, the inner one too.
    let copy = form_of(&doc, 0, b"Fm1");
    assert_ne!(copy, kept);
    assert!(stream_text(&doc, copy).contains("0.299 g 0 0 10 10 re f"), "{}", stream_text(&doc, copy));
    assert!(stream_text(&doc, inner_form(&doc, copy)).contains("0.114 g 0 0 5 5 re f"));
}

#[test]
fn converting_every_page_changes_the_forms_in_place() {
    let mut doc = two_pages();
    let before = form_of(&doc, 0, b"Fm1");
    convert_colours(&mut doc, &[0, 1], &ConvertColours::default(), &mut no_images).unwrap();
    assert_eq!(form_of(&doc, 0, b"Fm1"), before);
    assert_eq!(form_of(&doc, 1, b"Fm1"), before);
    assert!(stream_text(&doc, before).contains("0.299 g 0 0 10 10 re f"));
}

/// One page of `content` with `res` as its resources, followed by `more` objects from 5 up.
fn page_of(res: &str, content: &str, more: &[&str]) -> Document {
    let page = format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources {res} >>");
    let content = format!("<< >>stream:{content}");
    let mut objs = vec!["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [3 0 R] /Count 1 >>", page.as_str(), content.as_str()];
    objs.extend_from_slice(more);
    pdf(&objs)
}

fn page_paint(doc: &Document) -> String {
    let page = pdfcraft_model::pages(doc).swap_remove(0);
    stream_text(doc, page.dict.get(b"Contents").and_then(Object::as_ref).unwrap())
}

#[test]
fn calibrated_and_indexed_swatches_convert_to_device_gray() {
    let white = "[0.9505 1 1.089]";
    let lab = format!("[/Lab << /WhitePoint {white} /Range [-128 127 -128 127] >>]");
    let res = format!(
        "<< /ColorSpace << /CG [/CalGray << /WhitePoint {white} >>]
           /CR [/CalRGB << /WhitePoint {white} /Matrix [0.4124 0.2126 0.0193 0.3576 0.7152 0.1192 0.1805 0.0722 0.9505] >>]
           /L {lab} /IL [/Indexed {lab} 1 5 0 R] /IG [/Indexed /DeviceGray 1 <00CC>]
           /IK [/Indexed /DeviceCMYK 1 <000000FF00FFFF00>] >> >>"
    );
    // Index 1 encodes L*=60, a*=0, b*=0. It must paint the same neutral grey as the direct Lab swatch.
    let lookup = "<< /Filter /ASCIIHexDecode >>stream:008080998080>";
    for (swatch, gray) in [
        ("/CG cs 1 sc", "1"),
        ("/CR cs 0 1 0 sc", "0.587"),
        ("/L cs 60 0 0 sc", "0.567"),
        ("/IL cs 1 sc", "0.567"),
        ("/IG cs 1 sc", "0.8"),
        ("/IK cs 1 sc", "0.299"),
    ] {
        let mut doc = page_of(&res, &format!("{swatch} 0 0 10 10 re f"), &[lookup]);
        assert_eq!(convert_colours(&mut doc, &[0], &ConvertColours::default(), &mut no_images).unwrap().colours, 2, "{swatch}");
        let paint = page_paint(&doc);
        let tokens: Vec<_> = paint.split_whitespace().collect();
        assert!(tokens.ends_with(&[gray, "g", "0", "0", "10", "10", "re", "f"]), "{swatch}: {paint}");
    }
}

#[test]
fn cmyk_profiles_use_the_alternate_or_component_count() {
    use std::fmt::Write;
    let mut hex = String::new();
    for byte in include_bytes!("../../../../vendor/hayro-interpret/assets/CGATS001Compat-v2-micro.icc") {
        write!(hex, "{byte:02x}").unwrap();
    }
    // A four-ink alternate with a paper-white origin and black at the other grid corners.
    let tint = "<< /FunctionType 0 /Domain [0 1 0 1 0 1 0 1] /Range [0 1] /Size [2 2 2 2] /BitsPerSample 8 /Filter /ASCIIHexDecode >>stream:FF000000000000000000000000000000>";
    for (alternate, gray) in [("/Alternate [/DeviceN [/Cyan /Magenta /Yellow /Black] /DeviceGray 6 0 R]", "0"), ("", "0.299")] {
        let profile = format!("<< /N 4 {alternate} /Filter /ASCIIHexDecode >>stream:{hex}>");
        let mut doc = page_of("<< /ColorSpace << /Ink [/ICCBased 5 0 R] >> >>", "/Ink CS 0 1 1 0 SC 0 0 m 10 10 l S", &[&profile, tint]);
        convert_colours(&mut doc, &[0], &ConvertColours::default(), &mut no_images).unwrap();
        let paint = page_paint(&doc);
        let tokens: Vec<_> = paint.split_whitespace().collect();
        assert!(tokens.ends_with(&[gray, "G", "0", "0", "m", "10", "10", "l", "S"]), "{alternate}: {paint}");
    }
}

#[test]
fn device_operands_and_spot_tints_convert_whilst_tiling_paint_survives() {
    let res = "<< /ColorSpace << /Inks [/DeviceN [/InkA /InkB] /DeviceGray 5 0 R] /Tile [/Pattern /DeviceRGB] >>
                  /Pattern << /Dots 6 0 R >> >>";
    // Four samples of 1 - InkB on the 2 by 2 grid. At (0.25, 0.75) the grey is 0.25.
    let tint = "<< /FunctionType 0 /Domain [0 1 0 1] /Range [0 1] /Size [2 2] /BitsPerSample 8 /Filter /ASCIIHexDecode >>stream:FFFF0000>";
    let tile = "<< /Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 /Resources << >> >>stream:0 0 1 1 re f";
    let content = "0 g 0.2 sc 0 0 1 1 re f 0 0 0 rg 0 1 0 sc 1 0 1 1 re f 0 0 0 0 k 0 1 1 0 sc 2 0 1 1 re f
                   /Inks cs 0.25 0.75 scn 3 0 1 1 re f /Tile cs 0 1 0 /Dots scn 4 0 1 1 re f";
    let mut doc = page_of(res, content, &[tint, tile]);
    convert_colours(&mut doc, &[0], &ConvertColours::default(), &mut no_images).unwrap();
    let paint = page_paint(&doc);
    let tokens: Vec<_> = paint.split_whitespace().collect();
    for swatch in
        ["0.2 g 0 0 1 1 re f", "0.587 g 1 0 1 1 re f", "0.299 g 2 0 1 1 re f", "0.25 g 3 0 1 1 re f", "/Tile cs 0 1 0 /Dots scn 4 0 1 1 re f"]
    {
        let expected: Vec<_> = swatch.split_whitespace().collect();
        assert!(tokens.windows(expected.len()).any(|window| window == expected), "{swatch}: {paint}");
    }
    let page = pdfcraft_model::pages(&doc).swap_remove(0);
    let resources = doc.resolve(page.dict.get(b"Resources").unwrap());
    let spaces = doc.resolve(resources.as_dict().unwrap().get(b"ColorSpace").unwrap());
    let tile_space = doc.resolve(spaces.as_dict().unwrap().get(b"Tile").unwrap());
    assert!(tile_space.as_array().unwrap().iter().map(Object::as_name).eq([Some(b"Pattern".as_slice()), Some(b"DeviceRGB".as_slice())]));
    let patterns = doc.resolve(resources.as_dict().unwrap().get(b"Pattern").unwrap());
    let dots = doc.resolve(patterns.as_dict().unwrap().get(b"Dots").unwrap());
    let Object::Stream(dots) = &*dots else { panic!("expected a tiling pattern stream") };
    assert_eq!(dots.dict.int(b"PatternType"), Some(1));
    assert_eq!(dots.dict.int(b"PaintType"), Some(2));
    assert_eq!(flat(&dots.decoded().unwrap()), "0 0 1 1 re f");
}

/// The `/None` colorant paints nothing; a colour of its own would make it appear.
#[test]
fn the_none_colorant_stays() {
    let tint = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>";
    let res = format!(
        "<< /ColorSpace << /S [/Separation /None /DeviceCMYK {tint}] /D [/DeviceN [/None /None] /DeviceCMYK {tint}] /Real [/Separation /Red /DeviceCMYK {tint}] >> >>"
    );
    let content = "/S cs 1 scn 0 0 9 9 re f /D cs 1 1 scn 0 0 9 9 re f";
    let mut doc = page_of(&res, content, &[]);
    assert_eq!(convert_colours(&mut doc, &[0], &ConvertColours::default(), &mut no_images).unwrap().colours, 0);
    assert_eq!(page_paint(&doc), content);
    let mut doc = page_of(&res, "/Real cs 1 scn 0 0 9 9 re f", &[]);
    assert_eq!(convert_colours(&mut doc, &[0], &ConvertColours::default(), &mut no_images).unwrap().colours, 2, "a real spot is converted");
}

/// Pictures the helper cannot re-encode are counted, unless they are in the target already or
/// have no colours of their own.
#[test]
fn pictures_left_alone_are_counted() {
    const IMAGE: &str = "/Type /XObject /Subtype /Image /Width 1 /Height 1";
    let indexed = format!("<< {IMAGE} /BitsPerComponent 8 /ColorSpace [/Indexed /DeviceRGB 0 <FF0000>] >>stream:x");
    let gray_table = format!("<< {IMAGE} /BitsPerComponent 8 /ColorSpace [/Indexed /DeviceGray 0 <80>] >>stream:x");
    let gray = format!("<< {IMAGE} /BitsPerComponent 8 /ColorSpace /DeviceGray >>stream:x");
    let stencil = format!("<< {IMAGE} /BitsPerComponent 1 /ImageMask true >>stream:x");
    let res = "<< /XObject << /A 5 0 R /B 6 0 R /C 7 0 R /D 8 0 R >> >>";
    let mut doc = page_of(res, "/A Do /B Do /C Do /D Do", &[&indexed, &gray_table, &gray, &stencil]);
    let mut none = doc.clone();
    assert_eq!(convert_colours(&mut doc, &[0], &ConvertColours::default(), &mut no_images).unwrap().images_left, 1);
    let s = ConvertColours { images: false, ..ConvertColours::default() };
    assert_eq!(convert_colours(&mut none, &[0], &s, &mut no_images).unwrap().images_left, 0, "pictures were not asked for");
}
