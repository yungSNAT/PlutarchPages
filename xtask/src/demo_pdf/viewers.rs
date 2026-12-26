//! Rewrites two constructs in headless-browser PDFs that common viewers draw differently.
//!
//! - **Type 3 text that a pattern fills or a soft mask holds.** Browsers embed variable fonts as
//!   Type 3. When a gradient fills that text or a soft mask holds it, some viewers fill each
//!   glyph's box or draw nothing. The glyph outlines are filled as paths instead, and the text
//!   stays behind them, fully transparent, so it can still be selected and searched.
//! - **Draws hidden by an inverted alpha mask.** Masked artwork can be drawn twice, first through a
//!   mask that hides all of it. Some viewers ignore the inversion and show that draw, so it is
//!   removed.
//!
//! Both are found by what the content does, never by object number. Content of either kind that
//! cannot be rewritten is an error.

use std::collections::HashSet;

use anyhow::{Context, Result, bail};
use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};

/// The graphics state resource that makes the kept text transparent.
const HIDDEN_TEXT: &str = "PCHiddenText";

type Matrix = [f32; 6];
const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Rewrite every form XObject in `doc`. Chrome draws all of a page's content through forms.
pub(super) fn normalise(doc: &mut Document) -> Result<()> {
    let forms: Vec<ObjectId> = doc.objects.iter().filter(|(_, object)| is_form(object)).map(|(&id, _)| id).collect();
    let masks = mask_forms(doc, &forms);
    for id in forms {
        let Some(operations) = rewrite(doc, id, masks.contains(&id)).with_context(|| format!("rewriting form {} {}", id.0, id.1))? else {
            continue;
        };
        let content = Content { operations }.encode()?;
        doc.get_object_mut(id)?.as_stream_mut()?.set_plain_content(content);
    }
    Ok(())
}

fn is_form(object: &Object) -> bool {
    object.as_stream().and_then(|s| s.dict.get(b"Subtype")).and_then(Object::as_name).is_ok_and(|subtype| subtype == b"Form")
}

/// The XObjects that soft masks draw, directly or through other forms.
fn mask_forms(doc: &Document, forms: &[ObjectId]) -> HashSet<ObjectId> {
    let resources = |id: ObjectId, kind: &[u8]| {
        let form = doc.get_object(id).and_then(Object::as_stream).ok()?;
        doc.get_dict_in_dict(doc.get_dict_in_dict(&form.dict, b"Resources").ok()?, kind).ok()
    };
    let states = forms.iter().filter_map(|&id| resources(id, b"ExtGState")).flat_map(Dictionary::iter);
    let mut pending: Vec<ObjectId> = states
        .filter_map(|(_, state)| {
            let state = doc.dereference(state).ok()?.1.as_dict().ok()?;
            doc.get_dict_in_dict(state, b"SMask").ok()?.get(b"G").ok()?.as_reference().ok()
        })
        .collect();
    let mut found = HashSet::new();
    while let Some(id) = pending.pop() {
        if found.insert(id) {
            let drawn = resources(id, b"XObject").into_iter().flat_map(Dictionary::iter);
            pending.extend(drawn.filter_map(|(_, object)| object.as_reference().ok()));
        }
    }
    found
}

/// The form's new operations, or `None` if it has nothing to change. `in_mask` says that a soft
/// mask draws the form.
fn rewrite(doc: &mut Document, id: ObjectId, in_mask: bool) -> Result<Option<Vec<Operation>>> {
    let form = doc.get_object(id)?.as_stream()?;
    let Ok(resources) = doc.get_dict_in_dict(&form.dict, b"Resources") else {
        return Ok(None);
    };
    let mut source = Content::decode_strict(&form.get_plain_content()?)?.operations.into_iter();
    let mut out: Vec<Operation> = Vec::new();
    let (mut changed, mut hides_text) = (false, false);
    // Whether a pattern is the fill colour, and whether the soft mask has a transfer function.
    let (mut pattern, mut transfer) = (false, false);
    let mut saved = Vec::new();
    while let Some(op) = source.next() {
        match op.operator.as_str() {
            "q" => saved.push((pattern, transfer)),
            "Q" => (pattern, transfer) = saved.pop().unwrap_or_default(),
            "cs" => pattern = op.operands.first().is_some_and(|space| space.as_name().is_ok_and(|name| name == b"Pattern")),
            "g" | "rg" | "k" => pattern = false,
            "gs" => {
                if let Some(mask) = graphics_state(doc, resources, &op).and_then(|state| state.get_deref(b"SMask", doc).ok()) {
                    transfer = mask.as_dict().is_ok_and(|mask| mask.has(b"TR"));
                }
            }
            "Do" if transfer => {
                if !out.last().is_some_and(|state| paints_nothing(doc, resources, state, &op).unwrap_or(false)) {
                    bail!("a draw through a mask with a transfer function may show, and viewers draw it differently");
                }
                changed = true;
                continue;
            }
            "BT" if pattern || in_mask => {
                let mut text = vec![op];
                text.extend(source.by_ref().take_while(|op| op.operator != "ET"));
                text.push(Operation::new("ET", vec![]));
                if let Some(outlines) = glyph_outlines(doc, resources, &text)? {
                    out.extend(outlines);
                    out.push(Operation::new("q", vec![]));
                    out.push(Operation::new("gs", vec![HIDDEN_TEXT.into()]));
                    out.push(Operation::new("g", vec![0.into()]));
                    text.push(Operation::new("Q", vec![]));
                    (changed, hides_text) = (true, true);
                }
                out.extend(text);
                continue;
            }
            _ => {}
        }
        out.push(op);
    }
    if hides_text {
        add_hidden_text_state(doc, id)?;
    }
    Ok(changed.then_some(out))
}

fn add_hidden_text_state(doc: &mut Document, form_id: ObjectId) -> Result<()> {
    let res_ref = match doc.get_object(form_id)?.as_stream()?.dict.get(b"Resources")? {
        Object::Reference(id) => Some(*id),
        _ => None,
    };
    let gs_ref = {
        let resources = match res_ref {
            Some(id) => doc.get_dictionary(id)?,
            None => doc.get_object(form_id)?.as_stream()?.dict.get(b"Resources")?.as_dict()?,
        };
        match resources.get(b"ExtGState") {
            Ok(Object::Reference(id)) => Some(*id),
            _ => None,
        }
    };
    let states = match gs_ref {
        Some(id) => doc.get_dictionary_mut(id)?,
        None => {
            let resources = match res_ref {
                Some(id) => doc.get_dictionary_mut(id)?,
                None => doc.get_object_mut(form_id)?.as_stream_mut()?.dict.get_mut(b"Resources")?.as_dict_mut()?,
            };
            if !resources.has(b"ExtGState") {
                resources.set("ExtGState", Dictionary::new());
            }
            resources.get_mut(b"ExtGState")?.as_dict_mut()?
        }
    };
    states.set(HIDDEN_TEXT, dictionary! { "Type" => "ExtGState", "ca" => 0, "CA" => 0 });
    Ok(())
}

/// Whether `draw` paints nothing because `state`, the operation before it, selects an inverted
/// alpha mask that is opaque over the whole of the drawn form. `None` means it could not be told.
fn paints_nothing(doc: &Document, resources: &Dictionary, state: &Operation, draw: &Operation) -> Option<bool> {
    if state.operator != "gs" {
        return Some(false);
    }
    let mask = doc.get_dict_in_dict(graphics_state(doc, resources, state)?, b"SMask").ok()?;
    let transfer_stream = mask.get_deref(b"TR", doc).and_then(Object::as_stream).ok()?;
    let unit_interval = |key: &[u8]| match transfer_stream.dict.get(key) {
        Ok(obj) => doc.dereference(obj).ok().and_then(|(_, o)| o.as_array().ok()).and_then(|a| numbers(a)) == Some(vec![0.0, 1.0]),
        Err(_) => true,
    };
    let valid_fn =
        transfer_stream.dict.get(b"FunctionType").and_then(Object::as_i64).ok()? == 4 && unit_interval(b"Domain") && unit_interval(b"Range");
    let transfer = transfer_stream.get_plain_content().ok()?;
    let inverted = valid_fn && transfer.trim_ascii() == b"{1 exch sub}";
    let alpha = mask.get(b"S").and_then(Object::as_name).ok()? == b"Alpha";

    let group = mask.get_deref(b"G", doc).and_then(Object::as_stream).ok()?;
    let name = draw.operands.first()?.as_name().ok()?;
    let drawn = doc.get_dict_in_dict(resources, b"XObject").ok()?.get_deref(name, doc).and_then(Object::as_stream).ok()?;
    let bbox = numbers(group.dict.get(b"BBox").ok()?.as_array().ok()?)?;
    let same_box = bbox.len() == 4 && numbers(drawn.dict.get(b"BBox").ok()?.as_array().ok()?)? == bbox;
    let untransformed = !group.dict.has(b"Matrix") && !drawn.dict.has(b"Matrix");

    // The mask is opaque when an opaque fill covers its box.
    let content = Content::decode_strict(&group.get_plain_content().ok()?).ok()?.operations;
    let [setup @ .., area, fill] = content.as_slice() else {
        return Some(false);
    };
    let covers = bbox.starts_with(&[0.0, 0.0]) && area.operator == "re" && numbers(&area.operands)? == bbox && fill.operator == "f";
    let group_resources = doc.get_dict_in_dict(&group.dict, b"Resources").ok()?;
    let opaque = setup.iter().all(|op| match op.operator.as_str() {
        "rg" | "RG" => true,
        "gs" => is_opaque(doc, group_resources, op).unwrap_or(false),
        _ => false,
    });
    Some(inverted && alpha && same_box && untransformed && covers && opaque)
}

/// The graphics state that `op` selects.
fn graphics_state<'a>(doc: &'a Document, resources: &'a Dictionary, op: &Operation) -> Option<&'a Dictionary> {
    let states = doc.get_dict_in_dict(resources, b"ExtGState").ok()?;
    doc.get_dict_in_dict(states, op.operands.first()?.as_name().ok()?).ok()
}

/// Whether the graphics state that `op` selects fills at full strength.
fn is_opaque(doc: &Document, resources: &Dictionary, op: &Operation) -> Option<bool> {
    let state = graphics_state(doc, resources, op)?;
    Some(!state.has(b"SMask") && state.get(b"ca").and_then(Object::as_float).ok()? == 1.0)
}

/// The outlines of a text object's glyphs as filled paths, or `None` if a font in it is not Type 3.
fn glyph_outlines(doc: &Document, resources: &Dictionary, text: &[Operation]) -> Result<Option<Vec<Operation>>> {
    let mut out = Vec::new();
    let mut font = None;
    let mut line = IDENTITY;
    let mut advance = 0.0;
    for op in text {
        match (op.operator.as_str(), op.operands.as_slice()) {
            ("BT" | "ET", _) => {}
            ("Tf", [Object::Name(name), size]) => {
                let dict = doc.get_dict_in_dict(doc.get_dict_in_dict(resources, b"Font")?, name)?;
                if dict.get(b"Subtype")?.as_name()? != b"Type3" {
                    return Ok(None);
                }
                font = Some((dict, size.as_float()?));
            }
            ("Tm", operands) => (line, advance) = (matrix(operands)?, 0.0),
            ("Td", [x, y]) => (line, advance) = (multiply([1.0, 0.0, 0.0, 1.0, x.as_float()?, y.as_float()?], line), 0.0),
            ("Tj", [Object::String(codes, _)]) => {
                let (font, size) = font.context("text to outline is shown before a font is set")?;
                let font_matrix = matrix(font.get_deref(b"FontMatrix", doc)?.as_array()?)?;
                for &code in codes {
                    let to_line = multiply(font_matrix, [size, 0.0, 0.0, size, advance, 0.0]);
                    out.push(Operation::new("q", vec![]));
                    out.push(Operation::new("cm", multiply(to_line, line).map(Object::from).to_vec()));
                    out.extend(glyph_path(doc, font, code)?);
                    out.push(Operation::new("Q", vec![]));
                    advance += glyph_width(doc, font, code)? * font_matrix[0] * size;
                }
            }
            (operator, _) => bail!("text to outline uses {operator}, which is not supported"),
        }
    }
    Ok(Some(out))
}

/// The path and fill operators of the Type 3 glyph for `code`.
fn glyph_path(doc: &Document, font: &Dictionary, code: u8) -> Result<Vec<Operation>> {
    let encoding = doc.get_dict_in_dict(font, b"Encoding")?;
    let mut next = 0i64;
    let mut glyph = None;
    for item in encoding.get_deref(b"Differences", doc)?.as_array()? {
        match item {
            Object::Name(name) => {
                if next == i64::from(code) {
                    glyph = Some(name);
                }
                next = next.checked_add(1).context("encoding differences overflow")?;
            }
            start => next = start.as_i64()?,
        }
    }
    let glyph = glyph.with_context(|| format!("code {code} has no glyph name"))?;
    let procedure = doc.get_dict_in_dict(font, b"CharProcs")?.get_deref(glyph, doc)?.as_stream()?;
    let content = procedure.get_plain_content()?;
    // `d1` declares a glyph that takes its colour from the text, so a path is all that may follow.
    // It is split off here because lopdf reads no digits in an operator.
    let metrics = content.iter().take_while(|byte| b"+-. \t\r\n0123456789".contains(byte)).count();
    let six_numbers = content.get(..metrics).and_then(|head| std::str::from_utf8(head).ok()).is_some_and(|head| {
        let mut count = 0usize;
        head.split_ascii_whitespace().all(|token| {
            count += 1;
            token.parse::<f32>().is_ok()
        }) && count == 6
    });
    let after_d1 = six_numbers
        .then(|| content.get(metrics..)?.strip_prefix(b"d1"))
        .flatten()
        .filter(|rest| rest.first().is_none_or(|b| b" \t\r\n()<>[]{}/%".contains(b)));
    let path = after_d1.map(Content::decode_strict).transpose()?.map(|path| path.operations);
    path.filter(|path| {
        path.iter().all(|op| matches!(op.operator.as_str(), "m" | "l" | "c" | "v" | "y" | "h" | "re" | "f" | "f*"))
            && (path.is_empty() || matches!(path.last().map(|op| op.operator.as_str()), Some("f" | "f*")))
    })
    .with_context(|| format!("glyph {} is not a plain outline", String::from_utf8_lossy(glyph)))
}

/// The width of `code` in glyph space.
fn glyph_width(doc: &Document, font: &Dictionary, code: u8) -> Result<f32> {
    let index = i64::from(code).checked_sub(font.get(b"FirstChar")?.as_i64()?);
    let widths = font.get_deref(b"Widths", doc)?.as_array()?;
    let width = index.and_then(|i| usize::try_from(i).ok()).and_then(|index| widths.get(index));
    Ok(width.with_context(|| format!("code {code} has no width"))?.as_float()?)
}

fn numbers(operands: &[Object]) -> Option<Vec<f32>> {
    operands.iter().map(|operand| operand.as_float().ok()).collect()
}

fn matrix(operands: &[Object]) -> Result<Matrix> {
    numbers(operands).and_then(|values| values.try_into().ok()).context("a matrix needs six numbers")
}

/// The matrix that applies `first`, then `then`.
fn multiply(first: Matrix, then: Matrix) -> Matrix {
    let [a, b, c, d, e, f] = first;
    let [ta, tb, tc, td, te, tf] = then;
    [a * ta + b * tc, a * tb + b * td, c * ta + d * tc, c * tb + d * td, e * ta + f * tc + te, e * tb + f * td + tf]
}

#[cfg(test)]
pub(super) mod tests {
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
        let differences: Vec<Object> =
            vec![1.into(), "space".into(), 5.into(), "gA".into(), "gB".into(), "colour".into(), "image".into(), "wide".into()];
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
}
