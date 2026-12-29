#[cfg(test)]
use super::check_refresh_panic;
use super::{
    Arc, DocId, Document, Edit, EditCtx, EditError, Label, MAX_UNDO, ObjectKind, OnceLock, RenderPool, SaveOptions, Scope, Session,
    XFA_REMOVED_PREFIX, XFA_SCRIPTS_OFF, carry_verdict_marks, check_permission, comment_list, display_bytes, display_config, guard, info_fields,
    inspect, js, keys_after, note_warnings, render_threads, run_edit, scan_colours, scope_of, shown_under_redactions, signatures_of, sync_xfa_state,
    undrawn_notices, uses_scripts, write_incremental, xfa, xfa_sync_datasets,
};
use crate::{EditNotice, MarkKind, print_preview_layers};

/// Add scan cover and ink to edits of invisible OCR text, returning no edit for an unchanged draft.
fn prepare_ocr_text_edit(editor: &mut crate::history::Editor, info: &pdfcraft_render::DocInfo, edit: Edit) -> Option<Edit> {
    // Rewriting an OCR word (invisible text over a scan) also hides the scanned word: cover it
    // in the paper's colour and draw the new text in the ink's.
    Some(match edit {
        Edit::EditTextBlock { page, block, text, mut style } => {
            let plain = style == pdfcraft_edit::BlockStyle::default();
            // Only invisible text is sampled; the blocks are usually cached from opening it.
            if style.cover.is_none()
                && let Some(info) = info.pages.get(page)
                && let Some(b) = editor.text_blocks(page).ok().and_then(|b| b.get(block).filter(|b| b.invisible).cloned())
                && let Some((paper, ink)) = guard(|| scan_colours::sample(&editor.cos, info, page, &b)).ok().flatten()
            {
                style.cover = Some(paper);
                style.color = style.color.or(Some(ink));
                // A text edit alone leaves the words it doesn't change as the scan shows them.
                style.changed_words_only = plain;
                // Nothing to redraw: leave undo history and the dirty flag alone.
                if plain && b.same_words(&text) {
                    return None;
                }
            }
            Edit::EditTextBlock { page, block, text, style }
        }
        other => other,
    })
}

/// Whether the edit, or any edit inside a batch, must rewrite an unsigned file in full.
fn requires_full_save_if_unsigned(edit: &Edit) -> bool {
    match edit {
        Edit::DeletePages { .. } | Edit::ConvertPdfA { .. } => true,
        Edit::Batch { edits, .. } => edits.iter().any(requires_full_save_if_unsigned),
        _ => false,
    }
}

/// Keep edits to the working copy until both the operation and its script callbacks succeed.
fn run_checked_edit(next: &mut pdfcraft_cos::Document, edit: &Edit, cx: &mut EditCtx) -> Result<(), EditError> {
    let result = guard(|| run_edit(next, edit, cx))
        .unwrap_or_else(|m| Err(EditError::Invalid(format!("{} failed unexpectedly ({m}); the document was not changed", edit.label()))));
    let refusal = cx.js.as_mut().and_then(|runner| runner.refused.take());
    if refusal.is_some() || result.is_err() {
        discard_edit_callbacks(cx);
    }
    refusal.map_or(result, |reason| Err(EditError::Invalid(reason)))
}

/// Discard callback effects if PDF commit fails after any code entered the retained realm.
fn discard_edit_callbacks(cx: &EditCtx) {
    if let Some(runner) = cx.js.as_ref()
        && runner.callbacks_touched_realm
        && let Ok(mut runtime) = runner.runtime.lock()
    {
        runtime.reset_after_refusal();
    }
}

/// Compare the icon and all of its indirect resources. Conservatively retire on budget exhaustion.
fn icon_changed(previous: &pdfcraft_cos::Document, restored: &pdfcraft_cos::Document, root: pdfcraft_cos::ObjRef, budget: &mut usize) -> bool {
    use pdfcraft_cos::Object;

    fn visit(object: &Object, refs: &mut Vec<pdfcraft_cos::ObjRef>, budget: &mut usize, depth: usize) -> Option<()> {
        *budget = budget.checked_sub(1)?;
        if depth == 128 {
            return None;
        }
        match object {
            Object::Ref(reference) => refs.push(*reference),
            Object::Array(values) => {
                for value in values {
                    visit(value, refs, budget, depth + 1)?;
                }
            }
            _ => {
                if let Some(dict) = object.as_dict() {
                    for (_, value) in dict.iter() {
                        visit(value, refs, budget, depth + 1)?;
                    }
                }
            }
        }
        Some(())
    }

    let mut pending = vec![root];
    let mut seen = std::collections::HashSet::new();
    while let Some(reference) = pending.pop() {
        if !seen.insert(reference) {
            continue;
        }
        if *budget == 0 {
            return true;
        }
        let before = previous.get(reference);
        let after = restored.get(reference);
        if (!Arc::ptr_eq(&before, &after) && before != after) || visit(&before, &mut pending, budget, 0).is_none() {
            return true;
        }
    }
    false
}

fn sync_script_history(doc: &Document, previous: &pdfcraft_cos::Document, restored: &pdfcraft_cos::Document) {
    if let Ok(mut runtime) = doc.js_runtime.lock() {
        let mut budget = 250_000;
        runtime.retire_changed_icons(|id| {
            let object = pdfcraft_cos::ObjRef::new((id >> 16) as u32, id as u16);
            icon_changed(previous, restored, object, &mut budget)
        });
        runtime.sync_field_ids(doc.form.iter().map(|f| crate::js::field_object_id(f.obj)));
    }
}

impl Session {
    /// Apply an edit. On success the previous state is undoable and the view data is refreshed.
    pub fn apply(&mut self, id: DocId, edit: Edit) -> Result<(), EditError> {
        self.apply_reporting(id, edit).map(|_| ())
    }

    /// Edit a PDF ▸ Edit text: make the grouped text on `page` (0-based) editable, as one undoable
    /// [`Edit::PrepareText`], and say what it prepared, which fonts' maps it repaired and which
    /// groups it left as they were (and why). The counts are this edit's own, not a preview's.
    pub fn prepare_text(&mut self, id: DocId, page: usize) -> Result<pdfcraft_edit::text::forms::Preparation, EditError> {
        self.apply_reporting(id, Edit::PrepareText { page })?
            .ok_or_else(|| EditError::Invalid("preparing grouped text gave no result; the document was not changed".into()))
    }

    /// [`Session::apply`], giving back what an [`Edit::PrepareText`] did (`None` for other edits).
    fn apply_reporting(&mut self, id: DocId, edit: Edit) -> Result<Option<pdfcraft_edit::text::forms::Preparation>, EditError> {
        self.last_color_report = None;
        self.last_redaction_report = None;
        let now = self.now();
        let today = self.today();
        let js_off = self.js_off;
        let highlight = self.field_highlight;
        let xfa_time_scale = self.xfa_time_scale.unwrap_or(1);
        let doc = self.doc_mut(id)?;
        // An edit must never read globals from a completed-but-unapplied button invocation.
        // Fork its realm before any edit-triggered calculation, even if the edit later fails.
        #[cfg(not(target_arch = "wasm32"))]
        if doc.js_runtime.lock().map_err(|_| EditError::Invalid("script runtime unavailable".into()))?.is_pending() {
            js::replace_runtime(&mut doc.js_runtime);
        }
        doc.edit_notices.clear();
        let name = doc.name.clone();
        let is_xfa = doc.info.xfa.is_some();
        let mut scope = scope_of(&edit);
        let mut cx = EditCtx::new(now, doc.generation ^ (id.0 << 48));
        if !js_off {
            cx.xfa = doc.xfa_template.clone();
        }
        cx.xfa_time_scale = xfa_time_scale;
        cx.pages = doc.info.pages.len();
        cx.highlight = highlight;
        cx.today = today;
        let reason = doc.read_only_reason.clone().unwrap_or_default();
        let signed = doc.is_signed();
        let editor = doc.editor.as_mut().ok_or(EditError::ReadOnly(reason.clone()))?;
        if let Some(p) = editor.cos.permissions() {
            check_permission(&edit, &p)?;
        }
        let Some(edit) = prepare_ocr_text_edit(editor, &doc.info, edit) else {
            return Ok(None);
        };
        // Nothing to bake: leave undo history and the dirty flag alone.
        if matches!(&edit, Edit::FlattenFillSign) && !pdfcraft_annot::has_visible_fill_sign(&editor.cos) {
            return Ok(None);
        }
        let mut next = editor.cos.clone();
        if !js_off && uses_scripts(&edit) {
            let mut runner = js::JsRunner::new(&next, &name, highlight);
            runner.runtime = doc.js_runtime.clone();
            runner.doc.zoom = doc.js_zoom;
            runner.doc.page = doc.js_page;
            runner.doc.layers = crate::live_scripts::js_layers(&doc.info);
            cx.js = Some(runner);
        }
        cx.renamed_fields.clear();
        cx.redaction_overlays.clear();
        cx.redaction_marks.clear();
        // `next` is a copy: if the edit fails or crashes, the document is unchanged.
        run_checked_edit(&mut next, &edit, &mut cx)?;
        // A field's enter or exit scripts that changed nothing leave no edit behind (no undo step,
        // nothing unsaved); what they showed or asked for still goes out. Only an event on its own:
        // a batch keeps the other edits it holds.
        if cx.xfa_unchanged && matches!(edit, Edit::XfaEvent { .. }) {
            take_xfa_output(doc, cx.xfa_out, cx.xfa_ran_away);
            return Ok(None);
        }
        // Redaction removed what its own interpreter places under the marks. The marks were drawn
        // over the page as the renderer shows it, so the renderer has the last word: on every
        // apply the edit ran, a batch's included.
        if !cx.redaction_marks.is_empty() {
            // A batch that deletes a marked page and adds pages cannot be tied back to the marks:
            // a copy of a page may carry the text the redaction removed from the original only.
            // Fail closed.
            let before: std::collections::HashSet<_> = pdfcraft_model::pages(&editor.cos).iter().map(|p| p.obj).collect();
            let after: std::collections::HashSet<_> = pdfcraft_model::pages(&next).iter().map(|p| p.obj).collect();
            // Either refusal also discards what the batch's field scripts left in the realm.
            if cx.redaction_marks.iter().any(|(o, _)| !after.contains(o)) && after.iter().any(|o| !before.contains(o)) {
                discard_edit_callbacks(&cx);
                return Err(EditError::Invalid(
                    "a batch that deletes a page with a redaction mark and adds pages can't be verified; the document was not changed".into(),
                ));
            }
            guard(|| shown_under_redactions(&next, &cx.redaction_marks, &cx.redaction_overlays, doc.password.as_deref()))
                .unwrap_or_else(|m| Err(EditError::Invalid(format!("{} failed unexpectedly ({m}); the document was not changed", edit.label()))))
                .inspect_err(|_| discard_edit_callbacks(&cx))?;
        }
        // Renamed fields are said, not slipped in: a repair-log note (with the caveat that
        // scripts were left alone) and a count in the undo step's label.
        let renamed_note = |renamed: &[(String, String)]| {
            (!renamed.is_empty()).then(|| {
                let shown: Vec<String> = renamed.iter().take(5).map(|(old, new)| format!("{old} → {new}")).collect();
                let more = renamed.len().saturating_sub(shown.len());
                let more = if more > 0 { format!(", and {more} more") } else { String::new() };
                format!(
                    "inserted pages renamed {} form field{} to keep their names separate ({}{more}); scripts that refer to the old names were not rewritten",
                    renamed.len(),
                    if renamed.len() == 1 { "" } else { "s" },
                    shown.join(", ")
                )
            })
        };
        if let Some(note) = renamed_note(&cx.renamed_fields) {
            next.note_repair(note);
        }
        // Only Insert from File renames fields; its label says so in a wording the interface
        // translates (the count lives in the repair note).
        let label = match (&edit, cx.renamed_fields.len()) {
            (_, 0) => edit.label(),
            (Edit::InsertPagesFrom { name, .. }, n) => Label::with(
                if n == 1 { "Insert pages from {name} — 1 field renamed" } else { "Insert pages from {name} — fields renamed" },
                name.as_str(),
            ),
            _ => edit.label(),
        };
        // An XFA form's scripts answer the change: exit and validate scripts of the field, then
        // every calculation (and a reset recalculates). They read the data, so it is brought up
        // to date first. The fields whose exit scripts ran are noted once the edit is kept.
        let mut exited: Vec<String> = Vec::new();
        if let Some(tpl) = cx.xfa.clone() {
            if is_xfa && matches!(scope_of(&edit), Scope::Form | Scope::Full | Scope::Content) {
                let datasets = &mut cx.xfa_datasets;
                let notes = guard(|| xfa_sync_datasets(&mut next, Some(&tpl), datasets))
                    .unwrap_or_else(|m| Err(format!("writing the XFA data failed unexpectedly ({m})")))
                    .map_err(EditError::Write)?;
                cx.xfa_out.errors.extend(notes);
            }
            /// The fields edit `e` (and the edits it batches) gives new values, and whether it
            /// resets the form.
            fn collect(e: &Edit, changed: &mut Vec<String>, reset: &mut bool) {
                match e {
                    Edit::SetFieldValue { name, .. } => changed.push(name.clone()),
                    Edit::ResetForm { .. } => *reset = true,
                    Edit::Batch { edits, .. } => edits.iter().for_each(|e| collect(e, changed, reset)),
                    _ => {}
                }
            }
            let mut changed: Vec<String> = Vec::new();
            let mut reset = false;
            collect(&edit, &mut changed, &mut reset);
            if !changed.is_empty() || reset {
                let highlight = cx.highlight();
                let mut run = xfa::XfaRun {
                    page_count: cx.pages,
                    out: &mut cx.xfa_out,
                    datasets: cx.xfa_datasets,
                    ran_away: false,
                    highlight,
                    time_scale: cx.xfa_time_scale,
                };
                // Every changed field's scripts, then the calculations once (after a reset,
                // only those).
                let ran = guard(|| xfa::on_changes(&mut next, &tpl, &changed, &mut run, &mut exited))
                    .unwrap_or_else(|m| Err(format!("the form's scripts failed unexpectedly ({m})")));
                cx.xfa_datasets = run.datasets;
                cx.xfa_ran_away |= run.ran_away;
                // The next edit of a batch reads the highlight this one's scripts set.
                let on = run.highlight;
                cx.set_highlight(on);
                if let Err(e) = ran {
                    cx.xfa_out.errors.push(e);
                }
            }
        }
        // XFA forms keep their values in the datasets packet too, for Adobe's viewers.
        let mut xfa_notes = Vec::new();
        if is_xfa && matches!(scope_of(&edit), Scope::Form | Scope::Full | Scope::Content) {
            let (tpl, datasets) = (cx.xfa.as_deref(), &mut cx.xfa_datasets);
            xfa_notes = guard(|| xfa_sync_datasets(&mut next, tpl, datasets))
                .unwrap_or_else(|m| Err(format!("writing the XFA data failed unexpectedly ({m})")))
                .map_err(EditError::Write)
                .inspect_err(|_| discard_edit_callbacks(&cx))?;
            // Rebuilding from stale data would discard accepted widget values.
            if xfa_notes.is_empty() {
                let reflow = guard(|| xfa::relayout_changed_text(&mut next, tpl, &doc.form))
                    .unwrap_or_else(|m| Err(format!("laying out the XFA text failed unexpectedly ({m})")))
                    .map_err(EditError::Write)
                    .inspect_err(|_| discard_edit_callbacks(&cx))?;
                if let Some(warnings) = reflow {
                    xfa_notes.extend(warnings);
                    // Layout replaces pages and widgets, even if the page count is unchanged.
                    // Undo/redo must rebuild these too instead of refreshing only field values.
                    scope = Scope::Full;
                }
            }
        }
        // Signed documents are only ever saved incrementally: an edit that needs a full rewrite
        // (applying redactions, changing security, sanitizing) would invalidate the signatures.
        // So does any edit to a file rebuilt from object headers: it has no chain to append to.
        // Deleted pages (#3407) and content removed during PDF/A conversion (forbidden actions,
        // multimedia annotations, unreadable objects) remain in earlier incremental revisions, so
        // rewrite unsigned files in full. Signed files must retain their signed bytes.
        if !signed && requires_full_save_if_unsigned(&edit) {
            next.require_full_save();
        }
        let rewrites = |c: &pdfcraft_cos::Document| c.full_save_required() || c.encryption_changed();
        if signed && ((rewrites(&next) && !rewrites(&editor.cos)) || (next.is_modified() && next.revisions().is_empty())) {
            discard_edit_callbacks(&cx);
            return Err(EditError::SignedRewrite(edit.label().to_string()));
        }
        let mut notices = edit_notices(&edit, &editor.cos, &next);
        // Places applied redactions left that still hold the removed text, and what became of
        // the PDF/A or PDF/UA identification in the XMP they removed: said, not silent.
        notices.extend(cx.redaction_elsewhere.filter(|e| e.total() > 0 || e.unsearched).map(EditNotice::RedactionElsewhere));
        if cx.redaction_identification != pdfcraft_redact::Identification::default() {
            notices.push(EditNotice::RedactionIdentification(cx.redaction_identification));
        }
        let previous = std::mem::replace(&mut editor.cos, next);
        let keys = keys_after(&edit).unwrap_or_else(|| editor.keys.clone());
        let previous_keys = std::mem::replace(&mut editor.keys, keys);
        Self::adopt_keys(doc);
        let refreshed = guard(|| if scope == Scope::Content { Self::refresh_content(doc, Some(&edit)) } else { Self::refresh_scoped(doc, scope) })
            .unwrap_or_else(|m| Err(EditError::Reopen(m)));
        let editor = doc.editor.as_mut().ok_or(EditError::ReadOnly(reason))?;
        if let Err(e) = refreshed {
            discard_edit_callbacks(&cx);
            // Roll back: the edit produced something we cannot display.
            editor.cos = previous;
            editor.keys = previous_keys;
            Self::adopt_keys(doc);
            if !matches!(guard(|| Self::refresh(doc)), Ok(Ok(()))) {
                Self::show_released(doc);
            }
            return Err(e);
        }
        // Only a successful refresh can discard redo history and the redactions it holds.
        let depth = editor.undo.len();
        editor.held.retain(|(at, _)| *at <= depth);
        editor.undo.push((label, previous, previous_keys, scope));
        if editor.undo.len() > MAX_UNDO {
            editor.undo.remove(0);
            // An apply past the oldest undo step can't be undone any more: it stays held.
            editor.held.iter_mut().for_each(|(at, _)| *at = at.saturating_sub(1));
        }
        editor.redo.clear();
        if let Some(removed) = cx.redaction.as_ref().map(|r| &r.removed).filter(|r| !r.is_empty()) {
            editor.held.push((editor.undo.len(), removed.clone()));
        }
        doc.dirty = true;
        if let Ok(mut runtime) = doc.js_runtime.lock() {
            runtime.sync_field_ids(doc.form.iter().map(|f| crate::js::field_object_id(f.obj)));
        }
        doc.generation += 1;
        doc.edit_notices = notices;
        // Only this edit's exits are skipped on the next focus loss: one an earlier change ran is
        // no reason to skip a later one.
        doc.xfa_exited.clear();
        doc.xfa_exited.extend(exited);
        if !cx.xfa_removed.is_empty() {
            let removed: Vec<String> = cx.xfa_removed.iter().map(|n| format!("{XFA_REMOVED_PREFIX}{n}")).collect();
            doc.xfa_warnings.retain(|w| w.starts_with(XFA_REMOVED_PREFIX));
            note_warnings(&mut doc.xfa_warnings, &removed);
            note_warnings(&mut doc.info.warnings, &removed);
        }
        note_warnings(&mut doc.xfa_warnings, &xfa_notes);
        let notes = doc.xfa_warnings.clone();
        note_warnings(&mut doc.info.warnings, &notes);
        if let Some(js) = cx.js {
            doc.js_output.append(js.output);
        }
        take_xfa_output(doc, cx.xfa_out, cx.xfa_ran_away);
        self.last_color_report = cx.colors.take();
        // The removed text stays only in `Editor::held`: never in a report kept past the save.
        self.last_redaction_report = cx.redaction.take().map(|r| pdfcraft_redact::Report { removed: pdfcraft_redact::Removed::default(), ..r });
        Ok(cx.prepared)
    }

    /// What the last Apply Redactions did (`None` after any other edit).
    pub fn last_redaction_report(&self) -> Option<&pdfcraft_redact::Report> {
        self.last_redaction_report.as_ref()
    }

    /// What the last Convert colours to grayscale did (`None` after any other edit).
    pub fn last_color_report(&self) -> Option<&pdfcraft_optimize::ColorReport> {
        self.last_color_report.as_ref()
    }

    /// Undo the last edit of document `id`, keeping it for [`Session::redo`]. Returns its label.
    pub fn undo(&mut self, id: DocId) -> Result<Label, EditError> {
        let doc = self.doc_mut(id)?;
        let editor = doc.editor.as_mut().ok_or(EditError::NothingToUndo)?;
        let (label, prev, keys, scope) = editor.undo.pop().ok_or(EditError::NothingToUndo)?;
        let current = std::mem::replace(&mut editor.cos, prev);
        let current_keys = std::mem::replace(&mut editor.keys, keys);
        editor.redo.push((label.clone(), current, current_keys, scope));
        Self::adopt_keys(doc);
        let refreshed = guard(|| Self::refresh_restored(doc, scope)).unwrap_or_else(|m| Err(EditError::Reopen(m)));
        if let Err(e) = refreshed {
            if let Some(ed) = doc.editor.as_mut()
                && let Some((label, current, current_keys, scope)) = ed.redo.pop()
            {
                let prev = std::mem::replace(&mut ed.cos, current);
                let keys = std::mem::replace(&mut ed.keys, current_keys);
                ed.undo.push((label, prev, keys, scope));
            }
            Self::adopt_keys(doc);
            if !matches!(guard(|| Self::refresh(doc)), Ok(Ok(()))) {
                Self::show_released(doc);
            }
            return Err(e);
        }
        doc.edit_notices.clear();
        Self::sync_dirty(doc);
        if let Some(editor) = doc.editor.as_ref()
            && let Some((_, previous, _, _)) = editor.redo.last()
        {
            sync_script_history(doc, previous, &editor.cos);
        }
        // The change whose exit ran is undone (or redone without its scripts): skip no exit.
        doc.xfa_exited.clear();
        doc.generation += 1;
        Ok(label)
    }

    /// Redo the last edit of document `id` that [`Session::undo`] took back. Returns its label.
    pub fn redo(&mut self, id: DocId) -> Result<Label, EditError> {
        let doc = self.doc_mut(id)?;
        let editor = doc.editor.as_mut().ok_or(EditError::NothingToRedo)?;
        let (label, next, keys, scope) = editor.redo.pop().ok_or(EditError::NothingToRedo)?;
        let current = std::mem::replace(&mut editor.cos, next);
        let current_keys = std::mem::replace(&mut editor.keys, keys);
        editor.undo.push((label.clone(), current, current_keys, scope));
        Self::adopt_keys(doc);
        let refreshed = guard(|| Self::refresh_restored(doc, scope)).unwrap_or_else(|m| Err(EditError::Reopen(m)));
        if let Err(e) = refreshed {
            if let Some(ed) = doc.editor.as_mut()
                && let Some((label, current, current_keys, scope)) = ed.undo.pop()
            {
                let next = std::mem::replace(&mut ed.cos, current);
                let keys = std::mem::replace(&mut ed.keys, current_keys);
                ed.redo.push((label, next, keys, scope));
            }
            Self::adopt_keys(doc);
            if !matches!(guard(|| Self::refresh(doc)), Ok(Ok(()))) {
                Self::show_released(doc);
            }
            return Err(e);
        }
        doc.edit_notices.clear();
        Self::sync_dirty(doc);
        if let Some(editor) = doc.editor.as_ref()
            && let Some((_, previous, _, _)) = editor.undo.last()
        {
            sync_script_history(doc, previous, &editor.cos);
        }
        // The change whose exit ran is undone (or redone without its scripts): skip no exit.
        doc.xfa_exited.clear();
        doc.generation += 1;
        Ok(label)
    }

    /// Unsaved when the working graph is not the last opened or saved file. Undo back to that
    /// file is clean; undo past a later save is not, because the restored snapshot's own base
    /// is an earlier revision.
    pub(super) fn sync_dirty(doc: &mut Document) {
        doc.dirty = doc.editor.as_ref().is_some_and(|e| e.unsaved_file || e.cos.is_modified() || !Arc::ptr_eq(e.cos.bytes(), &e.saved));
    }

    /// Use the current state's password for viewing (protection edits change it).
    pub(super) fn adopt_keys(doc: &mut Document) {
        if let Some(e) = doc.editor.as_ref() {
            doc.password = e.keys.render.clone();
            doc.config.password = e.keys.render.as_deref().map(Arc::from);
        }
    }

    /// [`Self::refresh_scoped`] for a graph undo or redo just brought back. The history survives a
    /// full save, which renumbers the objects, so the graph may name the layers by other numbers
    /// than the open document's: the user's layer choices then follow their layers by name, as
    /// after the save itself, and the layer list is read again whatever `scope` was.
    fn refresh_restored(doc: &mut Document, scope: Scope) -> Result<(), EditError> {
        let renumbered =
            !doc.info.layers.is_empty() && doc.editor.as_ref().is_some_and(|e| layer_ids(&e.cos).iter().ne(doc.info.layers.iter().map(|l| &l.id)));
        if renumbered { Self::refresh_renumbered(doc) } else { Self::refresh_scoped(doc, scope) }
    }

    /// Rebuild the working bytes and the view data that `scope` may have changed. Metadata edits
    /// keep the renderer; other scopes also replace it.
    /// Comment and form edits skip the full re-inspection (seconds on very large files): the
    /// comment list and field values are re-read from the object graph instead.
    fn refresh_scoped(doc: &mut Document, scope: Scope) -> Result<(), EditError> {
        if scope == Scope::Full || doc.info.encrypted != doc.editor.as_ref().is_some_and(|e| e.cos.output_handler().is_some()) {
            return Self::refresh(doc);
        }
        if scope == Scope::Content {
            return Self::refresh_content(doc, None);
        }
        if scope == Scope::Links {
            return Self::refresh_links(doc);
        }
        // Metadata edits keep the renderer, which holds the working file anyway.
        if scope != Scope::Metadata {
            Self::release_working(doc);
        }
        let Some(editor) = doc.editor.as_mut() else { return Ok(()) };
        // Comment edits, and form edits (a script may change annotation properties), may change
        // annotation dictionaries, invalidating cached appearances.
        if matches!(scope, Scope::Comments | Scope::Form) {
            editor.appearances.clear();
        }
        let bytes = if editor.cos.is_modified() {
            Arc::new(write_incremental(&editor.cos, &SaveOptions::default()).map_err(|e| EditError::Write(e.to_string()))?)
        } else {
            editor.cos.bytes().clone()
        };
        if scope == Scope::Metadata {
            for (field, value) in info_fields(&mut doc.info, &editor.cos) {
                *field = value;
            }
            let (custom, more) = pdfcraft_organize::custom_info_within_limits(&editor.cos);
            doc.info.custom = custom;
            doc.info.warnings.retain(|w| w != pdfcraft_render::CUSTOM_INFO_LIMIT);
            if more {
                doc.info.warnings.push(pdfcraft_render::CUSTOM_INFO_LIMIT.into());
            }
            doc.info.file_size = bytes.len();
            #[cfg(test)]
            check_refresh_panic();
            if !doc.signatures.is_empty() {
                let mut signatures = signatures_of(&editor.cos, &bytes, &doc.trust, &doc.sig_cache);
                // The display copy is kept for a metadata edit, and so are its marks, unless the
                // edit changed a verdict (a certification can forbid it): the page then draws the
                // new one.
                if !carry_verdict_marks(&doc.signatures, &mut signatures) {
                    doc.display = display_bytes(Some(editor), &bytes, &mut signatures, &doc.captions);
                    doc.renderer = RenderPool::new(doc.display.clone(), render_threads(), display_config(&doc.config));
                }
                doc.signatures = Arc::new(signatures);
            }
            doc.bytes = bytes;
            return Ok(());
        }
        let mut form = pdfcraft_forms::fields(&editor.cos);
        xfa::mark_script_buttons(&editor.cos, &mut form);
        let form = Arc::new(form);
        match scope {
            Scope::Metadata => return Ok(()),
            Scope::Comments => {
                doc.info.annotations = comment_list(&editor.cos);
                // Link indexes are positions in /Annots, so comment insertion/deletion can move them.
                doc.links = OnceLock::new();
            }
            Scope::Form => {
                // PERF: keystroke path, index once. A linear find per field is O(F^2);
                // forms reach 10k fields.
                let mut by_name = std::collections::HashMap::with_capacity(form.len());
                for x in form.iter() {
                    // First match wins (do not simplify to collect: it keeps the last).
                    by_name.entry(x.name.as_str()).or_insert(x);
                }
                for f in &mut doc.info.fields {
                    if let Some(ff) = by_name.get(f.name.as_str()) {
                        f.value = match ff.kind {
                            pdfcraft_forms::FieldKind::CheckBox | pdfcraft_forms::FieldKind::Radio => {
                                Some(ff.value.first().cloned().unwrap_or_else(|| "Off".into()))
                            }
                            _ if ff.value.is_empty() => None,
                            _ => Some(ff.value.join(", ")),
                        };
                    }
                }
            }
            Scope::Links => return Self::refresh_links(doc),
            // Handled above; kept as a full refresh so the match stays total.
            Scope::Full => return Self::refresh(doc),
            // Handled above (content-only refresh); the arm keeps the match total.
            Scope::Content => return Self::refresh_content(doc, None),
        }
        doc.info.file_size = bytes.len();
        doc.form = form;
        let mut signatures = if doc.signatures.is_empty() { Vec::new() } else { signatures_of(&editor.cos, &bytes, &doc.trust, &doc.sig_cache) };
        doc.display = display_bytes(Some(editor), &bytes, &mut signatures, &doc.captions);
        doc.signatures = Arc::new(signatures);
        doc.renderer = RenderPool::new(doc.display.clone(), render_threads(), display_config(&doc.config));
        doc.bytes = bytes;
        Ok(())
    }

    /// Which derived lists a content-only edit can change: added content (`None`, from
    /// undo/redo, re-reads both: always correct, rarely paid).
    pub(crate) fn content_refresh_lists(edit: Option<&Edit>) -> (bool, bool) {
        if let Some(Edit::Batch { edits, .. }) = edit {
            // A batch of content edits (from a script, say) changes what its parts change.
            return edits.iter().fold((false, false), |(added, marks), part| {
                let (a, m) = Self::content_refresh_lists(Some(part));
                (added || a, marks || m)
            });
        }
        let touches_added = edit.is_none_or(|e| {
            matches!(
                e,
                Edit::AddText { .. }
                    | Edit::AddImage { .. }
                    | Edit::UpdateContent { .. }
                    | Edit::DeleteContent { .. }
                    | Edit::ReplaceImage { .. }
                    | Edit::PasteContent { .. }
                    | Edit::EditPageImage { .. }
            ) || matches!(e, Edit::MoveObjects { objects, .. } | Edit::DeleteObjects { objects, .. } if objects.iter().any(|o| o.kind == ObjectKind::Added))
        });
        let touches_marks = edit.is_none_or(|e| {
            matches!(
                e,
                Edit::AddHeaderFooter { .. }
                    | Edit::AddWatermark { .. }
                    | Edit::AddBackground { .. }
                    | Edit::AddPrinterMarks { .. }
                    | Edit::RemoveMarks { .. }
            )
        });
        (touches_added, touches_marks)
    }

    /// Rebuild working bytes, display bytes and renderer after a content-only edit: page
    /// content streams, resources and added content/marks. The page tree, annotations, form
    /// fields, links, outline and fonts are unchanged, so the full re-inspection (seconds on
    /// very large files) is skipped. `edit` selects which derived lists are re-read (`None`,
    /// from undo/redo, re-reads both: always correct, rarely paid). The cached display
    /// appearances are kept: content edits leave every annotation dictionary alone.
    fn refresh_content(doc: &mut Document, edit: Option<&Edit>) -> Result<(), EditError> {
        Self::release_working(doc);
        sync_xfa_state(doc);
        let Some(editor) = doc.editor.as_mut() else { return Ok(()) };
        let bytes = if editor.cos.is_modified() {
            Arc::new(write_incremental(&editor.cos, &SaveOptions::default()).map_err(|e| EditError::Write(e.to_string()))?)
        } else {
            editor.cos.bytes().clone()
        };
        // The edit must still leave a file the viewer can open; anything else rolls back above.
        pdfcraft_render::check_pages(bytes.clone(), doc.password.as_deref(), doc.info.pages.len()).map_err(|e| EditError::Reopen(e.to_string()))?;
        let (touches_added, touches_marks) = Self::content_refresh_lists(edit);
        if touches_added || touches_marks {
            doc.marker_scan = OnceLock::new();
        }
        doc.info.file_size = bytes.len();
        let mut signatures = if doc.signatures.is_empty() { Vec::new() } else { signatures_of(&editor.cos, &bytes, &doc.trust, &doc.sig_cache) };
        doc.display = display_bytes(Some(editor), &bytes, &mut signatures, &doc.captions);
        doc.signatures = Arc::new(signatures);
        doc.renderer = RenderPool::new(doc.display.clone(), render_threads(), display_config(&doc.config));
        doc.bytes = bytes;
        doc.fonts_stale = true;
        Ok(())
    }

    /// Let go of the working file before the next one is written (gap 13). The working file is
    /// the original plus one appended revision, so on a 1 GiB file keeping the old one (in the
    /// working bytes, the display bytes and the renderer) while writing the new one held three
    /// copies at once; this keeps two. Until the refresh finishes, the working and display bytes
    /// are the original's (already held by the editor, so free) and the renderer draws nothing.
    /// A failed edit rolls back and refreshes again, which replaces all three; where a refresh
    /// still fails, [`Self::show_released`] draws the original rather than nothing. Save writes
    /// from the editor, never from these.
    pub(crate) fn release_working(doc: &mut Document) {
        let Some(original) = doc.editor.as_ref().map(|e| e.cos.bytes().clone()) else { return };
        // Dropping the pool stops its workers; each lets go of the file when it exits.
        doc.renderer = RenderPool::new_inline(Arc::new(Vec::new()), doc.config.clone());
        doc.display = original.clone();
        doc.bytes = original;
        // The page shows the original's own artwork again, so nothing counts as drawn, even if
        // the refresh that follows fails.
        if doc.signatures.iter().any(|s| s.verdict_shown) {
            for sig in Arc::make_mut(&mut doc.signatures) {
                sig.verdict_shown = false;
            }
        }
        #[cfg(test)]
        check_refresh_panic();
    }

    /// After a refresh failed: draw the display bytes it left (the original, once released),
    /// so the page still shows a document.
    pub(super) fn show_released(doc: &mut Document) {
        doc.renderer = RenderPool::new(doc.display.clone(), render_threads(), display_config(&doc.config));
    }

    /// Rebuild working bytes, inspection and renderer from the current edit state.
    pub(crate) fn refresh(doc: &mut Document) -> Result<(), EditError> {
        Self::refresh_with_indexes(doc, true, true, false)
    }

    /// [`Self::refresh`] after a full rewrite renumbered the objects: the user's layer choices
    /// follow their layers to the new numbers instead of being looked up by the old ones.
    pub(super) fn refresh_renumbered(doc: &mut Document) -> Result<(), EditError> {
        Self::refresh_with_indexes(doc, true, true, true)
    }

    /// Reinspect a link edit while preserving the page-content marker scan cache.
    fn refresh_links(doc: &mut Document) -> Result<(), EditError> {
        Self::refresh_with_indexes(doc, false, true, false)
    }

    fn refresh_with_indexes(doc: &mut Document, invalidate_markers: bool, invalidate_links: bool, renumbered: bool) -> Result<(), EditError> {
        #[cfg(test)]
        crate::record_full_refresh();
        // A full refresh may follow structural or annotation changes: cached appearances
        // may be stale, so they are rebuilt below.
        if let Some(editor) = doc.editor.as_mut() {
            editor.appearances.clear();
        }
        Self::release_working(doc);
        sync_xfa_state(doc);
        let Some(editor) = doc.editor.as_mut() else { return Ok(()) };
        let bytes = if editor.cos.is_modified() {
            Arc::new(write_incremental(&editor.cos, &SaveOptions::default()).map_err(|e| EditError::Write(e.to_string()))?)
        } else {
            editor.cos.bytes().clone()
        };
        let info = inspect(bytes.clone(), doc.password.as_deref()).map_err(|e| EditError::Reopen(e.to_string()))?;
        // Keep the user's layer choices where the layers still exist.
        let mut info = info;
        if renumbered {
            carry_renumbered_layer_choices(&doc.info.layers, &mut info.layers);
            // The renderer's overrides name the layers by their numbers too.
            if !doc.config.layers.is_empty() || info.layers.iter().any(|l| l.visible != l.initial) {
                doc.config.layers = Arc::new(info.layers.iter().map(|l| (l.id.0 as i32, l.id.1 as i32, l.visible)).collect());
            }
        } else {
            for l in &mut info.layers {
                if let Some(old) = doc.info.layers.iter().find(|o| o.id == l.id) {
                    l.visible = old.visible;
                }
            }
        }
        note_warnings(&mut info.warnings, &doc.xfa_warnings);
        // As in `build_document`: the inspection reads only `/Info`, so fields stated only in XMP
        // are filled in again after every full refresh.
        for (field, value) in info_fields(&mut info, &editor.cos) {
            if field.is_none() {
                *field = value;
            }
        }
        doc.info = info;
        doc.config.print_layers = print_preview_layers(Some(&editor.cos), &doc.info.layers);
        doc.fonts_stale = false;
        let mut form = pdfcraft_forms::fields(&editor.cos);
        xfa::mark_script_buttons(&editor.cos, &mut form);
        doc.form = Arc::new(form);
        if invalidate_markers {
            doc.marker_scan = OnceLock::new();
        }
        if invalidate_links {
            doc.links = OnceLock::new();
        }
        let mut signatures = signatures_of(&editor.cos, &bytes, &doc.trust, &doc.sig_cache);
        doc.display = display_bytes(Some(editor), &bytes, &mut signatures, &doc.captions);
        doc.signatures = Arc::new(signatures);
        doc.renderer = RenderPool::new(doc.display.clone(), render_threads(), display_config(&doc.config));
        doc.bytes = bytes;
        Ok(())
    }
}

/// The optional content groups `cos` lists as layers, in order (what the inspection reads: a group
/// listed twice is one layer, and one that is not a dictionary is none).
fn layer_ids(cos: &pdfcraft_cos::Document) -> Vec<(u32, u16)> {
    let props =
        cos.trailer().get(b"Root").map(|r| cos.resolve(r)).and_then(|r| r.as_dict().and_then(|r| r.get(b"OCProperties").map(|p| cos.resolve(p))));
    let groups = props.as_deref().and_then(|p| p.as_dict()).and_then(|p| p.get(b"OCGs").map(|g| cos.resolve(g)));
    let mut ids: Vec<(u32, u16)> = Vec::new();
    for group in groups.as_deref().and_then(|g| g.as_array()).into_iter().flatten() {
        let Some(id) = group.as_ref().map(|id| (id.num, id.generation)) else { continue };
        if cos.resolve(group).as_dict().is_some() && !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

/// Give `new`, the layers of a file whose objects were renumbered, the visibility the user chose on
/// `old`. The numbers say nothing across a rewrite (one may now belong to another layer), so each
/// layer is matched by name: the nth layer called so in `new` is the nth one called so in `old`
/// (the writer keeps the `/OCGs` order). A layer with no counterpart keeps the file's own default.
fn carry_renumbered_layer_choices(old: &[pdfcraft_render::Layer], new: &mut [pdfcraft_render::Layer]) {
    let mut seen: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for layer in new {
        let nth = seen.entry(layer.name.as_str()).or_insert(0);
        let counterpart = old.iter().filter(|o| o.name == layer.name).nth(*nth);
        *nth += 1;
        layer.visible = counterpart.map_or(layer.initial, |o| o.visible);
    }
}

/// Hand on what an edit's XFA scripts showed or asked for (`out`), and when one of them ran away,
/// turn the form's scripts off and say so.
fn take_xfa_output(doc: &mut Document, out: js::JsOutput, ran_away: bool) {
    doc.js_output.append(out);
    if ran_away {
        doc.xfa_template = None;
        doc.xfa_scripts_off = true;
        doc.js_output.errors.push(XFA_SCRIPTS_OFF.into());
    }
}

/// What `edit`, taking `prev` to `next`, wants said: never silent (app-agents.md rule 13).
fn edit_notices(edit: &Edit, prev: &pdfcraft_cos::Document, next: &pdfcraft_cos::Document) -> Vec<EditNotice> {
    // What it drew with `?` (a value or comment text its font can't draw, stored as typed).
    let mut notices: Vec<EditNotice> = if matches!(scope_of(edit), Scope::Form | Scope::Comments | Scope::Full) {
        guard(|| undrawn_notices(prev, next)).unwrap_or_default().into_iter().map(EditNotice::Undrawn).collect()
    } else {
        Vec::new()
    };
    // Pages whose own white backdrop Remove background couldn't turn back on.
    if matches!(edit, Edit::RemoveMarks { kind: MarkKind::Background }) {
        let pages = guard(|| pdfcraft_edit::backdrops_left_off(next)).unwrap_or_default();
        if !pages.is_empty() {
            notices.push(EditNotice::BackdropsLeftOff { pages });
        }
    }
    notices
}

#[cfg(test)]
mod editing_coverage_tests {
    use super::{Edit, EditError, Scope, Session, icon_changed};
    use pdfcraft_cos::{Document as Cos, Object};
    use std::sync::Arc;

    #[test]
    fn failed_refresh_preserves_the_undone_edit() {
        let mut s = Session::new();
        let id = s.open("rotate.pdf", None, Arc::new(crate::tests::fixture(1)), None).unwrap();
        let rotate = |degrees| Edit::RotatePages { pages: vec![0], degrees };
        s.apply(id, rotate(90)).unwrap();
        s.undo(id).unwrap();
        let original = s.get(id).unwrap().bytes.clone();

        for failures in [1, 2] {
            crate::panic_on_refresh(failures);
            assert_eq!(s.apply(id, rotate(180)), Err(EditError::Reopen("injected refresh panic".into())));
            let doc = s.get(id).unwrap();
            assert_eq!(doc.bytes, original);
            assert_eq!(doc.info.pages[0].rotation, 0);
            assert!(!doc.dirty);
            assert_eq!(s.undo(id), Err(EditError::NothingToUndo));
        }
        s.redo(id).unwrap();
        assert_eq!(s.get(id).unwrap().info.pages[0].rotation, 90);
    }

    #[test]
    fn icon_changed_handles_cycles_differences_and_budget() {
        let mut a = Cos::new_empty();
        let r1 = a.add(Object::Array(vec![Object::Int(1)]));
        let r2 = a.add(Object::Array(vec![Object::Ref(r1), Object::Ref(r1)]));
        let b = a.clone();
        let mut budget = 100;
        assert!(!icon_changed(&a, &b, r2, &mut budget));

        let mut zero_budget = 0;
        assert!(icon_changed(&a, &b, r2, &mut zero_budget));

        let mut c = a.clone();
        c.set(r1, Object::Array(vec![Object::Int(2)]));
        let mut budget = 100;
        assert!(icon_changed(&a, &c, r2, &mut budget));
    }

    #[test]
    fn refresh_scoped_handles_all_scopes() {
        let bytes = Arc::new(
            pdfcraft_testkit::Pdf::new()
                .obj("<< /Type /Catalog /Pages 2 0 R >>")
                .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>")
                .obj("<< /Type /Page /Parent 2 0 R >>")
                .build(),
        );
        let mut s = Session::new();
        let id = s.open("scope.pdf", None, bytes, None).unwrap();
        let doc = s.doc_mut(id).unwrap();
        for scope in [Scope::Metadata, Scope::Links, Scope::Content, Scope::Full] {
            assert!(Session::refresh_scoped(doc, scope).is_ok());
        }
    }

    /// The custom properties, and the warning that some are not listed, are the same after an edit
    /// as when the edited file opens.
    #[test]
    fn custom_properties_left_out_are_reported_alike_after_an_edit_and_on_opening() {
        let bytes = Arc::new(
            pdfcraft_testkit::Pdf::new()
                .obj("<< /Type /Catalog /Pages 2 0 R >>")
                .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>")
                .obj("<< /Type /Page /Parent 2 0 R >>")
                .build(),
        );
        let mut s = Session::new();
        let id = s.open("custom.pdf", None, bytes, None).unwrap();
        let set = |key: &str, value: &str| Edit::SetInfo { key: key.into(), value: value.into() };
        s.apply(id, set("Big", &"x".repeat(1 << 20))).unwrap();
        s.apply(id, set("Company", "Acme")).unwrap();
        let edited = s.get(id).unwrap();
        assert_eq!(edited.info.custom, [("Company".to_string(), "Acme".to_string())]);
        assert_eq!(edited.info.warnings, [pdfcraft_render::CUSTOM_INFO_LIMIT], "once, after two edits");

        let (custom, warnings, bytes) = (edited.info.custom.clone(), edited.info.warnings.clone(), edited.bytes.clone());
        let again = s.open("again.pdf", None, bytes, None).unwrap();
        let opened = &s.get(again).unwrap().info;
        assert_eq!((&opened.custom, &opened.warnings), (&custom, &warnings));

        s.apply(id, set("Big", "")).unwrap();
        let edited = s.get(id).unwrap();
        assert_eq!(edited.info.custom, custom);
        assert!(edited.info.warnings.is_empty(), "{:?}", edited.info.warnings);
    }

    #[test]
    fn icon_depth_poisoned_sync_batch_rename_xfa_reset_and_layer_ids_are_covered() {
        use super::{layer_ids, sync_script_history};

        // 129-level nested Array exhausts `icon_changed`'s recursion depth guard (`depth == 128`).
        let mut nested = Object::Int(1);
        for _ in 0..129 {
            nested = Object::Array(vec![nested]);
        }
        let mut a = Cos::new_empty();
        let root = a.add(nested);
        let b = a.clone();
        let mut budget = 10_000;
        assert!(icon_changed(&a, &b, root, &mut budget));

        // `layer_ids` skips non-dict and duplicate OCG entries.
        let mut ocg_doc = Cos::new_empty();
        let g1 = ocg_doc.add(Object::Dict(pdfcraft_cos::Dict::new()));
        let bad = ocg_doc.add(Object::Int(7));
        let mut props = pdfcraft_cos::Dict::new();
        props.set("OCGs", Object::Array(vec![Object::Ref(g1), Object::Ref(g1), Object::Ref(bad)]));
        let props_ref = ocg_doc.add(Object::Dict(props));
        let cat = ocg_doc.root().unwrap();
        ocg_doc.update_dict(cat, |d| d.set("OCProperties", Object::Ref(props_ref))).unwrap();
        assert_eq!(layer_ids(&ocg_doc), vec![(g1.num, g1.generation)]);

        // `Edit::Batch` wrapping `InsertPagesFrom` with colliding field names hits the fallback label arm.
        let form_pdf = Arc::new(
            pdfcraft_testkit::Pdf::new()
                .obj("<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] >> >>")
                .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>")
                .obj("<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>")
                .obj("<< /Type /Annot /Subtype /Widget /FT /Tx /T (dup) /Rect [10 10 80 30] /P 3 0 R >>")
                .build(),
        );
        let mut s = Session::new();
        let id = s.open("base.pdf", None, form_pdf.clone(), None).unwrap();
        s.apply(
            id,
            Edit::Batch {
                label: "Batch insert".into(),
                edits: vec![Edit::InsertPagesFrom {
                    at: 1,
                    name: "other.pdf".into(),
                    bytes: form_pdf,
                    pages: Some(vec![0]),
                    field_conflicts: crate::FieldConflicts::Rename,
                }],
            },
        )
        .unwrap();
        assert_eq!(s.get(id).unwrap().can_undo(), Some("Batch insert"));

        // XFA document: `SetInfo` skips XFA dataset sync (`Scope::Metadata`), and `ResetForm` triggers XFA reset collect.
        let xfa_bytes = Arc::new(pdfcraft_xfa::fixtures::shell(&pdfcraft_xfa::fixtures::scripted_template()));
        let xfa_id = s.open("xfa.pdf", None, xfa_bytes, None).unwrap();
        s.apply(xfa_id, Edit::SetInfo { key: "Title".into(), value: "Demo".into() }).unwrap();
        s.apply(xfa_id, Edit::ResetForm { names: None }).unwrap();

        // `sync_script_history` with a poisoned runtime lock, plus `adopt_keys` and `refresh` when `editor` is `None`.
        let rt = Arc::new(std::sync::Mutex::new(pdfcraft_js::session::ScriptSession::default()));
        let rt_clone = Arc::clone(&rt);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _guard = rt_clone.lock().unwrap();
            panic!("poison");
        }));
        let doc = s.doc_mut(id).unwrap();
        doc.js_runtime = rt;
        sync_script_history(doc, &a, &b);
        doc.editor = None;
        Session::adopt_keys(doc);
        assert!(Session::refresh(doc).is_ok());
    }

    #[test]
    fn xfa_relayout_failure_is_reported_as_write_error() {
        let mut s = Session::new();
        let xfa_bytes = Arc::new(pdfcraft_xfa::fixtures::shell(&pdfcraft_xfa::fixtures::scripted_template()));
        let xfa_id = s.open("xfa_relayout.pdf", None, xfa_bytes, None).unwrap();
        let qty_name = s.get(xfa_id).unwrap().form.iter().find(|f| f.name.contains("qty")).unwrap().name.clone();
        let xdoc = s.doc_mut(xfa_id).unwrap();
        xdoc.xfa_template = None;
        xdoc.xfa_scripts_off = true;
        let cos = &mut xdoc.editor.as_mut().unwrap().cos;
        let bad_tpl = cos.add(Object::Stream(pdfcraft_cos::Stream::flate(pdfcraft_cos::Dict::new(), b"<template><unclosed")));
        let ok_ds = cos.add(Object::Stream(pdfcraft_cos::Stream::flate(
            pdfcraft_cos::Dict::new(),
            b"<xfa:datasets xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\"><xfa:data><form/></xfa:data></xfa:datasets>",
        )));
        let root = cos.root().unwrap();
        let af_obj = cos.get(root).as_dict().unwrap().get(b"AcroForm").unwrap().clone();
        let mut af = cos.resolve(&af_obj).as_dict().unwrap().clone();
        af.set(
            b"XFA".to_vec(),
            Object::Array(vec![
                Object::String(pdfcraft_cos::PdfString::text("template")),
                Object::Ref(bad_tpl),
                Object::String(pdfcraft_cos::PdfString::text("datasets")),
                Object::Ref(ok_ds),
            ]),
        );
        cos.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(af))).unwrap();
        assert!(matches!(
            s.apply(xfa_id, Edit::SetFieldValue { name: qty_name, value: crate::FieldValue::Text("99".into()) }),
            Err(EditError::Write(_))
        ));
    }
}
