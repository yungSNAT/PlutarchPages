use lopdf::Stream;

use super::*;

fn stream(dict: Dictionary, content: &str) -> Object {
    Stream::new(dict, content.as_bytes().to_vec()).into()
}

fn form(doc: &mut Document, resources: Dictionary, content: &str) -> ObjectId {
    let bbox = [0, 0, 20, 10].map(Object::from).to_vec();
    doc.add_object(stream(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => bbox, "Resources" => resources }, content))
}

fn content(doc: &Document, id: ObjectId) -> String {
    String::from_utf8(doc.get_object(id).unwrap().as_stream().unwrap().get_plain_content().unwrap()).unwrap()
}

/// A form with a Type 3 font `F1`, holding glyphs A (5), B (6), a space (1) and three bad ones, and a Type 0 font `F2`.
fn text_form(doc: &mut Document, text: &str) -> ObjectId {
    let mut procedures = Dictionary::new();
    for (name, procedure) in [
        ("space", "2 0 0 0 0 0 d1\n"),
        ("gA", "3 0 0 -7 2.5 0 d1\n0 0 m\n2.5 0 l\n0 -7 l\nh\nf"),
        ("gB", "4 0 0 -7 4 0 d1\n0 0 4 -7 re\nf*"),
        ("colour", "4 0 d0\n0 0 4 -7 re\nf"),
        ("image", "4 0 0 -7 4 0 d1\n/X1 Do"),
        ("wide", "9 0 0 -7 4 0 d1\n0 0 4 -7 re\nf"),
    ] {
        let id = doc.add_object(stream(Dictionary::new(), procedure));
        procedures.set(name, id);
    }
    let differences: Vec<Object> = vec![1.into(), "space".into(), 5.into(), "gA".into(), "gB".into(), "colour".into(), "image".into(), "wide".into()];
    let type3 = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type3",
        "FontMatrix" => vec![0.25.into(), 0.into(), 0.into(), Object::Real(-0.25), 0.into(), 0.into()],
        "Encoding" => dictionary! { "Differences" => differences },
        "CharProcs" => procedures,
        "FirstChar" => 1,
        "Widths" => [2, 0, 0, 0, 3, 4, 4, 4].map(Object::from).to_vec(),
    });
    let type0 = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type0" });
    form(doc, dictionary! { "Font" => dictionary! { "F1" => type3, "F2" => type0 } }, text)
}

#[test]
fn pattern_filled_type3_text_becomes_outlines_with_the_text_kept_transparent() {
    let mut doc = Document::with_version("1.7");
    let text = "BT\n/F1 8 Tf\n2 0 0 -2 100 200 Tm\n<050106> Tj\n7 3 Td\n<06> Tj\n1 0 0 1 0 0 Tm\n<06> Tj\nET";
    let id = text_form(&mut doc, &format!("q\n/Pattern cs/P1 scn\n{text}\nQ\n{text}"));
    doc.compress();
    normalise(&mut doc).unwrap();
    let glyph_a = "0 0 m\n2.5 0 l\n0 -7 l\nh\nf";
    let glyph_b = "0 0 4 -7 re\nf*";
    let want = format!(
        "q\n/Pattern cs\n/P1 scn\n\
         q\n4 0 0 4 100 200 cm\n{glyph_a}\nQ\n\
         q\n4 0 0 4 112 200 cm\nQ\n\
         q\n4 0 0 4 120 200 cm\n{glyph_b}\nQ\n\
         q\n4 0 0 4 114 194 cm\n{glyph_b}\nQ\n\
         q\n2 0 0 -2 0 0 cm\n{glyph_b}\nQ\n\
         q\n/PCHiddenText gs\n0 g\n{text}\nQ\n\
         Q\n{text}"
    );
    assert_eq!(content(&doc, id), want);
    let resources = doc.get_object(id).unwrap().as_stream().unwrap().dict.get(b"Resources").unwrap().as_dict().unwrap();
    let state = resources.get(b"ExtGState").unwrap().as_dict().unwrap().get(b"PCHiddenText").unwrap().as_dict().unwrap();
    assert_eq!(state.get(b"ca").unwrap().as_i64().unwrap(), 0);
    assert_eq!(state.get(b"CA").unwrap().as_i64().unwrap(), 0);
}

#[test]
fn the_hidden_text_state_joins_the_form_s_own_states() {
    let mut doc = Document::with_version("1.7");
    let id = text_form(&mut doc, "/Pattern cs BT /F1 8 Tf <05> Tj ET");
    let states = |doc: &mut Document| -> Vec<u8> {
        let dict = &mut doc.get_object_mut(id).unwrap().as_stream_mut().unwrap().dict;
        let resources = dict.get_mut(b"Resources").unwrap().as_dict_mut().unwrap();
        if !resources.has(b"ExtGState") {
            resources.set("ExtGState", dictionary! { "G3" => dictionary! { "ca" => 1 } });
        }
        resources.get(b"ExtGState").unwrap().as_dict().unwrap().iter().flat_map(|(name, _)| name.clone()).collect()
    };
    assert_eq!(states(&mut doc), b"G3");
    normalise(&mut doc).unwrap();
    assert_eq!(states(&mut doc), b"G3PCHiddenText");
}

#[test]
fn only_text_filled_with_a_pattern_in_a_type3_font_is_rewritten() {
    let text = "BT /F1 8 Tf  <05> Tj ET";
    for (source, rewritten) in [
        (format!("/Pattern cs /P1 scn {text}"), true),
        (format!("/Pattern cs /P1 scn q 0 g Q {text}"), true),
        (text.to_string(), false),
        (format!("/Pattern cs /P1 scn 0 g {text}"), false),
        (format!("/Pattern cs /P1 scn 0 0 0 rg {text}"), false),
        (format!("/Pattern cs /P1 scn 0 0 0 1 k {text}"), false),
        (format!("/Pattern cs /P1 scn /DeviceGray cs {text}"), false),
        (format!("q /Pattern cs /P1 scn Q {text}"), false),
        (format!("/Pattern CS /P1 SCN {text}"), false),
        ("/Pattern cs /P1 scn BT /F2 8 Tf  <05> Tj ET".to_string(), false),
    ] {
        let mut doc = Document::with_version("1.7");
        let id = text_form(&mut doc, &source);
        normalise(&mut doc).unwrap();
        let after = content(&doc, id);
        assert_eq!(after.contains("PCHiddenText"), rewritten, "{source}");
        assert_eq!(after == source, !rewritten, "{source}");
    }
    // A form without resources has neither fonts nor masks.
    let mut doc = Document::with_version("1.7");
    let bare = doc.add_object(stream(dictionary! { "Subtype" => "Form" }, "0 g  f"));
    normalise(&mut doc).unwrap();
    assert_eq!(content(&doc, bare), "0 g  f");
}

#[test]
fn type3_text_that_a_soft_mask_holds_becomes_outlines() {
    let text = "BT\n/F1 8 Tf\n<06> Tj\nET";
    let source = format!("0 0 0 rg\n{text}");
    for depth in 0..3 {
        let mut doc = Document::with_version("1.7");
        let shown = text_form(&mut doc, &source);
        let held = text_form(&mut doc, &source);
        let group = (0..depth).fold(held, |inner, _| form(&mut doc, dictionary! { "XObject" => dictionary! { "X1" => inner } }, "/X1 Do"));
        let state = doc.add_object(dictionary! { "SMask" => dictionary! { "S" => "Alpha", "G" => group } });
        let resources = dictionary! { "ExtGState" => dictionary! { "Mask" => state }, "XObject" => dictionary! { "X1" => shown } };
        form(&mut doc, resources, "/Mask gs /X1 Do");
        normalise(&mut doc).unwrap();
        let want = format!("0 0 0 rg\nq\n2 0 0 -2 0 0 cm\n0 0 4 -7 re\nf*\nQ\nq\n/PCHiddenText gs\n0 g\n{text}\nQ");
        assert_eq!(content(&doc, held), want, "{depth} forms between the mask and the text");
        assert_eq!(content(&doc, shown), source, "text that is drawn through the mask");
    }
}

#[test]
fn pattern_text_that_cannot_be_outlined_is_an_error() {
    for (text, want) in [
        ("/F1 8 Tf [<05>] TJ", "text to outline uses TJ, which is not supported"),
        ("<05> Tj", "text to outline is shown before a font is set"),
        ("/F1 8 Tf 1 0 0 1 5 Tm", "a matrix needs six numbers"),
        ("/F1 8 Tf <04> Tj", "code 4 has no glyph name"),
        ("/F1 8 Tf <07> Tj", "glyph colour is not a plain outline"),
        ("/F1 8 Tf <08> Tj", "glyph image is not a plain outline"),
        ("/F1 8 Tf <09> Tj", "code 9 has no width"),
    ] {
        let mut doc = Document::with_version("1.7");
        let id = text_form(&mut doc, &format!("/Pattern cs /P1 scn BT {text} ET"));
        let err = format!("{:#}", normalise(&mut doc).unwrap_err());
        assert_eq!(err, format!("rewriting form {} 0: {want}", id.0));
    }
}

/// The two draws Chrome makes for masked artwork. The first is hidden by the mask described here.
struct Masked {
    select: &'static str,
    transfer: &'static str,
    kind: &'static str,
    mask: &'static str,
    mask_box: [i64; 4],
    artwork_box: [i64; 4],
    mask_state: Dictionary,
    matrix_on: &'static str,
}

impl Default for Masked {
    fn default() -> Self {
        Self {
            select: "/Inverted gs",
            transfer: "{1 exch sub}",
            kind: "Alpha",
            mask: "0 0 0 RG 0 0 0 rg\n/G3 gs\n0 0 20 10 re\nf",
            mask_box: [0, 0, 20, 10],
            artwork_box: [0, 0, 20, 10],
            mask_state: dictionary! { "BM" => "Normal", "ca" => 1 },
            matrix_on: "",
        }
    }
}

impl Masked {
    fn add_to(self, doc: &mut Document) -> ObjectId {
        let transfer = doc.add_object(stream(dictionary! { "FunctionType" => 4 }, self.transfer));
        let group = form(doc, dictionary! { "ExtGState" => dictionary! { "G3" => self.mask_state } }, self.mask);
        let artwork = form(doc, Dictionary::new(), "0 0 20 10 re f");
        for (name, id, bbox) in [("mask", group, self.mask_box), ("artwork", artwork, self.artwork_box)] {
            let dict = &mut doc.get_object_mut(id).unwrap().as_stream_mut().unwrap().dict;
            dict.set("BBox", bbox.map(Object::from).to_vec());
            if name == self.matrix_on {
                dict.set("Matrix", [2, 0, 0, 2, 0, 0].map(Object::from).to_vec());
            }
        }
        let states = dictionary! {
            "Inverted" => dictionary! { "SMask" => dictionary! { "S" => self.kind, "G" => group, "TR" => transfer } },
            "Mask" => dictionary! { "SMask" => dictionary! { "S" => "Alpha", "G" => group } },
            "Off" => dictionary! { "SMask" => "None" },
            "Plain" => dictionary! { "ca" => 1 },
        };
        let resources = dictionary! { "ExtGState" => states, "XObject" => dictionary! { "X1" => artwork } };
        form(doc, resources, &format!("{}\n/X1 Do\n/Off gs\n/Mask gs\n/X1 Do\n/Off gs", self.select))
    }
}

/// Adds a form whose first draw is hidden, and returns it with the content it should end up with.
pub(in crate::demo_pdf) fn add_masked_artwork(doc: &mut Document) -> (ObjectId, &'static str) {
    (Masked::default().add_to(doc), "/Inverted gs\n/Off gs\n/Mask gs\n/X1 Do\n/Off gs")
}

#[test]
fn a_draw_that_an_inverted_opaque_mask_hides_is_removed() {
    let mut doc = Document::with_version("1.7");
    let (id, want) = add_masked_artwork(&mut doc);
    normalise(&mut doc).unwrap();
    assert_eq!(content(&doc, id), want);
}

#[test]
fn a_draw_without_a_transfer_function_is_kept() {
    for select in ["/Off gs", "/Mask gs", "/Inverted cs", "/Inverted gs /Off gs", "/Inverted gs /Mask gs", "q /Inverted gs Q"] {
        let mut doc = Document::with_version("1.7");
        let id = Masked { select, ..Masked::default() }.add_to(&mut doc);
        let before = content(&doc, id);
        normalise(&mut doc).unwrap();
        assert_eq!(content(&doc, id), before, "{select}");
    }
}

#[test]
fn a_draw_through_a_transfer_function_that_may_show_is_an_error() {
    for (why, masked) in [
        ("a colour space with the mask's name", Masked { select: "/Inverted gs /Inverted cs", ..Masked::default() }),
        ("a state that keeps the mask", Masked { select: "/Inverted gs /Plain gs", ..Masked::default() }),
        ("a mask that is restored", Masked { select: "/Inverted gs q /Off gs Q", ..Masked::default() }),
        ("something between the mask and the draw", Masked { select: "/Inverted gs 2 0 0 2 0 0 cm", ..Masked::default() }),
        ("another transfer function", Masked { transfer: "{2 exch sub}", ..Masked::default() }),
        ("luminosity mask", Masked { kind: "Luminosity", ..Masked::default() }),
        ("mask smaller than the artwork", Masked { mask_box: [0, 0, 10, 10], mask: "/G3 gs 0 0 10 10 re f", ..Masked::default() }),
        ("fill smaller than the mask", Masked { mask: "/G3 gs 0 0 10 10 re f", ..Masked::default() }),
        (
            "mask away from the origin",
            Masked { mask_box: [1, 0, 20, 10], artwork_box: [1, 0, 20, 10], mask: "/G3 gs 1 0 20 10 re f", ..Masked::default() },
        ),
        ("a line in place of the rectangle", Masked { mask: "/G3 gs 0 0 20 10 l f", ..Masked::default() }),
        ("no fill", Masked { mask: "/G3 gs 0 0 20 10 re n", ..Masked::default() }),
        ("short mask", Masked { mask: "f", ..Masked::default() }),
        ("clipped mask", Masked { mask: "0 0 5 5 re W n /G3 gs 0 0 20 10 re f", ..Masked::default() }),
        ("translucent mask", Masked { mask_state: dictionary! { "ca" => 0.5 }, ..Masked::default() }),
        ("masked mask", Masked { mask_state: dictionary! { "ca" => 1, "SMask" => "None" }, ..Masked::default() }),
        ("scaled mask", Masked { matrix_on: "mask", ..Masked::default() }),
        ("scaled artwork", Masked { matrix_on: "artwork", ..Masked::default() }),
    ] {
        let mut doc = Document::with_version("1.7");
        let id = masked.add_to(&mut doc);
        let want = "a draw through a mask with a transfer function may show, and viewers draw it differently";
        let err = format!("{:#}", normalise(&mut doc).expect_err(why));
        assert_eq!(err, format!("rewriting form {} 0: {want}", id.0), "{why}");
    }
}

#[test]
fn matrices_multiply_in_order() {
    assert_eq!(multiply([1.0, 2.0, 3.0, 4.0, 5.0, 6.0], [7.0, 8.0, 9.0, 10.0, 11.0, 12.0]), [25.0, 28.0, 57.0, 64.0, 100.0, 112.0]);
}

#[test]
fn indirect_resources_cycles_transfer_guards_and_d1_checks_are_enforced() {
    // Indirect `/Resources` and indirect `/ExtGState` both accept `PCHiddenText`.
    let mut doc = Document::with_version("1.7");
    let id = text_form(&mut doc, "/Pattern cs BT /F1 8 Tf <05> Tj ET");
    let existing_res = doc.get_object(id).unwrap().as_stream().unwrap().dict.get(b"Resources").unwrap().as_dict().unwrap().clone();
    let gs_id = doc.add_object(dictionary! { "G1" => dictionary! { "ca" => 1 } });
    let mut indirect_res = existing_res;
    indirect_res.set("ExtGState", gs_id);
    let res_id = doc.add_object(indirect_res);
    doc.get_object_mut(id).unwrap().as_stream_mut().unwrap().dict.set("Resources", res_id);
    normalise(&mut doc).unwrap();
    let states = doc.get_dictionary(gs_id).unwrap();
    assert_eq!(states.get(b"PCHiddenText").unwrap().as_dict().unwrap().get(b"CA").unwrap().as_i64().unwrap(), 0);

    // Indirect `/Resources` without `/ExtGState` creates one.
    let mut doc2 = Document::with_version("1.7");
    let id2 = text_form(&mut doc2, "/Pattern cs BT /F1 8 Tf <05> Tj ET");
    let res2 = doc2.get_object(id2).unwrap().as_stream().unwrap().dict.get(b"Resources").unwrap().as_dict().unwrap().clone();
    let res2_id = doc2.add_object(res2);
    doc2.get_object_mut(id2).unwrap().as_stream_mut().unwrap().dict.set("Resources", res2_id);
    normalise(&mut doc2).unwrap();
    assert!(doc2.get_dictionary(res2_id).unwrap().get(b"ExtGState").unwrap().as_dict().unwrap().has(b"PCHiddenText"));

    // Cyclic XObject graph in `mask_forms` terminates cleanly.
    let mut cyc = Document::with_version("1.7");
    let f_id = form(&mut cyc, Dictionary::new(), "/Self Do");
    cyc.get_object_mut(f_id).unwrap().as_stream_mut().unwrap().dict.set("Resources", dictionary! { "XObject" => dictionary! { "Self" => f_id } });
    let sm = cyc.add_object(dictionary! { "SMask" => dictionary! { "S" => "Alpha", "G" => f_id } });
    let root = form(&mut cyc, dictionary! { "ExtGState" => dictionary! { "M" => sm } }, "/M gs");
    assert!(mask_forms(&cyc, &[root, f_id]).contains(&f_id));

    // Transfer function with whitespace and valid `[0 1]` Domain/Range passes; clamped Range, wrong FunctionType,
    // `bbox[1] != 0`, and 2-element BBox all fail.
    let mut ok_doc = Document::with_version("1.7");
    let ok_id = Masked { transfer: "  {1 exch sub}\n", ..Masked::default() }.add_to(&mut ok_doc);
    normalise(&mut ok_doc).unwrap();
    assert!(!content(&ok_doc, ok_id).starts_with("/Inverted gs\n/X1 Do"));

    let mut y_off = Document::with_version("1.7");
    Masked { mask_box: [0, 1, 20, 10], artwork_box: [0, 1, 20, 10], mask: "/G3 gs 0 1 20 10 re f", ..Masked::default() }.add_to(&mut y_off);
    assert!(normalise(&mut y_off).is_err());

    for (label, mutate) in [
        (
            "bad-fn-type",
            Box::new(|d: &mut Document| {
                for obj in d.objects.values_mut() {
                    if let Ok(s) = obj.as_stream_mut()
                        && s.dict.has(b"FunctionType")
                    {
                        s.dict.set("FunctionType", 0);
                    }
                }
            }) as Box<dyn FnOnce(&mut Document)>,
        ),
        (
            "clamped-range",
            Box::new(|d: &mut Document| {
                for obj in d.objects.values_mut() {
                    if let Ok(s) = obj.as_stream_mut()
                        && s.dict.has(b"FunctionType")
                    {
                        s.dict.set("Range", vec![0.5.into(), 1.0.into()]);
                    }
                }
            }),
        ),
        (
            "short-bbox",
            Box::new(|d: &mut Document| {
                for obj in d.objects.values_mut() {
                    if let Ok(s) = obj.as_stream_mut()
                        && s.dict.has(b"BBox")
                    {
                        s.dict.set("BBox", vec![0.into(), 0.into()]);
                        if s.get_plain_content().is_ok_and(|c| c.windows(2).any(|w| w == b"re")) {
                            s.set_plain_content(b"/G3 gs 0 0 re f".to_vec());
                        }
                    }
                }
            }),
        ),
    ] {
        let mut d = Document::with_version("1.7");
        Masked::default().add_to(&mut d);
        mutate(&mut d);
        assert!(normalise(&mut d).is_err(), "{label}");
    }

    // `d1` delimiter (`d10`), operand count (5 numbers), unfilled trailing subpath, and `code < FirstChar`.
    for (label, proc_bytes, code) in [
        ("d10-no-delim", "3 0 0 -7 2.5 0 d10 0 m 1 1 l f", 5u8),
        ("five-nums", "3 0 0 -7 2.5 d1\n0 0 1 1 re f", 5u8),
        ("unfilled-path", "3 0 0 -7 2.5 0 d1\n0 0 1 1 re", 5u8),
        ("below-first-char", "3 0 0 -7 2.5 0 d1\n0 0 1 1 re f", 0u8),
    ] {
        let mut d = Document::with_version("1.7");
        let p = d.add_object(stream(Dictionary::new(), proc_bytes));
        let font = d.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type3",
            "FontMatrix" => vec![0.25.into(), 0.into(), 0.into(), Object::Real(-0.25), 0.into(), 0.into()],
            "Encoding" => dictionary! { "Differences" => vec![i64::from(code).into(), "g".into()] },
            "CharProcs" => dictionary! { "g" => p },
            "FirstChar" => 1,
            "Widths" => vec![3.into(), 3.into(), 3.into(), 3.into(), 3.into()],
        });
        form(&mut d, dictionary! { "Font" => dictionary! { "F1" => font } }, &format!("/Pattern cs BT /F1 8 Tf <{code:02X}> Tj ET"));
        assert!(normalise(&mut d).is_err(), "{label}");
    }
}
