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

#[test]
fn image_only_and_mixed_scan_pages_are_unchecked_whilst_small_logos_pass() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scan.pdf");
    let scan = "q 612 0 0 792 0 0 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q";
    std::fs::write(&path, fixture(&format!("{scan}\n{REDACTED}"), "", "")).unwrap();
    for args in [&["--report", "json"][..], &["--report", "json", "--forbid", "INVOICE"][..], &[]] {
        let out = Command::new(BIN).arg("audit").arg(&path).args(args).output().unwrap();
        assert!(!out.status.success(), "{args:?}");
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["text_check"], "not_checked", "{args:?}: {report}");
        assert_eq!(report["document_findings"][0]["kind"], "image-pages-without-text");
        assert_eq!(report["document_findings"][0]["count"], 2);
        assert!(String::from_utf8_lossy(&out.stderr).contains("without extractable text"), "{args:?}");
        if args.contains(&"--report") {
            assert_eq!(report["clean"], false);
            assert_eq!(report["leaks"], 0);
            assert!(report.get("file").is_none());
        }
        if args.contains(&"--forbid") {
            assert_eq!(report["forbid_passed"], false);
            assert_eq!(report["forbid_unsearched"], true);
        }
    }

    // Mixed scan + native footer: unchecked when forbidden pattern is absent, potential_leak when
    // forbidden pattern matches the native footer text.
    let mixed = format!("{scan}\nBT /F1 12 Tf 90 30 Td (Page 1 of 1) Tj ET");
    std::fs::write(&path, fixture(&mixed, "", "")).unwrap();
    let out = Command::new(BIN).arg("audit").arg(&path).args(["--report", "json", "--forbid", "INVOICE"]).output().unwrap();
    assert!(!out.status.success());
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["text_check"], "not_checked");
    assert_eq!(report["clean"], false);
    assert_eq!(report["forbid_passed"], false);
    assert_eq!(report["forbid_unsearched"], true);
    assert!(String::from_utf8_lossy(&out.stderr).contains("without extractable text"));

    let out = Command::new(BIN).arg("audit").arg(&path).args(["--report", "json", "--forbid", "Page 1 of 1"]).output().unwrap();
    assert!(!out.status.success());
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["text_check"], "potential_leak");
    assert_eq!(report["clean"], false);
    assert_eq!(report["forbid_passed"], false);
    assert_eq!(report["forbid_unsearched"], true);
    assert!(String::from_utf8_lossy(&out.stderr).contains("forbidden text pattern"));

    // Small decorative logo (< 25% of crop) + native text remains clean when pattern is absent.
    let logo = "q 120 0 0 120 20 20 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q";
    std::fs::write(&path, fixture(&format!("{logo}\nBT /F1 12 Tf 90 700 Td (Text) Tj ET"), "", "")).unwrap();
    let out = Command::new(BIN).arg("audit").arg(&path).args(["--report", "json", "--forbid", "ABSENT"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["text_check"], "no_leak_found");
    assert_eq!(report["clean"], true);
    assert_eq!(report["forbid_passed"], true);

    std::fs::write(&path, fixture("BT /F1 12 Tf 90 700 Td (Text) Tj ET", "", " /Info 7 0 R")).unwrap();
    let out = Command::new(BIN).arg("audit").arg(&path).args(["--report", "json"]).output().unwrap();
    assert!(out.status.success());
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["text_check"], "no_leak_found");
    assert_eq!(report["clean"], false);
    assert_eq!(report["document_findings"][0]["kind"], "document-info");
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
    assert_eq!(report["text_check"], "potential_leak");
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
    assert_eq!(report["text_check"], "no_leak_found");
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
    assert_eq!(report["text_check"], "potential_leak");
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

    for bad in [
        &["--report", "yaml"][..],
        &["--report", "json", "--report", "json"][..],
        &["--report"][..],
        &["--forbid", ""][..],
        &["--forbid", "   "][..],
        &["--forbid"][..],
    ] {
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

    // With `permissions: 0`, the user password opens the file but must not become a text oracle.
    for pat in ["TFN-998877", "ABSENT"] {
        let out = Command::new(BIN).arg("audit").arg(&encrypted).args(["--password", "user", "--forbid", pat]).output().unwrap();
        assert!(!out.status.success(), "{pat}");
        assert!(out.stdout.is_empty(), "{pat}: {}", String::from_utf8_lossy(&out.stdout));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("don't allow copying"), "{pat}: {stderr}");
        assert!(!stderr.contains(pat), "{pat}: pattern leaked: {stderr}");
    }

    // The owner password allows `--forbid` even when `permissions: 0`.
    let out = Command::new(BIN).arg("audit").arg(&encrypted).args(["--password", "owner", "--forbid", "TFN-998877"]).output().unwrap();
    assert!(!out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stdout.contains("TFN-998877") && !stderr.contains("TFN-998877"), "pattern leaked: {stdout} | {stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["sha256"], enc_sha);
    assert_eq!(report["forbid_passed"], false);
    assert_eq!(report["forbidden_hits"][0]["pages"], serde_json::json!([1, 2]));

    let out = Command::new(BIN).arg("audit").arg(&encrypted).args(["--forbid", "--password", "--password", "owner"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report: serde_json::Value = serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).unwrap();
    assert_eq!(report["sha256"], enc_sha);
    assert_eq!(report["forbid_passed"], true);
    assert_eq!(report["clean"], true);

    // When copying is permitted (`permissions: 0x10`), the user password may run `--forbid`.
    let copy_ok = dir.path().join("copy-ok.pdf");
    let mut doc_copy = pdfcraft_cos::Document::open(std::sync::Arc::new(fixture("BT /F1 24 Tf 100 700 Td (TFN-998877) Tj ET", "", ""))).unwrap();
    doc_copy
        .set_encryption_legacy(&pdfcraft_cos::NewEncryption {
            algorithm: pdfcraft_cos::Algorithm::Aes256,
            user_password: "user",
            owner_password: "owner",
            permissions: 0x10,
            encrypt_metadata: true,
            seed: [8; 32],
        })
        .unwrap();
    std::fs::write(&copy_ok, pdfcraft_cos::write_full(&doc_copy, &Default::default()).unwrap()).unwrap();
    let out = Command::new(BIN).arg("audit").arg(&copy_ok).args(["--password", "user", "--forbid", "TFN-998877"]).output().unwrap();
    assert!(!out.status.success());
    let report: serde_json::Value = serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).unwrap();
    assert_eq!(report["forbid_passed"], false);
    assert_eq!(report["forbidden_hits"][0]["pages"], serde_json::json!([1, 2]));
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

fn assemble_pdf(objects: &[&str], trailer_extra: &str) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::with_capacity(objects.len());
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R{trailer_extra} >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).as_bytes());
    out
}

/// `--forbid` checks non-page objects (bookmarks, `/Info`, catalog XMP, embedded text files and
/// annotations) without leaking the forbidden text or the matched object's text.
#[test]
fn audit_forbid_catches_text_outside_page_content() {
    let dir = tempfile::tempdir().unwrap();
    let content = format!("<< /Length {} >>\nstream\n{REDACTED}\nendstream", REDACTED.len());
    let xmp_secret = "<dc:title>TOP SECRET</dc:title>";
    let xmp_secret_obj = format!("<< /Type /Metadata /Subtype /XML /Length {} >>\nstream\n{xmp_secret}\nendstream", xmp_secret.len());
    let xmp_clean = "<dc:title>Public</dc:title>";
    let xmp_clean_obj = format!("<< /Type /Metadata /Subtype /XML /Length {} >>\nstream\n{xmp_clean}\nendstream", xmp_clean.len());
    let att_secret = "attached TOP SECRET text";
    let att_obj = format!("<< /Type /EmbeddedFile /Length {} >>\nstream\n{att_secret}\nendstream", att_secret.len());

    let cases: [(&str, Vec<u8>, &str, Option<u64>); 5] = [
        (
            "bookmark.pdf",
            assemble_pdf(
                &[
                    "<< /Type /Catalog /Pages 2 0 R /Outlines 5 0 R >>",
                    "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>",
                    "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>",
                    &content,
                    "<< /Type /Outlines /First 6 0 R /Last 6 0 R /Count 1 >>",
                    "<< /Title (TOP SECRET) /Parent 5 0 R >>",
                ],
                "",
            ),
            "bookmark",
            None,
        ),
        (
            "info.pdf",
            assemble_pdf(
                &[
                    "<< /Type /Catalog /Pages 2 0 R >>",
                    "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>",
                    "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>",
                    &content,
                    "<< /Title (TOP SECRET) >>",
                ],
                " /Info 5 0 R",
            ),
            "info",
            None,
        ),
        (
            "xmp.pdf",
            assemble_pdf(
                &[
                    "<< /Type /Catalog /Pages 2 0 R /Metadata 5 0 R >>",
                    "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>",
                    "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>",
                    &content,
                    &xmp_secret_obj,
                ],
                "",
            ),
            "xmp",
            None,
        ),
        (
            "attachment.pdf",
            assemble_pdf(
                &[
                    "<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles 5 0 R >> >>",
                    "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>",
                    "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>",
                    &content,
                    "<< /Names [(note.txt) 6 0 R] >>",
                    "<< /Type /Filespec /F (note.txt) /EF << /F 7 0 R >> >>",
                    &att_obj,
                ],
                "",
            ),
            "attachment",
            None,
        ),
        (
            "comment.pdf",
            assemble_pdf(
                &[
                    "<< /Type /Catalog /Pages 2 0 R >>",
                    "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>",
                    "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [5 0 R] >>",
                    &content,
                    "<< /Type /Annot /Subtype /Text /Rect [10 10 30 30] /Contents (TOP SECRET) >>",
                ],
                "",
            ),
            "comment",
            Some(1),
        ),
    ];

    for (name, bytes, place, page) in cases {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        let out = Command::new(BIN).arg("audit").arg(&path).args(["--report", "json", "--forbid", "TOP SECRET"]).output().unwrap();
        assert!(!out.status.success(), "{name} must fail --forbid");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!stdout.contains("TOP SECRET") && !stderr.contains("TOP SECRET"), "{name}: leaked: {stdout} | {stderr}");
        let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(report["clean"], false, "{name}: {report}");
        assert_eq!(report["forbid_passed"], false, "{name}: {report}");
        let hits = report["forbidden_hits"].as_array().unwrap();
        let found = hits.iter().find(|h| h["place"] == place).unwrap_or_else(|| panic!("{name}: missing {place} in {report}"));
        assert_eq!(found["pattern_index"], 0, "{name}: {report}");
        assert!(found["object"].as_str().is_some(), "{name}: missing object in {report}");
        if let Some(p) = page {
            assert_eq!(found["page"], p, "{name}: {report}");
        }
    }

    // Benign bookmark + benign catalog XMP pass `--forbid`.
    let clean = dir.path().join("clean.pdf");
    std::fs::write(
        &clean,
        assemble_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R /Outlines 5 0 R /Metadata 7 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>",
                "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>",
                &content,
                "<< /Type /Outlines /First 6 0 R /Last 6 0 R /Count 1 >>",
                "<< /Title (Public) /Parent 5 0 R >>",
                &xmp_clean_obj,
            ],
            "",
        ),
    )
    .unwrap();
    let out = Command::new(BIN).arg("audit").arg(&clean).args(["--report", "json", "--forbid", "TOP SECRET"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report: serde_json::Value = serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).unwrap();
    assert_eq!(report["forbid_passed"], true, "{report}");
    assert_eq!(report["forbidden_hits"], serde_json::json!([]), "{report}");

    // A pattern matching both page text and a bookmark counts as 1 matched pattern on stderr.
    let page_and_bookmark = dir.path().join("both.pdf");
    let page_body = "BT /F1 24 Tf 100 700 Td (TOP SECRET) Tj ET";
    let page_stream = format!("<< /Length {} >>\nstream\n{page_body}\nendstream", page_body.len());
    std::fs::write(
        &page_and_bookmark,
        assemble_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R /Outlines 6 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>",
                "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>",
                &page_stream,
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
                "<< /Type /Outlines /First 7 0 R /Last 7 0 R /Count 1 >>",
                "<< /Title (TOP SECRET) /Parent 6 0 R >>",
            ],
            "",
        ),
    )
    .unwrap();
    let out = Command::new(BIN).arg("audit").arg(&page_and_bookmark).args(["--report", "json", "--forbid", "TOP SECRET"]).output().unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("1 forbidden text pattern(s) matched"), "{stderr}");
}

/// Closing stdout before `audit` writes its JSON report exits 0 silently on a passing audit, and
/// still exits non-zero on a failing audit.
#[test]
fn audit_closed_stdout_pipe_exits_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let redacted = dir.path().join("red.pdf");
    std::fs::write(&redacted, fixture(REDACTED, "", "")).unwrap();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let out = Command::new(BIN)
        .arg("audit")
        .arg(&redacted)
        .args(["--report", "json"])
        .stdout(writer)
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap()
        .wait_with_output()
        .unwrap();
    assert!(out.status.success(), "{}: {}", out.status, String::from_utf8_lossy(&out.stderr));
    assert!(out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));

    let covered = dir.path().join("covered.pdf");
    std::fs::write(&covered, fixture(COVERED, "", "")).unwrap();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let out = Command::new(BIN)
        .arg("audit")
        .arg(&covered)
        .args(["--forbid", "TOP SECRET"])
        .stdout(writer)
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap()
        .wait_with_output()
        .unwrap();
    assert!(!out.status.success(), "failing audit must stay non-zero on BrokenPipe");

    let plain = dir.path().join("plain.pdf");
    std::fs::write(&plain, fixture("BT /F1 24 Tf 100 700 Td (TFN-998877) Tj ET", "", "")).unwrap();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let out = Command::new(BIN)
        .arg("audit")
        .arg(&plain)
        .args(["--forbid", "TFN-998877"])
        .stdout(writer)
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap()
        .wait_with_output()
        .unwrap();
    assert!(!out.status.success(), "forbid failure must stay non-zero on BrokenPipe");
}

/// `--forbid` also covers page XMP, non-zero `pattern_index`, short (<4-char) patterns, detached
/// objects and raw attachment bytes, and fails closed on undecodable attachments or incremental
/// earlier revisions.
#[test]
fn audit_forbid_extra_surfaces_and_fail_closed_cases() {
    let dir = tempfile::tempdir().unwrap();
    let content = format!("<< /Length {} >>\nstream\n{REDACTED}\nendstream", REDACTED.len());
    let xmp_secret = "<dc:title>TOP SECRET</dc:title>";
    let xmp_secret_obj = format!("<< /Type /Metadata /Subtype /XML /Length {} >>\nstream\n{xmp_secret}\nendstream", xmp_secret.len());

    // Page XMP + non-zero pattern_index.
    let page_xmp = dir.path().join("page-xmp.pdf");
    std::fs::write(
        &page_xmp,
        assemble_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>",
                "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Metadata 5 0 R >>",
                &content,
                &xmp_secret_obj,
            ],
            "",
        ),
    )
    .unwrap();
    let out = Command::new(BIN).arg("audit").arg(&page_xmp).args(["--forbid", "ABSENT", "--forbid", "TOP SECRET"]).output().unwrap();
    assert!(!out.status.success());
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(report["forbidden_hits"].as_array().unwrap().iter().any(|h| h["pattern_index"] == 1 && h["place"] == "xmp"), "{report}");

    // Short 3-char pattern in `/Info /Title`.
    let short_info = dir.path().join("short-info.pdf");
    std::fs::write(
        &short_info,
        assemble_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>",
                "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>",
                &content,
                "<< /Title (TFN) >>",
            ],
            " /Info 5 0 R",
        ),
    )
    .unwrap();
    let out = Command::new(BIN).arg("audit").arg(&short_info).args(["--forbid", "TFN"]).output().unwrap();
    assert!(!out.status.success());
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(report["forbidden_hits"].as_array().unwrap().iter().any(|h| h["place"] == "info"), "{report}");

    // Detached unreferenced object containing `TOP SECRET`.
    let detached = dir.path().join("detached.pdf");
    std::fs::write(
        &detached,
        assemble_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>",
                "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>",
                &content,
                "<< /Title (TOP SECRET) >>",
            ],
            "",
        ),
    )
    .unwrap();
    let out = Command::new(BIN).arg("audit").arg(&detached).args(["--forbid", "TOP SECRET"]).output().unwrap();
    assert!(!out.status.success());
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(report["forbidden_hits"].as_array().unwrap().iter().any(|h| h["place"] == "other"), "{report}");

    // UTF-8 with embedded NUL in attachment is caught; clean PNG attachment passes.
    let nul_att = "\0TOP SECRET\x0b";
    let nul_obj = format!("<< /Type /EmbeddedFile /Length {} >>\nstream\n{nul_att}\nendstream", nul_att.len());
    let nul_pdf = dir.path().join("nul-att.pdf");
    std::fs::write(
        &nul_pdf,
        assemble_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles 5 0 R >> >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>",
                "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>",
                &content,
                "<< /Names [(a.bin) 6 0 R] >>",
                "<< /Type /Filespec /F (a.bin) /EF << /F 7 0 R >> >>",
                &nul_obj,
            ],
            "",
        ),
    )
    .unwrap();
    let out = Command::new(BIN).arg("audit").arg(&nul_pdf).args(["--forbid", "TOP SECRET"]).output().unwrap();
    assert!(!out.status.success());
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(report["forbidden_hits"].as_array().unwrap().iter().any(|h| h["place"] == "attachment"), "{report}");

    let png_pdf = dir.path().join("png-att.pdf");
    let png_data = b"\x89PNG\r\n\x1a\n\x00";
    let mut png_bytes = assemble_pdf(
        &[
            "<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles 5 0 R >> >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>",
            "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>",
            &content,
            "<< /Names [(a.png) 6 0 R] >>",
            "<< /Type /Filespec /F (a.png) /EF << /F 7 0 R >> >>",
            "<< /Type /EmbeddedFile /Length 9 >>\nstream\n123456789\nendstream",
        ],
        "",
    );
    let pos = png_bytes.windows(9).position(|w| w == b"123456789").unwrap();
    png_bytes[pos..pos + 9].copy_from_slice(png_data);
    std::fs::write(&png_pdf, png_bytes).unwrap();
    let out = Command::new(BIN).arg("audit").arg(&png_pdf).args(["--forbid", "TOP SECRET"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["forbid_passed"], true, "{report}");
    assert!(report.get("forbid_unsearched").is_none(), "{report}");

    // Multi-filter undecodable attachment fails closed with `forbid_unsearched: true`.
    let multi_pdf = dir.path().join("multi-att.pdf");
    std::fs::write(
        &multi_pdf,
        assemble_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles 5 0 R >> >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>",
                "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>",
                &content,
                "<< /Names [(a.bin) 6 0 R] >>",
                "<< /Type /Filespec /F (a.bin) /EF << /F 7 0 R >> >>",
                "<< /Type /EmbeddedFile /Filter [/FlateDecode /ASCIIHexDecode] /Length 0 >>\nstream\n\nendstream",
            ],
            "",
        ),
    )
    .unwrap();
    let out = Command::new(BIN).arg("audit").arg(&multi_pdf).args(["--forbid", "TOP SECRET"]).output().unwrap();
    assert!(!out.status.success());
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["forbid_passed"], false, "{report}");
    assert_eq!(report["forbid_unsearched"], true, "{report}");

    // Incremental update (earlier revision) fails closed with `forbid_unsearched: true`.
    let base = assemble_pdf(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>",
            "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>",
            &content,
        ],
        "",
    );
    let prev_xref = String::from_utf8_lossy(&base).lines().rev().nth(1).unwrap().parse::<usize>().unwrap();
    let mut inc = base.clone();
    let inc_xref = inc.len();
    inc.extend_from_slice(format!("xref\n0 0\ntrailer\n<< /Size 5 /Root 1 0 R /Prev {prev_xref} >>\nstartxref\n{inc_xref}\n%%EOF\n").as_bytes());
    let inc_pdf = dir.path().join("incremental.pdf");
    std::fs::write(&inc_pdf, inc).unwrap();
    let out = Command::new(BIN).arg("audit").arg(&inc_pdf).args(["--forbid", "TOP SECRET"]).output().unwrap();
    assert!(!out.status.success());
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["forbid_passed"], false, "{report}");
    assert_eq!(report["forbid_unsearched"], true, "{report}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("could not be searched in full"), "{stderr}");
}

/// `--forbid` catches text hidden outside `/CropBox` or behind a zero clipping path, even when
/// visible page text extraction clips it out.
#[test]
fn audit_forbid_catches_cropbox_and_clip_hidden_page_text() {
    let dir = tempfile::tempdir().unwrap();
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
    let crop_body = "BT /F1 12 Tf 72 500 Td (Visible cropped body.) Tj 0 250 Td (CROPBOX-CANARY-7319) Tj ET";
    let clip_body = "0 0 0 0 re W n BT /F1 12 Tf 72 700 Td (CLIP-CANARY-4410) Tj ET";
    for (name, extra_page, body, secret) in
        [("crop.pdf", " /CropBox [50 150 560 600]", crop_body, "CROPBOX-CANARY-7319"), ("clip.pdf", "", clip_body, "CLIP-CANARY-4410")]
    {
        let stream = format!("<< /Length {} >>\nstream\n{body}\nendstream", body.len());
        let page =
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792]{extra_page} /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>");
        let path = dir.path().join(name);
        std::fs::write(
            &path,
            assemble_pdf(&["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [3 0 R] /Count 1 >>", &page, &stream, font], ""),
        )
        .unwrap();
        let out = Command::new(BIN).arg("audit").arg(&path).args(["--report", "json", "--forbid", secret]).output().unwrap();
        assert!(!out.status.success(), "{name} must fail --forbid");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!stdout.contains(secret) && !stderr.contains(secret), "{name} leaked secret: {stdout} | {stderr}");
        let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(report["clean"], false, "{name}: {report}");
        assert_eq!(report["forbid_passed"], false, "{name}: {report}");
        assert!(report["forbidden_hits"].as_array().unwrap().iter().any(|h| h["page"] == 1), "{name}: {report}");

        let clean = Command::new(BIN).arg("audit").arg(&path).args(["--report", "json", "--forbid", "ABSENT"]).output().unwrap();
        assert!(clean.status.success(), "{name} absent check: {}", String::from_utf8_lossy(&clean.stderr));
    }
}
