use std::fmt::Write as _;
use std::io::Write as _;

use sha2::{Digest, Sha256};

use super::commands::read;
use super::options::{AUDIT_OPTIONS, option_values, positional, validate_options};
use super::{Arc, CliError, PageRenderer, RenderConfig, RenderRequest, RequestKind, inspect, stdout_line};

struct BeforeAudit<'a> {
    file: &'a str,
    sha256: String,
    leaks: usize,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn parse_audit_report(args: &[String]) -> Result<bool, CliError> {
    let values = option_values("audit", args, AUDIT_OPTIONS, "--report")?;
    match values.as_slice() {
        [] => Ok(false),
        ["json"] => Ok(true),
        [_] => Err("audit: unsupported --report value; expected json".into()),
        _ => Err("audit: --report may only be supplied once".into()),
    }
}

fn parse_forbid_patterns(args: &[String]) -> Result<Vec<&str>, CliError> {
    let values = option_values("audit", args, AUDIT_OPTIONS, "--forbid")?;
    if values.iter().any(|v| v.trim().is_empty()) {
        return Err("audit: --forbid requires a non-empty substring".into());
    }
    Ok(values)
}

fn has_protected_audit_option(args: &[String]) -> bool {
    ["--report", "--forbid"].into_iter().any(|name| !matches!(option_values("audit", args, AUDIT_OPTIONS, name), Ok(v) if v.is_empty()))
}

fn first_option<'a>(args: &'a [String], name: &str) -> Result<Option<&'a str>, CliError> {
    Ok(option_values("audit", args, AUDIT_OPTIONS, name)?.into_iter().next())
}

fn redact_err(content_free: bool, raw: impl Into<String>, safe: &str) -> CliError {
    if content_free { safe.into() } else { raw.into().into() }
}

fn silent_panic_hook(_: &std::panic::PanicHookInfo<'_>) {}

fn install_silent_panic_hook() {
    std::panic::set_hook(Box::new(silent_panic_hook));
}

fn collect_page_texts<F>(expected_pages: usize, renderer_pages: usize, mut extract_page: F) -> Result<Vec<String>, CliError>
where
    F: FnMut(usize) -> (Option<(String, bool)>, Option<String>),
{
    if renderer_pages != expected_pages {
        return Err(format!("audit input: renderer opened {renderer_pages} of {expected_pages} pages").into());
    }
    let mut pages = Vec::with_capacity(renderer_pages);
    for page in 0..renderer_pages {
        match extract_page(page) {
            (_, Some(_)) => return Err(format!("audit input: page {} text extraction failed", page + 1).into()),
            (Some((_, true)), None) => return Err(format!("audit input: page {} text extraction was truncated", page + 1).into()),
            (Some((text, false)), None) => pages.push(text),
            (None, None) => return Err(format!("audit input: page {} returned no text payload", page + 1).into()),
        }
    }
    Ok(pages)
}

fn check_copy_allowed(permissions: Option<pdfcraft_cos::Permissions>, renderer_encrypted: bool) -> Result<(), CliError> {
    if permissions.is_some_and(|p| !p.copy()) || (renderer_encrypted && permissions.is_none()) {
        return Err("audit: the document's permissions don't allow copying its text; pass the owner password with --password to run --forbid".into());
    }
    Ok(())
}

fn extract_all_pages_text(
    bytes: Arc<Vec<u8>>,
    password: Option<&str>,
    permissions: Option<pdfcraft_cos::Permissions>,
) -> Result<Vec<String>, CliError> {
    let render_password = pdfcraft_engine::render_password_for(bytes.clone(), password);
    let info = inspect(bytes.clone(), render_password.as_deref()).map_err(|_| CliError::from("audit input: document inspection failed"))?;
    check_copy_allowed(permissions, info.encrypted)?;
    let mut renderer = PageRenderer::new(bytes, RenderConfig { password: render_password.as_deref().map(Arc::from), ..Default::default() });
    let renderer_pages = renderer.page_count();
    collect_page_texts(info.pages.len(), renderer_pages, |page| {
        let out = renderer.render(RenderRequest { page, kind: RequestKind::Text, tile: None, scale: 1.0, tag: 0, preview: false });
        let truncated = out.warnings.contains(&pdfcraft_render::RenderWarning::ContentTruncated);
        (out.text.map(|t| (t.plain_text(), t.truncated || truncated)), out.error)
    })
}

struct ForbidResult {
    hits: Vec<serde_json::Value>,
    matched_patterns: usize,
    unsearched: bool,
}

fn append_survivor_hits(hits: &mut Vec<serde_json::Value>, idx: usize, survivors: &pdfcraft_engine::RedactionSurvivors) {
    for s in &survivors.items {
        let mut entry = serde_json::json!({ "pattern_index": idx, "place": s.place.id() });
        if let Some(obj) = s.object {
            entry["object"] = format!("{} {}", obj.num, obj.generation).into();
        }
        if let Some(page) = s.page {
            entry["page"] = (page + 1).into();
        }
        hits.push(entry);
    }
    if survivors.more > 0 {
        hits.push(serde_json::json!({ "pattern_index": idx, "place": "more", "count": survivors.more }));
    }
}

/// Checks each forbidden substring against extracted page text, covered-text findings, unclipped
/// page content streams and non-page document objects without ever echoing the substring itself
/// in the returned JSON values.
fn check_forbidden(
    doc: &pdfcraft_cos::Document,
    bytes: Arc<Vec<u8>>,
    password: Option<&str>,
    report: &pdfcraft_audit::AuditReport,
    patterns: &[&str],
) -> Result<ForbidResult, CliError> {
    let permissions = doc.permissions();
    check_copy_allowed(permissions, false)?;
    let page_texts = extract_all_pages_text(bytes, password, permissions)?;
    let mut hits = Vec::new();
    let mut matched_patterns = 0usize;
    let mut unsearched = report.document_findings.iter().any(|f| matches!(f.kind, "earlier-revisions" | "image-pages-without-text"));
    for (idx, pat) in patterns.iter().enumerate() {
        let pages: Vec<usize> = page_texts.iter().enumerate().filter_map(|(p, t)| t.contains(pat).then_some(p + 1)).collect();
        let covered = report.page_findings.iter().filter(|f| f.covered_text.contains(pat)).count();
        let page_hit = !pages.is_empty() || covered > 0;
        if page_hit {
            hits.push(serde_json::json!({ "pattern_index": idx, "pages": pages, "covered_findings": covered }));
        }
        let surv = pdfcraft_engine::forbid_survivors(doc, pat);
        unsearched |= surv.unsearched;
        append_survivor_hits(&mut hits, idx, &surv);
        if page_hit || surv.refuses() {
            matched_patterns += 1;
        }
    }
    Ok(ForbidResult { hits, matched_patterns, unsearched })
}

fn audit_before<'a>(args: &'a [String], content_free: bool) -> Result<Option<BeforeAudit<'a>>, CliError> {
    let Some(original) = first_option(args, "--before")? else {
        return Ok(None);
    };
    let bytes = read(original).map_err(|e| redact_err(content_free, e, "audit --before: could not read file"))?;
    let sha256 = sha256_hex(&bytes);
    let before_pw = first_option(args, "--before-password")?;
    let doc = pdfcraft_cos::Document::open_with_password(bytes, before_pw)
        .map_err(|e| redact_err(content_free, format!("{original}: {e}"), "audit --before: could not open PDF"))?;
    let report = pdfcraft_audit::audit_document(&doc)
        .map_err(|e| redact_err(content_free, format!("{original}: {e}"), "audit --before: redaction audit failed"))?;
    Ok(Some(BeforeAudit { file: original, sha256, leaks: leaks(&report) }))
}

fn build_content_free_report(
    sha256: &str,
    report: &pdfcraft_audit::AuditReport,
    failures: usize,
    before: Option<&BeforeAudit<'_>>,
    forbid: Option<&ForbidResult>,
) -> Result<serde_json::Value, CliError> {
    let mut line: serde_json::Value = serde_json::from_str(&report.to_content_free_json()).map_err(|_| "audit: internal JSON error")?;
    let forbid_passed = forbid.is_none_or(|f| f.hits.is_empty() && !f.unsearched);
    line["sha256"] = sha256.into();
    line["leaks"] = failures.into();
    line["clean"] = (report.is_clean() && forbid_passed).into();
    if let Some(b) = before {
        line["before"] = serde_json::json!({ "sha256": b.sha256, "leaks": b.leaks });
    }
    if let Some(f) = forbid {
        line["forbid_passed"] = forbid_passed.into();
        line["forbidden_hits"] = serde_json::Value::Array(f.hits.clone());
        if f.unsearched {
            line["forbid_unsearched"] = true.into();
        }
    }
    Ok(line)
}

fn build_legacy_report(
    path: &str,
    bytes: Arc<Vec<u8>>,
    password: Option<&str>,
    report: pdfcraft_audit::AuditReport,
    failures: usize,
    before: Option<&BeforeAudit<'_>>,
) -> Result<serde_json::Value, CliError> {
    let info = if report.page_findings.is_empty() {
        None
    } else {
        let render_password = pdfcraft_engine::render_password_for(bytes.clone(), password);
        Some(inspect(bytes, render_password.as_deref()).map_err(|e| format!("{path}: {e}"))?)
    };
    let items: Vec<serde_json::Value> = report
        .page_findings
        .into_iter()
        .map(|f| {
            let rect = f.rect.map(|v| v as f32);
            serde_json::json!({
                "page": f.page + 1,
                "kind": f.kind.id(),
                "rect": info.as_ref().map_or(rect, |i| pdfcraft_automation::view_rect(i, f.page, rect)),
                "covered_text": f.covered_text,
            })
        })
        .collect();
    let document: Vec<_> = report.document_findings.iter().map(|f| serde_json::json!({ "kind": f.kind, "count": f.count })).collect();
    let mut line =
        serde_json::json!({ "file": path, "findings": items, "count": items.len(), "document_findings": document, "document_count": document.len() });
    if let Some(b) = before {
        line["leaks"] = failures.into();
        line["before"] = serde_json::json!({ "file": b.file, "leaks": b.leaks });
    }
    Ok(line)
}

/// Print redaction audit findings as JSON. Fail on covered text, unapplied marks, text in unreferenced
/// streams, forbidden substrings, unchecked image pages or audit errors.
pub(crate) fn audit(args: &[String]) -> Result<(), CliError> {
    let protected = has_protected_audit_option(args);
    validate_options("audit", args, AUDIT_OPTIONS).map_err(|e| redact_err(protected, e.to_string(), "audit: unknown or invalid option"))?;
    let report_json = parse_audit_report(args)?;
    let forbid_patterns = parse_forbid_patterns(args)?;
    let content_free = report_json || !forbid_patterns.is_empty();
    if content_free {
        install_silent_panic_hook();
    }
    let path = *positional(args, AUDIT_OPTIONS).first().ok_or("audit: missing file")?;
    let bytes = read(path).map_err(|e| redact_err(content_free, e, "audit input: could not read file"))?;
    let sha256 = sha256_hex(&bytes);
    let password = first_option(args, "--password")?;
    let doc = pdfcraft_cos::Document::open_with_password(bytes.clone(), password)
        .map_err(|e| redact_err(content_free, format!("{path}: {e}"), "audit input: could not open PDF"))?;
    let report =
        pdfcraft_audit::audit_document(&doc).map_err(|e| redact_err(content_free, format!("{path}: {e}"), "audit input: redaction audit failed"))?;
    let before = audit_before(args, content_free)?;
    let failures = leaks(&report);
    let forbid_result =
        if forbid_patterns.is_empty() { None } else { Some(check_forbidden(&doc, bytes.clone(), password, &report, &forbid_patterns)?) };
    let forbid_count = forbid_result.as_ref().map_or(0, |f| f.matched_patterns);
    let forbid_unsearched = forbid_result.as_ref().is_some_and(|f| f.unsearched);
    let unchecked = report.document_findings.iter().find(|f| f.kind == "image-pages-without-text").map_or(0, |f| f.count);
    let mut line = if content_free {
        build_content_free_report(&sha256, &report, failures, before.as_ref(), forbid_result.as_ref())?
    } else {
        build_legacy_report(path, bytes, password, report, failures, before.as_ref())?
    };
    // "clean" includes document warnings such as metadata. Report the text check separately.
    line["text_check"] = if failures > 0 || forbid_count > 0 {
        "potential_leak"
    } else if unchecked > 0 || forbid_unsearched {
        "not_checked"
    } else {
        "no_leak_found"
    }
    .into();
    let write_res = stdout_line(format_args!("{line}"));
    if let Some(b) = before {
        let _ = writeln!(std::io::stderr().lock(), "leaks: {} before -> {failures} after", b.leaks);
    }
    if failures > 0 {
        return Err(format!("audit: {failures} potential redaction leak finding(s)").into());
    }
    if forbid_count > 0 {
        return Err(format!("audit: {forbid_count} forbidden text pattern(s) matched").into());
    }
    if unchecked > 0 {
        return Err(format!("audit: {unchecked} image page(s) without extractable text could not be checked").into());
    }
    if forbid_unsearched {
        return Err("audit: document could not be searched in full for forbidden text".into());
    }
    write_res
}

/// The findings that fail the audit: covered text, text hidden under white, unapplied marks, and
/// text in a stream nothing refers to, which is still in the file as covered text is.
fn leaks(report: &pdfcraft_audit::AuditReport) -> usize {
    use pdfcraft_audit::FindingKind::{CoveredText, HiddenUnderWhite, UnappliedMark};
    let unreferenced = report.document_findings.iter().filter(|f| f.kind == "unreferenced-text").map(|f| f.count).sum::<usize>();
    report.page_findings.iter().filter(|f| matches!(f.kind, CoveredText | HiddenUnderWhite | UnappliedMark)).count() + unreferenced
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    #[test]
    fn sha256_hex_matches_known_vectors() {
        assert_eq!(sha256_hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn collect_page_texts_fails_closed_on_incomplete_pages_errors_or_missing_payload() {
        let page_ok = |p| (Some((format!("page {}", p + 1), false)), None);
        let ok = collect_page_texts(2, 2, page_ok).unwrap();
        assert_eq!(ok, vec!["page 1", "page 2"]);

        let partial = collect_page_texts(2, 1, page_ok).unwrap_err().to_string();
        assert_eq!(partial, "audit input: renderer opened 1 of 2 pages");

        let zero = collect_page_texts(2, 0, page_ok).unwrap_err().to_string();
        assert_eq!(zero, "audit input: renderer opened 0 of 2 pages");

        let failed = collect_page_texts(2, 2, |p| {
            if p == 1 { (Some(("partial".into(), false)), Some("corrupt stream".into())) } else { (Some(("ok".into(), false)), None) }
        })
        .unwrap_err()
        .to_string();
        assert_eq!(failed, "audit input: page 2 text extraction failed");

        let truncated = collect_page_texts(1, 1, |_| (Some(("cut".into(), true)), None)).unwrap_err().to_string();
        assert_eq!(truncated, "audit input: page 1 text extraction was truncated");

        let missing = collect_page_texts(1, 1, |_| (None, None)).unwrap_err().to_string();
        assert_eq!(missing, "audit input: page 1 returned no text payload");
    }

    #[test]
    fn silent_panic_hook_swallows_caught_panic_without_printing() {
        const ENV: &str = "PDFCRAFT_TEST_SILENT_PANIC_HOOK";
        if std::env::var_os(ENV).is_some() {
            install_silent_panic_hook();
            assert!(std::panic::catch_unwind(|| panic!("TOP SECRET")).is_err());
            return;
        }
        let exe = std::env::current_exe().unwrap();
        let out = Command::new(exe)
            .env(ENV, "1")
            .args(["--exact", "audit::tests::silent_panic_hook_swallows_caught_panic_without_printing", "--nocapture"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert!(out.stderr.is_empty(), "expected silent stderr, got: {}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn append_survivor_hits_formats_objects_pages_and_overflow() {
        let surv = pdfcraft_engine::RedactionSurvivors {
            items: vec![
                pdfcraft_engine::RedactionSurvivor {
                    place: pdfcraft_engine::RedactionPlace::Comment,
                    object: Some(pdfcraft_cos::ObjRef::new(9, 0)),
                    page: Some(1),
                    nth: None,
                },
                pdfcraft_engine::RedactionSurvivor { place: pdfcraft_engine::RedactionPlace::Info, object: None, page: None, nth: None },
            ],
            more: 3,
            unsearched: false,
        };
        let mut hits = Vec::new();
        append_survivor_hits(&mut hits, 2, &surv);
        assert_eq!(
            hits,
            vec![
                serde_json::json!({ "pattern_index": 2, "place": "comment", "object": "9 0", "page": 2 }),
                serde_json::json!({ "pattern_index": 2, "place": "info" }),
                serde_json::json!({ "pattern_index": 2, "place": "more", "count": 3 }),
            ]
        );
    }

    #[test]
    fn check_copy_allowed_blocks_restricted_and_unknown_encryption() {
        let mut doc = pdfcraft_cos::Document::open(Arc::new(crate::check::tests::tiny_pdf_bytes())).unwrap();
        assert!(check_copy_allowed(None, false).is_ok());
        assert!(check_copy_allowed(None, true).is_err());

        doc.set_encryption_legacy(&pdfcraft_cos::NewEncryption {
            algorithm: pdfcraft_cos::Algorithm::Aes256,
            user_password: "user",
            owner_password: "owner",
            permissions: 0,
            encrypt_metadata: true,
            seed: [1; 32],
        })
        .unwrap();
        let no_copy =
            pdfcraft_cos::Document::open_with_password(Arc::new(pdfcraft_cos::write_full(&doc, &Default::default()).unwrap()), Some("user"))
                .unwrap()
                .permissions();
        assert!(check_copy_allowed(no_copy, true).is_err());

        let owner_copy =
            pdfcraft_cos::Document::open_with_password(Arc::new(pdfcraft_cos::write_full(&doc, &Default::default()).unwrap()), Some("owner"))
                .unwrap()
                .permissions();
        assert!(check_copy_allowed(owner_copy, true).is_ok());
    }

    #[test]
    fn build_content_free_report_marks_unsearched_forbid_as_failed() {
        let report = pdfcraft_audit::AuditReport { page_findings: Vec::new(), document_findings: Vec::new() };
        let forbid = ForbidResult { hits: Vec::new(), matched_patterns: 0, unsearched: true };
        let line = build_content_free_report("abc", &report, 0, None, Some(&forbid)).unwrap();
        assert_eq!(line["forbid_passed"], false);
        assert_eq!(line["clean"], false);
        assert_eq!(line["forbid_unsearched"], true);
    }

    #[test]
    fn check_forbidden_reports_covered_finding_without_page_text_match() {
        let bytes = Arc::new(crate::check::tests::tiny_pdf_bytes());
        let doc = pdfcraft_cos::Document::open(bytes.clone()).unwrap();
        let report = pdfcraft_audit::AuditReport {
            page_findings: vec![pdfcraft_audit::AuditFinding {
                page: 0,
                kind: pdfcraft_audit::FindingKind::CoveredText,
                rect: [0.0; 4],
                covered_text: "TOP SECRET".into(),
            }],
            document_findings: Vec::new(),
        };
        let res = check_forbidden(&doc, bytes, None, &report, &["TOP SECRET"]).unwrap();
        assert_eq!(res.matched_patterns, 1);
        assert_eq!(res.hits, vec![serde_json::json!({ "pattern_index": 0, "pages": [], "covered_findings": 1 })]);
    }
}
