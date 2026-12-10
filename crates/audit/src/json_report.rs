//! Content-free machine-readable JSON audit report (`R6498`).
//!
//! Emits finding classes, page numbers, bounding rectangles, and character counts without
//! disclosing any extracted `covered_text` or document metadata values.

use std::fmt::Write as _;

use crate::{AuditFinding, AuditReport, DocumentFinding};

/// Schema version for [`AuditReport::to_content_free_json`].
pub const AUDIT_JSON_SCHEMA_VERSION: u32 = 1;

impl AuditReport {
    /// Returns `true` when neither page-level nor document-level exposure findings exist.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.page_findings.is_empty() && self.document_findings.is_empty()
    }

    /// Serialises this report as deterministic, content-free JSON.
    ///
    /// Extracted `covered_text` is intentionally omitted; only its Unicode scalar count
    /// (`covered_text_chars`) is recorded so CI pipelines and audit logs never leak redacted text.
    #[must_use]
    pub fn to_content_free_json(&self) -> String {
        let mut out = String::with_capacity(256);
        let _ = write!(
            out,
            "{{\"schema_version\":{},\"clean\":{},\"page_finding_count\":{},\"document_finding_count\":{},\"page_findings\":[",
            AUDIT_JSON_SCHEMA_VERSION,
            self.is_clean(),
            self.page_findings.len(),
            self.document_findings.len(),
        );
        for (i, finding) in self.page_findings.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            write_page_finding(&mut out, finding);
        }
        out.push_str("],\"document_findings\":[");
        for (i, finding) in self.document_findings.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            write_document_finding(&mut out, finding);
        }
        out.push_str("]}");
        out
    }
}

fn write_page_finding(out: &mut String, finding: &AuditFinding) {
    let _ = write!(out, "{{\"page\":{},\"kind\":", finding.page + 1);
    push_json_string(out, finding.kind.clone().id());
    out.push_str(",\"rect\":[");
    for (idx, coord) in finding.rect.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        if coord.is_finite() {
            let _ = write!(out, "{coord:.2}");
        } else {
            out.push_str("null");
        }
    }
    let _ = write!(out, "],\"covered_text_chars\":{}}}", finding.covered_text.chars().count());
}

fn write_document_finding(out: &mut String, finding: &DocumentFinding) {
    out.push_str("{\"kind\":");
    push_json_string(out, finding.kind);
    let _ = write!(out, ",\"count\":{}}}", finding.count);
}

fn push_json_string(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FindingKind;

    #[test]
    fn clean_report_emits_clean_true_and_empty_arrays() {
        let report = AuditReport { page_findings: Vec::new(), document_findings: Vec::new() };
        assert!(report.is_clean());
        assert_eq!(
            report.to_content_free_json(),
            r#"{"schema_version":1,"clean":true,"page_finding_count":0,"document_finding_count":0,"page_findings":[],"document_findings":[]}"#
        );
    }

    #[test]
    fn dirty_report_omits_secret_text_and_handles_non_finite_coords() {
        let secret = "TOP-SECRET-TFN-123456789";
        let report = AuditReport {
            page_findings: vec![
                AuditFinding { page: 0, kind: FindingKind::CoveredText, rect: [10.0, 20.5, f64::NAN, 40.0], covered_text: secret.to_owned() },
                AuditFinding { page: 1, kind: FindingKind::CoveredText, rect: [1.0, 2.0, 3.0, 4.0], covered_text: "x".to_owned() },
            ],
            document_findings: vec![DocumentFinding { kind: "earlier-revisions", count: 2 }, DocumentFinding { kind: "metadata-stream", count: 1 }],
        };
        assert!(!report.is_clean());
        let json = report.to_content_free_json();
        assert!(!json.contains(secret), "secret leaked into JSON: {json}");
        assert!(json.contains("\"clean\":false"), "{json}");
        assert!(json.contains("\"page\":1"), "{json}");
        assert!(json.contains("\"page\":2"), "{json}");
        assert!(json.contains("\"kind\":\"covered-text\""), "{json}");
        assert!(json.contains("\"rect\":[10.00,20.50,null,40.00]"), "{json}");
        assert!(json.contains("\"covered_text_chars\":24"), "{json}");
        assert!(
            json.contains("\"document_findings\":[{\"kind\":\"earlier-revisions\",\"count\":2},{\"kind\":\"metadata-stream\",\"count\":1}]"),
            "{json}"
        );
    }

    #[test]
    fn json_string_escaping_handles_quotes_slashes_and_controls() {
        let mut out = String::new();
        push_json_string(&mut out, "a\"b\\c\nd\re\tf\x07g");
        assert_eq!(out, r#""a\"b\\c\nd\re\tf\u0007g""#);
    }
}
