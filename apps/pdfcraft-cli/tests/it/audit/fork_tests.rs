// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use std::fmt::Write as _;

use sha2::{Digest, Sha256};

use super::*;

fn sha256_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(64);
    for b in Sha256::digest(bytes) {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Text whited out under an opaque white box is still in the file: `hidden-under-white` fails
/// the audit as covered text does.
#[test]
fn text_hidden_under_white_fails_the_cli_audit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("white.pdf");
    std::fs::write(&path, fixture("BT /F1 24 Tf 100 700 Td (TOP SECRET) Tj ET\n1 g\n90 688 220 32 re f", "", "")).unwrap();

    let out = Command::new(BIN).arg("audit").arg(&path).output().unwrap();
    assert!(!out.status.success(), "text under white must fail the audit");
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["count"], 2, "{report}");
    assert!(report["findings"].as_array().unwrap().iter().all(|f| f["kind"] == "hidden-under-white"), "{report}");
}

/// Text under a black box on both pages: 2 covered-text findings.
const COVERED: &str = "BT /F1 24 Tf 100 700 Td (TOP SECRET) Tj ET\n0 g\n90 688 220 32 re f";
/// The same pages with the text gone and the box kept.
const REDACTED: &str = "0 g\n90 688 220 32 re f";

/// `--before` counts the original's leaks too: the JSON line carries both counts, stderr says
/// `leaks: N before -> M after`, and the exit status still follows the file audited.
#[test]
fn audit_before_reports_the_leaks_the_redaction_took_out() {
    let dir = tempfile::tempdir().unwrap();
    let (original, redacted) = (dir.path().join("original.pdf"), dir.path().join("redacted.pdf"));
    std::fs::write(&original, fixture(COVERED, "", "")).unwrap();
    std::fs::write(&redacted, fixture(REDACTED, "", "")).unwrap();

    let out = Command::new(BIN).arg("audit").arg(&redacted).arg("--before").arg(&original).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((report["leaks"].clone(), report["before"]["leaks"].clone()), (0.into(), 2.into()), "{report}");
    assert_eq!(report["before"]["file"], original.to_str().unwrap(), "{report}");
    assert_eq!(String::from_utf8_lossy(&out.stderr).trim(), "leaks: 2 before -> 0 after");

    // Audited the other way round, the file still leaks: the audit fails and says so.
    let out = Command::new(BIN).arg("audit").arg(&original).arg("--before").arg(&redacted).output().unwrap();
    assert!(!out.status.success());
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((report["leaks"].clone(), report["before"]["leaks"].clone()), (2.into(), 0.into()), "{report}");
    assert!(String::from_utf8_lossy(&out.stderr).starts_with("leaks: 0 before -> 2 after\n"), "{}", String::from_utf8_lossy(&out.stderr));

    // Without --before the line is as it was.
    let out = Command::new(BIN).arg("audit").arg(&redacted).output().unwrap();
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(report.get("leaks").is_none() && report.get("before").is_none(), "{report}");
    assert!(out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// An encrypted original opens with `--before-password`, not `--password`; without it, or with
/// the wrong one, the audit fails naming the original and prints no JSON.
#[test]
fn audit_before_opens_an_encrypted_original_with_its_own_password() {
    let dir = tempfile::tempdir().unwrap();
    let (original, redacted) = (dir.path().join("original.pdf"), dir.path().join("redacted.pdf"));
    let mut doc = pdfcraft_cos::Document::open(std::sync::Arc::new(fixture(COVERED, "", ""))).unwrap();
    doc.set_encryption_legacy(&pdfcraft_cos::NewEncryption {
        algorithm: pdfcraft_cos::Algorithm::Aes256,
        user_password: "user",
        owner_password: "owner",
        permissions: 0,
        encrypt_metadata: true,
        seed: [3; 32],
    })
    .unwrap();
    std::fs::write(&original, pdfcraft_cos::write_full(&doc, &Default::default()).unwrap()).unwrap();
    std::fs::write(&redacted, fixture(REDACTED, "", "")).unwrap();

    let cases: [&[&str]; 3] = [&[], &["--before-password", "wrong"], &["--password", "user"]];
    for extra in cases {
        let out = Command::new(BIN).arg("audit").arg(&redacted).arg("--before").arg(&original).args(extra).output().unwrap();
        assert!(!out.status.success(), "{extra:?}");
        assert!(out.stdout.is_empty(), "{extra:?}: {}", String::from_utf8_lossy(&out.stdout));
        assert!(String::from_utf8_lossy(&out.stderr).contains("original.pdf"), "{extra:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    let out = Command::new(BIN).arg("audit").arg(&redacted).arg("--before").arg(&original).args(["--before-password", "user"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((report["leaks"].clone(), report["before"]["leaks"].clone()), (0.into(), 2.into()), "{report}");
}

/// An original that can't be read is an error, not a count of 0.
#[test]
fn audit_before_fails_on_an_unreadable_original() {
    let dir = tempfile::tempdir().unwrap();
    let redacted = dir.path().join("redacted.pdf");
    std::fs::write(&redacted, fixture(REDACTED, "", "")).unwrap();
    let missing = dir.path().join("missing.pdf");
    let out = Command::new(BIN).arg("audit").arg(&redacted).arg("--before").arg(&missing).output().unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty(), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(String::from_utf8_lossy(&out.stderr).contains("missing.pdf"), "{}", String::from_utf8_lossy(&out.stderr));
}

/// `--report json` emits content-free schema v1 JSON with SHA-256 hashes and never prints
/// covered text, whilst `--before` records both hashes and leak counts.
#[test]
fn audit_report_json_emits_content_free_hashes_and_omits_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let (original, redacted) = (dir.path().join("orig.pdf"), dir.path().join("red.pdf"));
    let orig_bytes = fixture(COVERED, "", "");
    let red_bytes = fixture(REDACTED, "", "");
    std::fs::write(&original, &orig_bytes).unwrap();
    std::fs::write(&redacted, &red_bytes).unwrap();

    let orig_sha = sha256_hex(&orig_bytes);
    let red_sha = sha256_hex(&red_bytes);

    let out = Command::new(BIN).arg("audit").arg(&original).args(["--report", "json"]).output().unwrap();
    assert!(!out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stdout.contains("TOP SECRET") && !stderr.contains("TOP SECRET"), "secret leaked: {stdout} | {stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert!(report.get("file").is_none(), "{report}");
    assert_eq!(report["clean"], false);
    assert_eq!(report["page_finding_count"], 2);
    assert_eq!(report["sha256"], orig_sha);
    assert_eq!(report["page_findings"][0]["covered_text_chars"], 10);
    assert!(report["page_findings"][0].get("covered_text").is_none());

    let out = Command::new(BIN).arg("audit").arg(&redacted).arg("--before").arg(&original).args(["--report", "json"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report: serde_json::Value = serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).unwrap();
    assert!(report.get("file").is_none(), "{report}");
    assert!(report["before"].get("file").is_none(), "{report}");
    assert_eq!(report["clean"], true);
    assert_eq!(report["leaks"], 0);
    assert_eq!(report["sha256"], red_sha);
    assert_eq!(report["before"]["leaks"], 2);
    assert_eq!(report["before"]["sha256"], orig_sha);
    assert_ne!(report["sha256"], report["before"]["sha256"]);
}

/// `--forbid` fails when any forbidden substring remains on any page without echoing the secret,
/// passes on redacted output, and rejects invalid/empty options cleanly.
#[test]
fn audit_forbid_enforces_no_text_check_without_leaking_patterns() {
    let dir = tempfile::tempdir().unwrap();
    let (plain, redacted) = (dir.path().join("plain.pdf"), dir.path().join("red.pdf"));
    std::fs::write(&plain, fixture("BT /F1 24 Tf 100 700 Td (TFN-998877) Tj ET", "", "")).unwrap();
    std::fs::write(&redacted, fixture(REDACTED, "", "")).unwrap();

    let out = Command::new(BIN).arg("audit").arg(&plain).args(["--report", "json", "--forbid", "TFN-998877", "--forbid", "ABSENT"]).output().unwrap();
    assert!(!out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stdout.contains("TFN-998877") && !stderr.contains("TFN-998877"), "pattern leaked: {stdout} | {stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["clean"], false);
    assert_eq!(report["forbid_passed"], false);
    assert_eq!(report["forbidden_hits"][0]["pattern_index"], 0);
    assert_eq!(report["forbidden_hits"][0]["pages"], serde_json::json!([1, 2]));

    let out = Command::new(BIN)
        .arg("audit")
        .arg(&redacted)
        .args(["--report", "json", "--forbid", "TFN-998877", "--password", "--forbid"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report: serde_json::Value = serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).unwrap();
    assert_eq!(report["clean"], true);
    assert_eq!(report["forbid_passed"], true);
    assert_eq!(report["forbidden_hits"], serde_json::json!([]));

    for bad in [&["--report", "yaml"][..], &["--report", "json", "--report", "json"][..], &["--report"][..], &["--forbid", ""][..], &["--forbid"][..]]
    {
        let out = Command::new(BIN).arg("audit").arg(&redacted).args(bad).output().unwrap();
        assert!(!out.status.success(), "{bad:?}");
        assert!(out.stdout.is_empty(), "{bad:?}: {}", String::from_utf8_lossy(&out.stdout));
    }

    // `--forbid` without `--report json` forces content-free output so covered text never leaks,
    // and option-shaped forbidden values like `--before` are never misinterpreted as options.
    let covered = dir.path().join("covered.pdf");
    std::fs::write(&covered, fixture(COVERED, "", "")).unwrap();
    let out = Command::new(BIN).arg("audit").arg(&covered).args(["--forbid", "TOP SECRET"]).output().unwrap();
    assert!(!out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stdout.contains("TOP SECRET") && !stderr.contains("TOP SECRET"), "secret leaked: {stdout} | {stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert!(report["page_findings"][0].get("covered_text").is_none());
    assert_eq!(report["forbidden_hits"][0]["covered_findings"], 2);

    let out = Command::new(BIN).arg("audit").arg(&redacted).args(["--forbid", "--before", "--report", "json"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report: serde_json::Value = serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).unwrap();
    assert!(report.get("before").is_none(), "{report}");
    assert_eq!(report["forbid_passed"], true);
}

/// `--forbid` verifies encrypted PDFs when unlocked, refuses locked PDFs without printing JSON
/// or echoing forbidden patterns, and parses option-shaped forbidden values before `--password`.
#[test]
fn audit_forbid_handles_encrypted_documents() {
    let dir = tempfile::tempdir().unwrap();
    let encrypted = dir.path().join("encrypted.pdf");
    let mut doc = pdfcraft_cos::Document::open(std::sync::Arc::new(fixture("BT /F1 24 Tf 100 700 Td (TFN-998877) Tj ET", "", ""))).unwrap();
    doc.set_encryption_legacy(&pdfcraft_cos::NewEncryption {
        algorithm: pdfcraft_cos::Algorithm::Aes256,
        user_password: "user",
        owner_password: "owner",
        permissions: 0,
        encrypt_metadata: true,
        seed: [7; 32],
    })
    .unwrap();
    let enc_bytes = pdfcraft_cos::write_full(&doc, &Default::default()).unwrap();
    let enc_sha = sha256_hex(&enc_bytes);
    std::fs::write(&encrypted, &enc_bytes).unwrap();

    for bad_pw in [&[][..], &["--password", "wrong"][..], &["--password"][..]] {
        let out = Command::new(BIN).arg("audit").arg(&encrypted).args(["--forbid", "TFN-998877"]).args(bad_pw).output().unwrap();
        assert!(!out.status.success(), "{bad_pw:?}");
        assert!(out.stdout.is_empty(), "{bad_pw:?}: {}", String::from_utf8_lossy(&out.stdout));
        assert!(!String::from_utf8_lossy(&out.stderr).contains("TFN-998877"));
    }

    let out = Command::new(BIN).arg("audit").arg(&encrypted).args(["--password", "user", "--forbid", "TFN-998877"]).output().unwrap();
    assert!(!out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stdout.contains("TFN-998877") && !stderr.contains("TFN-998877"), "pattern leaked: {stdout} | {stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["sha256"], enc_sha);
    assert_eq!(report["forbid_passed"], false);
    assert_eq!(report["forbidden_hits"][0]["pages"], serde_json::json!([1, 2]));

    let out = Command::new(BIN).arg("audit").arg(&encrypted).args(["--forbid", "--password", "--password", "user"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report: serde_json::Value = serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).unwrap();
    assert_eq!(report["sha256"], enc_sha);
    assert_eq!(report["forbid_passed"], true);
    assert_eq!(report["clean"], true);
}

/// Protected modes (`--report json` and `--forbid`) never disclose filenames, `--before` paths,
/// invalid `--report` values, or raw underlying errors on stdout or stderr.
#[test]
fn audit_protected_mode_redacts_paths_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    let junk = dir.path().join("TOP SECRET junk.pdf");
    std::fs::write(&junk, b"not a pdf").unwrap();
    let zero_pages = dir.path().join("TOP SECRET zero.pdf");
    let zero_pdf = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [] /Count 0 >>\nendobj\nxref\n0 3\n0000000000 65535 f \n0000000009 00000 n \n0000000066 00000 n \ntrailer\n<< /Size 3 /Root 1 0 R >>\nstartxref\n126\n%%EOF\n";
    std::fs::write(&zero_pages, zero_pdf).unwrap();
    let named = dir.path().join("TOP SECRET.pdf");
    let named_before = dir.path().join("TOP SECRET before.pdf");
    let missing = dir.path().join("TOP SECRET missing.pdf");
    let unreadable = dir.path().join("TOP SECRET unreadable.pdf");
    std::fs::write(&named, fixture(COVERED, "", "")).unwrap();
    std::fs::write(&named_before, fixture(REDACTED, "", "")).unwrap();
    std::fs::write(&unreadable, fixture("/PCSoft << /N 20000000 >> BDC EMC", "", "")).unwrap();

    let out = Command::new(BIN).arg("audit").arg(&named).arg("--before").arg(&named_before).args(["--forbid", "TOP SECRET"]).output().unwrap();
    assert!(!out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stdout.contains("TOP SECRET") && !stderr.contains("TOP SECRET"), "path or secret leaked: {stdout} | {stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert!(report.get("file").is_none() && report["before"].get("file").is_none(), "{report}");

    let error_cases: &[(&[&str], &str, &str)] = &[
        (&[junk.to_str().unwrap(), "--forbid", "TOP SECRET"], "audit input: could not open PDF", "TOP SECRET"),
        (&[zero_pages.to_str().unwrap(), "--forbid", "TOP SECRET"], "audit input: document inspection failed", "TOP SECRET"),
        (&[missing.to_str().unwrap(), "--forbid", "TOP SECRET"], "audit input: could not read file", "TOP SECRET"),
        (&[unreadable.to_str().unwrap(), "--forbid", "TOP SECRET"], "audit input: redaction audit failed", "TOP SECRET"),
        (
            &[named_before.to_str().unwrap(), "--before", missing.to_str().unwrap(), "--report", "json"],
            "audit --before: could not read file",
            "TOP SECRET",
        ),
        (
            &[named_before.to_str().unwrap(), "--before", junk.to_str().unwrap(), "--report", "json"],
            "audit --before: could not open PDF",
            "TOP SECRET",
        ),
        (
            &[named_before.to_str().unwrap(), "--before", unreadable.to_str().unwrap(), "--report", "json"],
            "audit --before: redaction audit failed",
            "TOP SECRET",
        ),
        (
            &[named_before.to_str().unwrap(), "--forbid", "SECRET-VAL", "--report", "SECRET-VAL"],
            "unsupported --report value; expected json",
            "SECRET-VAL",
        ),
        (&[named_before.to_str().unwrap(), "--forbid", "SECRET-VAL", "--SECRET-VAL"], "audit: unknown or invalid option", "SECRET-VAL"),
    ];
    for &(args, expected_err, secret) in error_cases {
        let out = Command::new(BIN).arg("audit").args(args).output().unwrap();
        assert!(!out.status.success(), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}: {}", String::from_utf8_lossy(&out.stdout));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(expected_err) && !stderr.contains(secret), "{args:?}: {stderr}");
    }

    // Legacy mode with an option-shaped password (`--password --forbid`) keeps the legacy unknown-option diagnostic.
    let out = Command::new(BIN).arg("audit").arg(&named_before).args(["--password", "--forbid", "--bogus"]).output().unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("audit: unknown option --bogus"), "{}", String::from_utf8_lossy(&out.stderr));
}
