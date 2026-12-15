use std::fmt::Write as _;

use sha2::{Digest, Sha256};

use super::commands::{parse_dpi, read};
use super::options::{AUDIT_OPTIONS, CHECK_ONE_OPTIONS, CHECK_OPTIONS, flag, option_values, positional, validate_options};
use super::{
    Arc, CliError, Command, Duration, Instant, PageRenderer, Path, PathBuf, RenderConfig, RenderRequest, RequestKind, Stdio, inspect, stdout_line,
};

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
    if values.iter().any(|v| v.is_empty()) {
        return Err("audit: --forbid requires a non-empty substring".into());
    }
    Ok(values)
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

fn extract_all_pages_text(bytes: Arc<Vec<u8>>, password: Option<&str>) -> Result<Vec<String>, CliError> {
    let render_password = pdfcraft_engine::render_password_for(bytes.clone(), password);
    let info = inspect(bytes.clone(), render_password.as_deref()).map_err(|_| CliError::from("audit input: document inspection failed"))?;
    let mut renderer = PageRenderer::new(bytes, RenderConfig { password: render_password.as_deref().map(Arc::from), ..Default::default() });
    let renderer_pages = renderer.page_count();
    collect_page_texts(info.pages.len(), renderer_pages, |page| {
        let out = renderer.render(RenderRequest { page, kind: RequestKind::Text, tile: None, scale: 1.0, tag: 0, preview: false });
        let truncated = out.warnings.contains(&pdfcraft_render::RenderWarning::ContentTruncated);
        (out.text.map(|t| (t.plain_text(), t.truncated || truncated)), out.error)
    })
}

/// Checks each forbidden substring against extracted page text and covered-text findings without
/// ever echoing the substring itself in the returned JSON values.
fn check_forbidden(
    bytes: Arc<Vec<u8>>,
    password: Option<&str>,
    report: &pdfcraft_audit::AuditReport,
    patterns: &[&str],
) -> Result<Vec<serde_json::Value>, CliError> {
    let page_texts = extract_all_pages_text(bytes, password)?;
    let mut hits = Vec::new();
    for (idx, pat) in patterns.iter().enumerate() {
        let pages: Vec<usize> = page_texts.iter().enumerate().filter_map(|(p, t)| t.contains(pat).then_some(p + 1)).collect();
        let covered = report.page_findings.iter().filter(|f| f.covered_text.contains(pat)).count();
        if !pages.is_empty() || covered > 0 {
            hits.push(serde_json::json!({ "pattern_index": idx, "pages": pages, "covered_findings": covered }));
        }
    }
    Ok(hits)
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
    forbid_hits: Option<&[serde_json::Value]>,
) -> Result<serde_json::Value, CliError> {
    let mut line: serde_json::Value = serde_json::from_str(&report.to_content_free_json()).map_err(|_| "audit: internal JSON error")?;
    let forbid_passed = forbid_hits.is_none_or(<[serde_json::Value]>::is_empty);
    line["sha256"] = sha256.into();
    line["leaks"] = failures.into();
    line["clean"] = (report.is_clean() && forbid_passed).into();
    if let Some(b) = before {
        line["before"] = serde_json::json!({ "sha256": b.sha256, "leaks": b.leaks });
    }
    if let Some(hits) = forbid_hits {
        line["forbid_passed"] = forbid_passed.into();
        line["forbidden_hits"] = serde_json::Value::Array(hits.to_vec());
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
/// streams, forbidden substrings, or audit errors.
pub(crate) fn audit(args: &[String]) -> Result<(), CliError> {
    let protected = args.iter().any(|a| a == "--report" || a == "--forbid");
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
    let forbid_hits = if forbid_patterns.is_empty() { None } else { Some(check_forbidden(bytes.clone(), password, &report, &forbid_patterns)?) };
    let line = if content_free {
        build_content_free_report(&sha256, &report, failures, before.as_ref(), forbid_hits.as_deref())?
    } else {
        build_legacy_report(path, bytes, password, report, failures, before.as_ref())?
    };
    println!("{line}");
    if let Some(b) = before {
        eprintln!("leaks: {} before -> {failures} after", b.leaks);
    }
    let forbid_count = forbid_hits.as_ref().map_or(0, Vec::len);
    if failures > 0 {
        return Err(format!("audit: {failures} potential redaction leak finding(s)").into());
    }
    if forbid_count > 0 {
        return Err(format!("audit: {forbid_count} forbidden text pattern(s) matched").into());
    }
    Ok(())
}

/// The findings that fail the audit: covered text, text hidden under white, unapplied marks, and
/// text in a stream nothing refers to, which is still in the file as covered text is.
fn leaks(report: &pdfcraft_audit::AuditReport) -> usize {
    use pdfcraft_audit::FindingKind::{CoveredText, HiddenUnderWhite, UnappliedMark};
    let unreferenced = report.document_findings.iter().filter(|f| f.kind == "unreferenced-text").map(|f| f.count).sum::<usize>();
    report.page_findings.iter().filter(|f| matches!(f.kind, CoveredText | HiddenUnderWhite | UnappliedMark)).count() + unreferenced
}

/// Child-process body for `check`: prints one JSON line.
pub(crate) fn check_one(args: &[String]) -> Result<(), CliError> {
    validate_options("check-one", args, CHECK_ONE_OPTIONS)?;
    let path = *positional(args, CHECK_ONE_OPTIONS).first().ok_or("check-one: missing file")?;
    let dpi = parse_dpi(flag(args, "--dpi").unwrap_or("36"))?;
    let start = Instant::now();
    // A file that can't be read (past the input cap, say) is this file's record, not a crash of the child.
    let bytes = match read(path) {
        Ok(bytes) => bytes,
        Err(e) => {
            let status = if e.contains("larger than") { "input-too-large" } else { "read-error" };
            let line = serde_json::json!({ "file": path, "status": status, "pages": 0, "failed_pages": 0, "warnings": 0,
                "ms": start.elapsed().as_millis() as u64, "detail": e.chars().take(400).collect::<String>() });
            stdout_line(format_args!("{line}"))?;
            // (the record is the answer `check` reads; the error and exit status are for a direct run)
            return Err(e.into());
        }
    };
    // The renderer authenticates on its own and would open a file whose Document Open password is
    // withheld when its empty owner password works (#603): the object layer answers first.
    let locked = pdfcraft_cos::Document::open_with_password(bytes.clone(), None).err().filter(|e| matches!(e, pdfcraft_cos::CosError::NeedsPassword));
    let opened = match locked {
        Some(e) => Err(e.to_string()),
        None => inspect(bytes.clone(), None).map_err(|e| e.to_string()),
    };
    let (status, pages, failed, detail, warnings) = match opened {
        Err(e) => (format!("open-error:{}", short(&e)), 0, 0, e, 0),
        Ok(info) => {
            let mut r = PageRenderer::new(bytes, RenderConfig::default());
            let mut failed = Vec::new();
            for i in 0..info.pages.len().min(500) {
                let p = r.render(RenderRequest { page: i, kind: RequestKind::Pixels, tile: None, scale: dpi / 72.0, tag: 0, preview: false });
                if let Some(e) = r.render(RenderRequest { page: i, kind: RequestKind::Text, tile: None, scale: 1.0, tag: 0, preview: false }).error {
                    failed.push(format!("p{} text: {e}", i + 1));
                }
                if let Some(e) = p.error {
                    failed.push(format!("p{}: {e}", i + 1));
                }
            }
            let status = if failed.is_empty() { "ok".to_string() } else { "page-errors".to_string() };
            (status, info.pages.len(), failed.len(), failed.join(" | "), info.warnings.len())
        }
    };
    // `--edit` (fuzzing): also run our own object layer end to end, with no panic safety net,
    // so a panic in cos shows up as a crash of this process.
    if args.iter().any(|a| a == "--edit") {
        edit_round_trip(&read(path)?);
    }
    let line = serde_json::json!({ "file": path, "status": status, "pages": pages, "failed_pages": failed, "warnings": warnings,
        "ms": start.elapsed().as_millis() as u64, "detail": detail.chars().take(400).collect::<String>() });
    stdout_line(format_args!("{line}"))?;
    Ok(())
}

/// Open with cos, touch every object, edit the catalog, save incrementally and in full (both
/// output styles), and reopen each result. Errors are fine; panics, hangs and aborts are bugs.
fn edit_round_trip(bytes: &[u8]) {
    use pdfcraft_cos::{DecodeBudget, Document, Object, SaveOptions, write_full, write_incremental};
    let Ok(mut doc) = Document::open(Arc::new(bytes.to_vec())) else { return };
    // One allowance for every stream, charged for what each decode did (failed ones too), so
    // many small bombs can't each inflate to the per-stream limit.
    let mut budget = DecodeBudget::page();
    for num in doc.object_numbers().into_iter().take(20_000) {
        if budget.exhausted() {
            break;
        }
        if let Ok(o) = doc.try_get(num)
            && let Object::Stream(s) = &*o
        {
            let _ = budget.decode(s);
        }
    }
    if let Some(root) = doc.root() {
        let _ = doc.update_dict(root, |d| d.set(b"PdfCraftFuzz".to_vec(), Object::Bool(true)));
    }
    let classic = SaveOptions { object_streams: false, ..SaveOptions::default() };
    for out in [write_incremental(&doc, &SaveOptions::default()), write_full(&doc, &SaveOptions::default()), write_full(&doc, &classic)]
        .into_iter()
        .flatten()
    {
        if let Ok(again) = Document::open(Arc::new(out)) {
            let _ = again.root().map(|r| again.get(r));
        }
    }
}

fn short(s: &str) -> String {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).take(4).collect::<Vec<_>>().join("-").to_lowercase()
}

fn collect(paths: &[&str]) -> Vec<PathBuf> {
    collect_with(paths, |p| std::fs::read_dir(p).map(|rd| rd.flatten().map(|e| e.path()).collect()))
}

fn collect_with<F>(paths: &[&str], mut read_dir: F) -> Vec<PathBuf>
where
    F: FnMut(&Path) -> std::io::Result<Vec<PathBuf>>,
{
    let mut out = Vec::new();
    let mut stack: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
    let mut visited = std::collections::HashSet::new();
    while let Some(p) = stack.pop() {
        if p.is_dir() {
            // Directory aliases and symlink cycles must not scan the same tree repeatedly.
            let identity = match p.canonicalize() {
                Ok(identity) => identity,
                Err(error) => {
                    eprintln!("{}: could not resolve directory: {error}", p.display().to_string().escape_debug());
                    continue;
                }
            };
            if !visited.insert(identity) {
                continue;
            }
            if let Ok(entries) = read_dir(&p) {
                stack.extend(entries);
            }
        } else if p.extension().and_then(std::ffi::OsStr::to_str).is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
            out.push(p);
        }
    }
    out.sort();
    out
}

pub(crate) fn check(args: &[String]) -> Result<(), CliError> {
    validate_options("check", args, CHECK_OPTIONS)?;
    // Every option is checked before the inputs are scanned, so a bad value is one message,
    // not one problem per file: a zero timeout used to make every file time out, and a bad
    // dpi used to reach each child, which printed nothing and was reported as a crash.
    let timeout_value = flag(args, "--timeout").unwrap_or("20");
    let timeout = Duration::from_secs(
        timeout_value
            .parse::<u64>()
            .ok()
            .filter(|secs| *secs > 0)
            .ok_or_else(|| format!("bad --timeout: expected a positive whole number of seconds, got {timeout_value:?}"))?,
    );
    let dpi = flag(args, "--dpi").unwrap_or("36").to_string();
    parse_dpi(&dpi)?;
    let files = collect(&positional(args, CHECK_OPTIONS));
    if files.is_empty() {
        return Err("check: no PDF files found".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut results = Vec::new();
    let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
    for (n, f) in files.iter().enumerate() {
        let r = run_child(&exe, f, &dpi, timeout);
        let status = r["status"].as_str().unwrap_or("?").to_string();
        *counts.entry(status.split(':').next().unwrap_or("?").to_string()).or_default() += 1;
        if status != "ok" {
            // One record per line: a file name or detail with a line break or a terminal control in
            // it is written escaped, so it can't forge another record (the JSON report keeps both).
            let detail: String = r["detail"].as_str().unwrap_or("").chars().take(160).collect();
            eprintln!(
                "[{}/{}] {:<28} {}  {}",
                n + 1,
                files.len(),
                status.escape_debug().to_string(),
                f.display().to_string().escape_debug(),
                detail.escape_debug()
            );
        }
        results.push(r);
    }
    eprintln!("\nchecked {} files: {:?}", files.len(), counts);
    if let Some(out) = flag(args, "--json") {
        std::fs::write(out, serde_json::to_string_pretty(&results).unwrap_or_default()).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn run_child(exe: &Path, file: &Path, dpi: &str, timeout: Duration) -> serde_json::Value {
    let file_s = file.to_string_lossy().to_string();
    let child = Command::new(exe).args(["check-one", &file_s, "--dpi", dpi]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return serde_json::json!({ "file": file_s, "status": "harness-error", "detail": e.to_string() }),
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut out = String::new();
                if let Some(mut so) = child.stdout.take() {
                    use std::io::Read;
                    let _ = so.read_to_string(&mut out);
                }
                return match serde_json::from_str::<serde_json::Value>(out.trim()) {
                    Ok(v) => v,
                    Err(_) => serde_json::json!({ "file": file_s, "status": "crash", "detail": format!("child exited with {status}") }),
                };
            }
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return serde_json::json!({ "file": file_s, "status": "timeout", "detail": format!("exceeded {}s", timeout.as_secs()) });
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return serde_json::json!({ "file": file_s, "status": "harness-error", "detail": e.to_string() }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-page PDF with a content stream, its cross-reference table at the right offsets.
    fn tiny_pdf() -> Vec<u8> {
        let content = "0 0 10 10 re f";
        let bodies = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 20 20] /Contents 4 0 R >>".to_string(),
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
        ];
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in bodies.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", bodies.len() + 1).as_bytes());
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer << /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", bodies.len() + 1).as_bytes());
        out
    }

    /// `--edit` runs the object layer end to end on a file that opens and on one that doesn't,
    /// and leaves the file itself as it was.
    #[test]
    fn check_one_with_edit_round_trips_without_changing_the_file() {
        let dir = tempfile::tempdir().unwrap();
        for (name, bytes) in [("tiny.pdf", tiny_pdf()), ("junk.pdf", b"not a pdf".to_vec())] {
            let path = dir.path().join(name);
            std::fs::write(&path, &bytes).unwrap();
            let path_s = path.to_string_lossy().into_owned();
            check_one(&[path_s, "--edit".to_string()]).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "{name}");
        }
    }

    /// Only `.pdf` files, in any case, are collected from a folder tree, and a tree with none is
    /// refused before any child runs.
    #[test]
    fn collect_takes_only_pdfs_and_check_refuses_a_tree_without_any() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        for name in ["a.PDF", "notes.txt", "sub/c.pdf"] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        let root = dir.path().to_string_lossy().into_owned();
        assert_eq!(collect(&[root.as_str()]), [dir.path().join("a.PDF"), dir.path().join("sub").join("c.pdf")]);
        let empty = tempfile::tempdir().unwrap();
        let err = check(&[empty.path().to_string_lossy().into_owned()]).expect_err("no PDFs");
        assert_eq!(err.to_string(), "check: no PDF files found");
    }

    #[test]
    fn a_child_that_cannot_start_is_a_harness_error() {
        let dir = tempfile::tempdir().unwrap();
        let r = run_child(&dir.path().join("missing"), Path::new("a.pdf"), "36", Duration::from_secs(5));
        assert_eq!((r["file"].as_str(), r["status"].as_str()), (Some("a.pdf"), Some("harness-error")));
    }

    /// A child that exits without a record is a crash, one that runs past the timeout is ended,
    /// and the record a child prints is passed on as it is.
    #[cfg(unix)]
    #[test]
    fn a_child_without_a_record_is_a_crash_and_one_that_hangs_times_out() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let fake = |name: &str, body: &str| {
            let p = dir.path().join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let file = Path::new("a.pdf");
        let r = run_child(&fake("crash", "echo not a record; exit 3"), file, "36", Duration::from_secs(20));
        assert_eq!((r["status"].as_str(), r["detail"].as_str()), (Some("crash"), Some("child exited with exit status: 3")));
        let started = Instant::now();
        let r = run_child(&fake("hang", "sleep 30"), file, "36", Duration::from_secs(1));
        assert_eq!((r["status"].as_str(), r["detail"].as_str()), (Some("timeout"), Some("exceeded 1s")));
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
        let r = run_child(&fake("record", r#"echo '{"file": "a.pdf", "status": "ok"}'"#), file, "36", Duration::from_secs(20));
        assert_eq!(r, serde_json::json!({ "file": "a.pdf", "status": "ok" }));
    }

    #[test]
    fn edit_round_trip_handles_pdf_without_root() {
        let bytes = b"%PDF-1.7\n1 0 obj\n<< /Type /Pages /Kids [] /Count 0 >>\nendobj\nxref\n0 2\n0000000000 65535 f \n0000000009 00000 n \ntrailer\n<< /Size 2 >>\nstartxref\n64\n%%EOF\n";
        edit_round_trip(bytes);
    }

    #[test]
    fn collect_skips_unreadable_directory() {
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        let hidden = locked.join("hidden.pdf");
        std::fs::write(&hidden, b"%PDF-1.7\n").unwrap();
        let found = collect_with(&[locked.to_string_lossy().as_ref()], |_| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied)));
        assert!(found.is_empty());
        assert_eq!(collect(&[locked.to_string_lossy().as_ref()]), [hidden]);
    }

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
        let prev = std::panic::take_hook();
        install_silent_panic_hook();
        let caught = std::panic::catch_unwind(|| panic!("TOP SECRET"));
        std::panic::set_hook(prev);
        assert!(caught.is_err());
    }
}
