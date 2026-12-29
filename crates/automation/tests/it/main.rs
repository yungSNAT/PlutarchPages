//! The crate's integration tests, linked into one test binary.

use pdfcraft_automation::{Automation, Content};
use serde_json::Value;

mod action_failures;
mod attachment_key;
mod automation;
mod automation_roots;
mod backdrop;
mod batch;
mod batch_failures;
mod batch_secrets;
mod button_caption;
mod document_actions;
mod find_text;
mod form_bulk;
mod form_fill_batch;
mod hostile_args;
mod link_javascript;
mod list_selection;
mod model_3d;
mod model_render;
mod office;
mod optimize_content_boundaries;
mod page_actions;
mod page_templates;
mod portfolio_info;
mod redact_after_stray_q_form;
mod redact_text_after_q;
mod render_warnings;
mod text_copy;
mod timesheet_compat;
mod unreadable_objects;

fn tool(a: &mut Automation, name: &str, args: Value) -> Value {
    match a.call(name, &args).unwrap().remove(0) {
        Content::Json(value) => value,
        other => panic!("expected JSON: {other:?}"),
    }
}

fn pdf_of(objs: &[String]) -> Vec<u8> {
    pdfcraft_testkit::Pdf::new().objs(objs).build()
}
