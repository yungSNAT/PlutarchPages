//! Layers (optional content groups) as a tool: the Layers panel's eye icon (#2986, app-agents.md rule 14).
//!
//! A per-document view setting, like hidden comments: `page_render` draws with it and
//! `text_extract`, `text_find` and `comment_add`'s `find` read the text it shows. The file itself
//! never changes.

use serde_json::{Value, json};

use crate::{Args, Automation, Result, ToolError};

impl Automation {
    /// Show or hide a layer, named by `layer`: its name as `doc_info` lists it, or its 1-based
    /// position in that list. A name picks every layer that has it, since CAD exporters often
    /// write one group per page or per drawing under the same name.
    pub(crate) fn layer_set(&mut self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let id = doc.id;
        let visible = a.opt_bool("visible")?.ok_or_else(|| ToolError::InvalidArgs("missing argument visible".into()))?;
        let layers = &doc.info.layers;
        let targets: Vec<usize> = match a.get("layer") {
            Some(Value::String(name)) => layers.iter().enumerate().filter(|(_, l)| l.name == *name).map(|(i, _)| i).collect(),
            Some(v) => match v.as_u64() {
                Some(n) if n >= 1 && usize::try_from(n - 1).is_ok_and(|i| i < layers.len()) => vec![(n - 1) as usize],
                Some(_) => Vec::new(),
                None => return Err(ToolError::InvalidArgs("layer must be a layer name or its 1-based position in doc_info's layers".into())),
            },
            None => return Err(ToolError::InvalidArgs("missing argument layer".into())),
        };
        if targets.is_empty() {
            let names: Vec<&str> = layers.iter().map(|l| l.name.as_str()).collect();
            return Err(ToolError::InvalidArgs(if names.is_empty() {
                "the document has no layers".into()
            } else {
                format!("no such layer; the document's layers are: {}", names.join(", "))
            }));
        }
        let mut changed = false;
        for i in targets {
            changed |= self.session.set_layer_visible(id, i, visible);
        }
        if changed {
            // The cached renderer drew with the old visibility; page_render must read it again.
            self.renderers.remove(&id);
        }
        let layers = &self.doc(a)?.info.layers;
        Ok(json!({ "layers": layers.iter().map(|l| json!({ "name": l.name, "visible": l.visible })).collect::<Vec<_>>() }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use crate::{Automation, ToolError};

    #[test]
    fn layer_set_requires_layer_argument() {
        let mut a = Automation::new();
        let bytes = pdfcraft_testkit::Pdf::new()
            .obj("<< /Type /Catalog /Pages 2 0 R >>")
            .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
            .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] >>")
            .build();
        let doc = a.session.open("doc.pdf", None, Arc::new(bytes), None).unwrap();
        let err = a.call("layer_set", &json!({ "doc": doc.0, "visible": true })).unwrap_err();
        assert!(matches!(err, ToolError::InvalidArgs(ref m) if m.contains("missing argument layer")));
    }
}

#[cfg(test)]
mod cov_automation_tests {
    use std::sync::Arc;

    use serde_json::json;

    use crate::{Args, Automation, ToolError};

    #[test]
    fn layer_set_direct_call_requires_layer_argument() {
        let mut a = Automation::new();
        let bytes = pdfcraft_testkit::Pdf::new()
            .obj("<< /Type /Catalog /Pages 2 0 R >>")
            .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
            .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] >>")
            .build();
        let doc = a.session.open("doc.pdf", None, Arc::new(bytes), None).unwrap();
        let err = a.layer_set(&Args(&json!({ "doc": doc.0, "visible": true }))).unwrap_err();
        assert!(matches!(err, ToolError::InvalidArgs(ref m) if m.contains("missing argument layer")));
    }
}
