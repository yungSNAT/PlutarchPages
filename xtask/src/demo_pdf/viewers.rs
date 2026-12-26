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
#[path = "viewers_tests.rs"]
pub(super) mod tests;
