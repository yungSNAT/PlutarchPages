//! Shared command/inspection/preview entry points, using the existing confined tool path.
use serde_json::{Value, json};

use crate::{Args, Automation, Content, Result, ToolError, failed, info, rendered_content, tools};
use pdfcraft_engine::commands;
use pdfcraft_render::{RenderRequest, RequestKind};

/// The most steps one `command_batch` runs.
pub(crate) const MAX_BATCH_STEPS: usize = 1000;

/// Why `id` has no tool to run: a tool name passed as a command id, an id the registry doesn't
/// know, or a real command that nothing automates yet. They need different fixes from the caller.
fn no_tool_for(id: &str) -> ToolError {
    if commands::command(id).is_some() {
        return failed(format!("command {id:?} has no headless tool; see command_list"));
    }
    match tools::find(id) {
        Some(def) => match def.command {
            Some(command) => failed(format!("{id:?} is a tool, not a command id; use the command id {command:?}, or call the tool directly")),
            None => failed(format!("{id:?} is a tool, not a command id; call it directly (command ids are in command_list)")),
        },
        None => failed(format!("unknown command id {id:?}; see command_list")),
    }
}

impl Automation {
    pub(crate) fn command_run(&mut self, args: &Args) -> Result<Vec<Content>> {
        let id = args.str("id")?;
        let tool = tools::tool_for_command(id).ok_or_else(|| no_tool_for(id))?;
        let def = tools::find(tool).ok_or_else(|| failed("command tool is unavailable"))?;
        let mut params = match args.get("params") {
            None | Some(Value::Null) => serde_json::Map::new(),
            Some(Value::Object(params)) => params.clone(),
            Some(_) => return Err(ToolError::InvalidArgs("params must be an object".into())),
        };
        let props = def.input_schema.get("properties").and_then(Value::as_object).ok_or_else(|| failed("tool has no parameter schema"))?;
        let accepted = props.keys().map(String::as_str).collect::<Vec<_>>().join(", ");
        let mut warnings = Vec::new();
        params.retain(|key, _| {
            if props.contains_key(key) {
                return true;
            }
            warnings.push(format!("unknown param {key:?} for {id} (accepted: {accepted})"));
            false
        });
        // This preserves the task tool's validation, atomic writes and --root confinement.
        let mut content = self.call(tool, &Value::Object(params))?;
        if !warnings.is_empty() {
            if let Some(object) = content.iter_mut().find_map(|c| match c {
                Content::Json(v) => v.as_object_mut(),
                _ => None,
            }) {
                let mut all = match object.remove("warnings") {
                    Some(Value::Array(old)) => old,
                    Some(old) => vec![old],
                    None => Vec::new(),
                };
                all.extend(warnings.into_iter().map(Value::String));
                object.insert("warnings".into(), Value::Array(all));
            } else {
                content.push(Content::Json(json!({"warnings":warnings})));
            }
        }
        Ok(content)
    }

    pub(crate) fn command_batch(&mut self, args: &Args) -> Result<Value> {
        let steps = args.get("steps").and_then(Value::as_array).ok_or_else(|| ToolError::InvalidArgs("steps must be an array".into()))?;
        if steps.len() > MAX_BATCH_STEPS {
            return Err(ToolError::InvalidArgs(format!("a batch has at most {MAX_BATCH_STEPS} steps ({} given); split it", steps.len())));
        }
        // Check every envelope before applying any edit.
        for step in steps {
            let a = Args(step);
            a.str("id")?;
            if a.get("params").is_some_and(|p| !p.is_object() && !p.is_null()) {
                return Err(ToolError::InvalidArgs("step params must be an object".into()));
            }
        }
        let stop = args.opt_bool("stop_on_error")?.unwrap_or(true);
        let (mut completed, mut failed, mut results) = (0usize, 0usize, Vec::new());
        for step in steps {
            match self.command_run(&Args(step)) {
                Ok(content) => {
                    completed += 1;
                    let result = content.into_iter().find_map(|c| match c {
                        Content::Json(v) => Some(v),
                        _ => None,
                    });
                    results.push(json!({"ok":true,"result":result}));
                }
                Err(e) => {
                    failed += 1;
                    results.push(json!({"ok":false,"error":e.to_string()}));
                    if stop {
                        break;
                    }
                }
            }
        }
        Ok(json!({"completed":completed,"failed":failed,"results":results}))
    }

    pub(crate) fn doc_inspect(&self, args: &Args) -> Result<Value> {
        if args.opt_int("doc")?.is_some() {
            return Ok(info(self.doc(args)?));
        }
        Ok(json!({"documents":self.session.docs().iter().map(info).collect::<Vec<_>>()}))
    }

    /// A bounded PNG of the page, with its render warnings after it as `page_render` gives them.
    pub(crate) fn render_preview(&mut self, args: &Args) -> Result<Vec<Content>> {
        let id = if args.opt_int("doc")?.is_some() {
            self.doc(args)?.id
        } else {
            match self.session.docs() {
                [doc] => doc.id,
                _ => return Err(failed("give doc from doc_list (a single open document is selected automatically)")),
            }
        };
        let page = args.opt_int("page")?.unwrap_or(1);
        let max = args.opt_int("max_side")?.unwrap_or(1024);
        if !(1..=4096).contains(&max) {
            return Err(ToolError::InvalidArgs("max_side must be between 1 and 4096".into()));
        }
        let page = usize::try_from(page).ok().and_then(|p| p.checked_sub(1)).ok_or_else(|| failed("page must be at least 1"))?;
        let doc = self.session.get(id).ok_or_else(|| failed("no such document"))?;
        let size = doc.info.pages.get(page).ok_or_else(|| failed("page is out of range"))?;
        let side = size.width.max(size.height);
        if !side.is_finite() || side <= 0.0 {
            return Err(failed("page has invalid dimensions"));
        }
        let scale = (max as f32 / side).min(1.0);
        let out = self.renderer(id)?.render(RenderRequest { page, kind: RequestKind::Pixels, tile: None, scale, tag: 0, preview: false });
        if let Some(error) = out.error {
            return Err(failed(error));
        }
        rendered_content(&out, page)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use crate::{Automation, Content, ToolError};

    fn one_page_pdf(media_box: &str) -> Vec<u8> {
        pdfcraft_testkit::Pdf::new()
            .obj("<< /Type /Catalog /Pages 2 0 R >>")
            .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
            .obj(format!("<< /Type /Page /Parent 2 0 R /MediaBox {media_box} >>"))
            .build()
    }

    #[test]
    fn command_run_batch_and_render_preview_edge_cases() {
        let mut a = Automation::new();
        let doc = a.session.open("doc.pdf", None, Arc::new(one_page_pdf("[0 0 200 200]")), None).unwrap();

        // Missing params (line 32) and non-object params (line 34)
        a.call("command_run", &json!({ "id": "view.stop_reading" })).unwrap();
        let err = a.call("command_run", &json!({ "id": "view.stop_reading", "params": 42 })).unwrap_err();
        assert!(matches!(err, ToolError::InvalidArgs(ref m) if m.contains("params must be an object")));

        // Unknown param merged into existing `warnings` array from `text_find` (line 54)
        let first = a.call("command_run", &json!({ "id": "edit.find", "params": { "doc": doc.0, "query": "x", "bogus_key": 1 } })).unwrap().remove(0);
        assert!(matches!(first, Content::Json(res) if res["warnings"].as_array().is_some_and(|w| !w.is_empty())));

        // Batch step with non-object params (line 77)
        let err = a.call("command_batch", &json!({ "steps": [{ "id": "view.stop_reading", "params": "bad" }] })).unwrap_err();
        assert!(matches!(err, ToolError::InvalidArgs(ref m) if m.contains("step params must be an object")));

        // render_preview with single open doc (doc omitted, line 117) and bad max_side (line 124)
        let preview = a.call("render_preview", &json!({ "max_side": 64 })).unwrap();
        assert!(matches!(preview.first(), Some(Content::Png { .. })));
        let err = a.call("render_preview", &json!({ "doc": doc.0, "max_side": 0 })).unwrap_err();
        assert!(matches!(err, ToolError::InvalidArgs(ref m) if m.contains("max_side")));
    }
}

#[cfg(test)]
mod cov_automation_tests {
    use std::sync::Arc;

    use serde_json::json;

    use crate::{Automation, ToolError};

    #[test]
    fn render_preview_propagates_renderer_error_for_overflowing_page_box() {
        let mut a = Automation::new();
        let huge = format!("1{}.0", "0".repeat(38));
        let overflow = pdfcraft_testkit::Pdf::new()
            .obj("<< /Type /Catalog /Pages 2 0 R >>")
            .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
            .obj(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {huge} {huge}] /UserUnit 75000 >>"))
            .build();
        let doc = a.session.open("inf.pdf", None, Arc::new(overflow), None).unwrap();
        let err = a.call("render_preview", &json!({ "doc": doc.0 })).unwrap_err();
        assert!(matches!(err, ToolError::Failed(ref m) if m.contains("empty or invalid page box")), "{err:?}");
    }
}
