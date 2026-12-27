//! Names a form takes from the content that draws it although it has `/Resources` of its own. The
//! standard gives such a name no meaning (ISO 32000-2 §7.8.3) and this app draws nothing for it,
//! but other viewers go on to look in the resources of the caller, up to the page's. What it draws,
//! and where, depends on the viewer, so it can't be redacted.

use pdfcraft_content::Op;
use pdfcraft_cos::{Dict, Document};

pub(crate) const BORROWED: &str =
    "a form that reaches under a mark uses a name only the page around it defines, which some viewers draw and others don't";

/// The resource category an operator looks its name up in, for those that can draw or say
/// something. A colour space can do neither.
pub(crate) fn named(op: &Op) -> Option<(&'static [u8], &[u8])> {
    let category: &[u8] = match op.op.as_slice() {
        b"Do" => b"XObject",
        b"gs" => b"ExtGState",
        b"sh" => b"Shading",
        b"scn" | b"SCN" => b"Pattern",
        b"BDC" | b"DP" => b"Properties",
        b"Tf" => return Some((b"Font", op.name(op.operands.len().checked_sub(2)?)?)),
        _ => return None,
    };
    Some((category, op.last_name()?))
}

/// Whether `ops`, which draw with `res`, use a name that only the resources of `callers` have.
pub(crate) fn borrows(doc: &Document, ops: &[Op], res: &Dict, callers: &[Dict]) -> bool {
    let has =
        |res: &Dict, category: &[u8], name: &[u8]| res.get(category).is_some_and(|c| doc.resolve(c).as_dict().is_some_and(|c| c.contains(name)));
    !callers.is_empty() && ops.iter().filter_map(named).any(|(c, name)| !has(res, c, name) && callers.iter().any(|r| has(r, c, name)))
}
