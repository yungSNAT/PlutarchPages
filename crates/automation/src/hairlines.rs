//! Print production ▸ Fix hairlines as a tool: strokes narrower than a threshold on the page get a
//! width (`doc_fix_hairlines`).

use pdfcraft_engine::{Edit, Hairlines};
use serde_json::{Value, json};

use crate::{Args, Automation, Result, ToolError};

impl Automation {
    /// Strokes thinner than `narrower_than` points on the page (after every transformation;
    /// zero-width lines always) are given `width` points; Type 3 glyphs and tiling patterns on
    /// request. Nothing to fix is not an error: `fixed` is 0 and no edit is made. `elsewhere`
    /// counts the glyphs and patterns changed that something outside `pages` also uses.
    pub(crate) fn fix_hairlines(&mut self, a: &Args) -> Result<Value> {
        let n = self.doc(a)?.info.pages.len();
        let pages = match a.opt_ints("pages")? {
            Some(_) => self.pages(a, "pages")?,
            None => (0..n).collect(),
        };
        let settings = Hairlines {
            narrower_than: a.opt_num("narrower_than")?.unwrap_or(0.003 * 72.0),
            width: a.opt_num("width")?.unwrap_or(0.01 * 72.0),
            type3: a.opt_bool("type3")?.unwrap_or(false),
            patterns: a.opt_bool("patterns")?.unwrap_or(false),
        };
        if !settings.in_range() {
            return Err(ToolError::InvalidArgs(format!(
                "narrower_than must be 0 or more and width above 0, both at most {} (points)",
                Hairlines::MAX_POINTS
            )));
        }
        let id = self.doc(a)?.id;
        let found = self.session.count_hairlines(id, &pages, &settings);
        if found.lines == 0 {
            return Ok(json!({ "fixed": 0, "pages": 0, "elsewhere": 0 }));
        }
        let r = self.apply(a, Edit::FixHairlines { pages, settings })?;
        Ok(json!({ "fixed": found.lines, "pages": found.pages, "elsewhere": found.elsewhere, "undo": r["undo"] }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use crate::{Args, Automation};

    #[test]
    fn fix_hairlines_applies_edit_when_thin_strokes_exist() {
        let bytes = pdfcraft_testkit::Pdf::new()
            .obj("<< /Type /Catalog /Pages 2 0 R >>")
            .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
            .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>")
            .stream("", b"0.05 w 10 10 m 100 10 l S")
            .build();

        let mut a = Automation::new();
        let id = a.session.open("hair.pdf", None, Arc::new(bytes), None).unwrap();
        let res = a.fix_hairlines(&Args(&json!({ "doc": id.0 }))).unwrap();
        assert_eq!(res["fixed"], 1);
        assert_eq!(res["pages"], 1);
        assert!(res.get("undo").is_some());
    }
}
