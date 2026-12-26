//! Comment and form data exchange (execution plan M5.6, M6.7). Layer L4.
//!
//! - **XFDF** (ISO 19444-1, Acrobat's "Export all to data file" / "Import comments", and form
//!   data): comments with their geometry, colours, flags, authors, dates, replies, pop-ups,
//!   ink, quadrilaterals, line ends, callouts, formatting (rich text, default style, border
//!   style and dashes, rotation, justification, fringe, line leaders) and a stamp's appearance;
//!   field values, nested by name.
//! - **FDF** (ISO 32000-2 §12.7.8): fields and comments in PDF syntax, with their appearances.
//! - Form data as **XML**, **CSV** and **tab-delimited text** (Acrobat's Export data formats).
//!
//! Import merges: a comment whose name (`/NM`) already exists on its page replaces it; field
//! values go through the form's own checks (formats, validation) and recalculate.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Write as _;

use pdfcraft_cos::{Dict, Document, ObjRef, Object, PdfString};
use pdfcraft_forms::{FieldKind, FieldValue};

mod appearance;
mod common;
mod fdf;
mod xfdf;

#[cfg(test)]
use common::{MAX_DEPTH, MAX_XML_DEPTH, arr, nums_of, parse_hex, text_of, xml_nesting_depth};
use common::{check_form_xml_depth, el_text, esc, parse_form_xml, xml_name};
use craft_xfdf::grammar::SUBTYPES;
pub use craft_xfdf::grammar::is_xfdf_comments;
pub use fdf::export_fdf;
use fdf::{ImportBudget, fdf_body, import_fdf, walk_fdf};
#[cfg(test)]
use fdf::{MAX_FDF_BYTES, MAX_FDF_OBJECTS};
#[cfg(test)]
use xfdf::{LOCKED, find_by_name};
pub use xfdf::{Outline, comment_count, comment_outlines, comments_bounds, export_xfdf, export_xfdf_comments, import_comments};
use xfdf::{apply_values, import_xfdf};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_format;

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum DataError {
    #[error("this file isn't XFDF, FDF, XML or text form data")]
    UnknownFormat,
    #[error("the file can't be read: {0}")]
    Malformed(String),
    #[error("nothing in the file matches this document")]
    NothingImported,
    /// Every value the file gave for this document's fields was refused ([`Report::rejected`]):
    /// the names, as the caller wants them said.
    #[error("the form refused every value in the file, so nothing was imported: {0}")]
    Refused(String),
    #[error("FDF export exceeds the {0} limit; no data was exported")]
    ExportLimit(&'static str),
    #[error(transparent)]
    Cos(#[from] pdfcraft_cos::CosError),
}

/// What export writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Xfdf,
    Fdf,
    Xml,
    Csv,
    Txt,
    /// An XFA form's data as an XML Data Package (the engine writes it; for a form without
    /// XFA packets it is the XML format).
    Xdp,
}

impl Format {
    pub fn from_extension(ext: &str) -> Option<Format> {
        Some(match ext.to_ascii_lowercase().as_str() {
            "xfdf" => Format::Xfdf,
            "fdf" => Format::Fdf,
            "xml" => Format::Xml,
            "xdp" => Format::Xdp,
            "csv" => Format::Csv,
            "txt" | "tab" | "tsv" => Format::Txt,
            _ => return None,
        })
    }
}

/// What import did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub comments: usize,
    pub fields: usize,
    /// Field values the form refused (format, validation, unknown options).
    pub rejected: Vec<String>,
    /// What the import left out of a comment it did import, each as "name: why" (an appearance
    /// it could not read: the comment is drawn from its other entries instead).
    pub skipped: Vec<String>,
}

/// Form data as XML, CSV or tab-delimited text (Acrobat's Export data formats).
pub fn export_data(doc: &Document, format: Format) -> String {
    let fields: Vec<(String, String)> = pdfcraft_forms::fields(doc)
        .into_iter()
        .filter(|f| !matches!(f.kind, FieldKind::PushButton | FieldKind::Signature))
        .map(|f| {
            let v = match f.kind {
                FieldKind::CheckBox | FieldKind::Radio if f.value.is_empty() => "Off".to_string(),
                _ => f.export_values().join(", "),
            };
            (f.name, v)
        })
        .collect();
    match format {
        Format::Xml | Format::Xdp => {
            let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<fields xmlns:xfdf=\"http://ns.adobe.com/xfdf-transition/\">\n");
            for (k, v) in &fields {
                let tag = xml_name(k);
                let orig = if tag == *k { String::new() } else { format!(" xfdf:original=\"{}\"", esc(k)) };
                let _ = writeln!(out, "<{tag}{orig}>{}</{tag}>", esc(v));
            }
            out.push_str("</fields>\n");
            out
        }
        Format::Csv => format!("{}\n{}\n", csv_record(fields.iter().map(|f| &f.0)), csv_record(fields.iter().map(|f| &f.1))),
        _ => {
            // A formula-like cell gets a leading `'`, as in CSV, and keeps it on import.
            let clean = |s: &str| {
                let s = if runs_as_formula(s) { format!("'{s}") } else { s.to_string() };
                s.replace(['\t', '\n', '\r'], " ")
            };
            format!(
                "{}\n{}\n",
                fields.iter().map(|f| clean(&f.0)).collect::<Vec<_>>().join("\t"),
                fields.iter().map(|f| clean(&f.1)).collect::<Vec<_>>().join("\t")
            )
        }
    }
}

/// The field values in a form data file (FDF or XFDF) or a filled-in PDF form, in file order.
pub fn data_values(bytes: &[u8]) -> Result<Vec<(String, Vec<String>)>, DataError> {
    if bytes.starts_with(b"%FDF") {
        let fdf = Document::open(std::sync::Arc::new(bytes.to_vec())).map_err(|e| DataError::Malformed(e.to_string()))?;
        let body = fdf_body(&fdf)?;
        let mut values = Vec::new();
        let mut budget = ImportBudget::new();
        if let Some(list) = body.get(b"Fields").map(|f| fdf.resolve(f)).and_then(|f| f.as_array().cloned()) {
            walk_fdf(&fdf, &list, "", &mut values, 0, &mut HashSet::new(), &mut budget)?;
        }
        return Ok(values);
    }
    if bytes.starts_with(b"%PDF") || bytes.windows(5).take(1024).any(|w| w == b"%PDF-") {
        let doc = Document::open(std::sync::Arc::new(bytes.to_vec())).map_err(|e| DataError::Malformed(e.to_string()))?;
        return Ok(pdfcraft_forms::fields(&doc)
            .into_iter()
            .filter(|f| !matches!(f.kind, FieldKind::PushButton | FieldKind::Signature))
            .map(|f| {
                let v = if matches!(f.kind, FieldKind::CheckBox | FieldKind::Radio) && f.value.is_empty() {
                    vec!["Off".to_string()]
                } else {
                    f.export_values()
                };
                (f.name, v)
            })
            .collect());
    }
    craft_xfdf::read_fields(bytes).map_err(|error| match error {
        craft_xfdf::Error::UnknownFormat => DataError::UnknownFormat,
        craft_xfdf::Error::Malformed(message) => DataError::Malformed(message),
    })
}

/// Merge Data Files into Spreadsheet: one CSV row per file, one column per field name (in the
/// order they first appear).
///
/// The names and values come from other people's files, and spreadsheet programs evaluate a cell
/// that starts with `=`, `+`, `-` or `@` (after any leading whitespace) as a formula. Such a cell
/// is written with a leading `'`, which keeps it text; a plain number such as `-12.5` is not
/// (`csv_cell` has the details).
pub fn merge_csv(files: &[Vec<(String, Vec<String>)>]) -> String {
    let mut columns: Vec<&str> = Vec::new();
    let mut known: HashSet<&str> = HashSet::new();
    for f in files {
        for (k, _) in f {
            if known.insert(k.as_str()) {
                columns.push(k);
            }
        }
    }
    let mut out = csv_record(columns.iter());
    out.push('\n');
    for f in files {
        // The first value of a name repeated in one file wins, as the scan it replaces found it.
        let mut by_name: HashMap<&str, &Vec<String>> = HashMap::new();
        for (k, v) in f {
            by_name.entry(k.as_str()).or_insert(v);
        }
        out.push_str(&csv_record(columns.iter().map(|c| by_name.get(c).map_or(String::new(), |v| v.join(", ")))));
        out.push('\n');
    }
    out
}

/// Whether a spreadsheet program may run CSV cell `s` as a formula: after any leading whitespace
/// or byte order mark, it starts with `=` or `@`, or with `+` or `-` and is not a plain number or
/// amount (so `-12.5`, `+3`, `-1,234.56` and `-$50.00` stay numbers).
fn runs_as_formula(s: &str) -> bool {
    let t = s.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    match t.chars().next() {
        Some('=' | '@') => true,
        Some('+' | '-') => !(t.parse::<f64>().is_ok_and(f64::is_finite) || is_amount(&t[1..])),
        _ => false,
    }
}

/// Whether `s` is an amount and nothing else: an optional `$`, digits (with commas, 1 to 3 digits
/// and then groups of 3), and an optional `.` with at least one digit.
fn is_amount(s: &str) -> bool {
    let s = s.strip_prefix('$').unwrap_or(s);
    let (whole, fraction) = s.split_once('.').unwrap_or((s, "0"));
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    let whole_ok = match whole.split_once(',') {
        None => digits(whole),
        Some((first, rest)) => first.len() <= 3 && digits(first) && rest.split(',').all(|g| g.len() == 3 && digits(g)),
    };
    whole_ok && digits(fraction)
}

/// One CSV record, as both CSV writers write it.
fn csv_record<S: AsRef<str>>(cells: impl ExactSizeIterator<Item = S>) -> String {
    let leads = cells.len() > 1;
    cells.enumerate().map(|(i, s)| csv_cell(s.as_ref(), leads && i == 0)).collect::<Vec<_>>().join(",")
}

/// One CSV cell, as both CSV writers write it. Names and values come from other people's files,
/// so a cell that would run as a formula gets a leading `'`, which keeps it text; import leaves
/// that `'` in place, since it can't be told from one the text already had. Then a cell with a
/// comma, quote, tab or line break (a lone carriage return included) is quoted.
///
/// A spreadsheet set to split records on `;` or tabs (as German regional settings split on `;`)
/// ignores the commas, so a cell there runs on into the next ones: `-1,5+A1` is the formula
/// `=-1.5+A1`. And some importers start a row at a line break even inside quotes. So text after a
/// `;`, tab or line break that starts like a formula, a number included, also gets a `'` (after
/// any whitespace or quote marks, which an importer may drop), and a signed number that `leads`
/// a record (its first cell, with more to follow) gets a leading space, which Excel and Calc read
/// as a number when they split on commas and as text when they don't. The space goes after any
/// byte order mark, which an importer drops at the start of a file.
fn csv_cell(s: &str, leads: bool) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    let unmarked = s.trim_start_matches('\u{feff}');
    let mut rest = s;
    if runs_as_formula(s) {
        out.push('\'');
    } else if leads && unmarked.starts_with(['+', '-']) {
        out.push_str(s.strip_suffix(unmarked).unwrap_or_default());
        out.push(' ');
        rest = unmarked;
    }
    for (i, piece) in rest.split_inclusive([';', '\t', '\n', '\r']).enumerate() {
        if i > 0 && piece.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}' || c == '"').starts_with(['=', '+', '-', '@']) {
            out.push('\'');
        }
        out.push_str(piece);
    }
    if out.contains([',', '"', '\t', '\n', '\r']) { format!("\"{}\"", out.replace('"', "\"\"")) } else { out }
}

// Inspect the first logical record: tabs within quoted CSV cells are data. A quote
// in the middle of an unquoted TSV name stays literal, as in the TSV reader.
fn has_tab_delimiter(text: &str) -> bool {
    tab_outside_quotes(text, true)
}

// With `follow`, a first record whose only tabs are quoted is tab-delimited after all when the
// next record has a tab outside quotes: the quotes were literal parts of TSV names such as
// `"Name` and `Agree"`. A CSV export quotes any tab it writes, so its records never do this, and
// a first record with a comma outside quotes is CSV whatever the next record holds.
fn tab_outside_quotes(text: &str, follow: bool) -> bool {
    let mut quoted = false;
    let mut cell_start = true;
    let mut quoted_tab = false;
    let mut bare_comma = false;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' if quoted && chars.peek().map(|&(_, c)| c) == Some('"') => {
                chars.next();
            }
            '"' if quoted || cell_start => {
                quoted = !quoted;
                cell_start = false;
            }
            '\t' if !quoted => return true,
            '\t' => quoted_tab = true,
            '\r' | '\n' if !quoted => {
                return follow && quoted_tab && !bare_comma && tab_outside_quotes(text[i..].trim_start_matches(['\r', '\n']), false);
            }
            ',' if !quoted => {
                cell_start = true;
                bare_comma = true;
            }
            _ => cell_start = false,
        }
    }
    // An unclosed quote can be a literal TSV field-name character.
    quoted && text.lines().next().is_some_and(|line| line.contains('\t'))
}

/// Form data from XML, CSV or tab-delimited text.
fn import_table(doc: &mut Document, text: &str) -> Result<Report, DataError> {
    let mut report = Report::default();
    let t = text.trim_start_matches('\u{feff}');
    let values: Vec<(String, Vec<String>)> = if t.trim_start().starts_with('<') {
        check_form_xml_depth(t)?;
        let root = parse_form_xml(t).map_err(|e| DataError::Malformed(e.to_string()))?;
        root.elements()
            .map(|c| {
                let name = c.attr_local("original").map(str::to_owned).unwrap_or_else(|| c.local().to_string());
                // Comments and processing instructions do not end a field's character data.
                (name, vec![el_text(c)])
            })
            .collect()
    } else if has_tab_delimiter(t) {
        tab_delimited(t)?
    } else {
        let mut records = csv_records(t, 2).into_iter();
        let (Some(head), Some(row)) = (records.next(), records.next()) else { return Err(DataError::UnknownFormat) };
        // Text exported from a one-field form has no tab to show for it (#1321). CSV quotes a
        // value with a comma, so one name over several unquoted cells is that text, not CSV.
        if head.len() == 1 && row.len() > 1 { tab_delimited(t)? } else { head.into_iter().zip(row).map(|(k, v)| (k, vec![v])).collect() }
    };
    apply_values(doc, &values, &mut report);
    Ok(report)
}

/// The first `limit` records of CSV with quotes: a quoted value may hold commas, doubled quotes and
/// line breaks. Reading stops at the limit, so a long file costs no more than its first records.
fn csv_records(t: &str, limit: usize) -> Vec<Vec<String>> {
    let mut records: Vec<Vec<String>> = Vec::new();
    // Blank lines (such as the one a trailing line break leaves) are not records, but a
    // quoted empty value is a record that clears a field.
    let mut keep = |record: Vec<String>, has_quotes: bool| {
        if has_quotes || !matches!(record.as_slice(), [only] if only.is_empty()) {
            records.push(record);
        }
        records.len() >= limit
    };
    let mut record = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut has_quotes = false;
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => {
                quoted = !quoted;
                has_quotes = true;
            }
            ',' if !quoted => record.push(std::mem::take(&mut cur)),
            '\r' if !quoted && chars.peek() == Some(&'\n') => {}
            '\n' if !quoted => {
                record.push(std::mem::take(&mut cur));
                if keep(std::mem::take(&mut record), std::mem::take(&mut has_quotes)) {
                    return records;
                }
            }
            c => cur.push(c),
        }
    }
    record.push(cur);
    keep(record, has_quotes);
    records
}

/// The first `limit` records of CSV or tab-delimited form data, the field names first, for filling
/// a form once per row (a single import takes only the first row). The format is told apart as a
/// single import tells it; blank lines are not records.
pub fn table_records(text: &str, limit: usize) -> Vec<Vec<String>> {
    let t = text.trim_start_matches('\u{feff}');
    let tsv = || -> Vec<Vec<String>> {
        t.lines().filter(|line| !line.is_empty()).take(limit).map(|line| line.split('\t').map(str::to_string).collect()).collect()
    };
    if has_tab_delimiter(t) {
        return tsv();
    }
    let records = csv_records(t, limit);
    // Text exported from a one-field form has no tab to show for it (#1321), as in `import_table`.
    if matches!(records.as_slice(), [head, row, ..] if head.len() == 1 && row.len() > 1) { tsv() } else { records }
}

/// Tab-delimited text: a row of names, a row of values.
fn tab_delimited(t: &str) -> Result<Vec<(String, Vec<String>)>, DataError> {
    let mut lines = t.lines();
    let (Some(head), Some(row)) = (lines.next(), lines.next()) else { return Err(DataError::UnknownFormat) };
    Ok(head.split('\t').map(str::to_string).zip(row.split('\t')).map(|(k, v)| (k, vec![v.to_string()])).collect())
}

/// Import comments and/or field values from XFDF, FDF, XML, CSV or tab-delimited text
/// (detected from the content). All or nothing: on an error `doc` is left as it was.
pub fn import(doc: &mut Document, bytes: &[u8]) -> Result<Report, DataError> {
    let mut work = doc.clone();
    let report = import_into(&mut work, bytes)?;
    *doc = work;
    Ok(report)
}

fn import_into(doc: &mut Document, bytes: &[u8]) -> Result<Report, DataError> {
    let report = if bytes.starts_with(b"%FDF") {
        import_fdf(doc, bytes)?
    } else {
        let text = String::from_utf8_lossy(bytes);
        let t = text.trim_start_matches('\u{feff}').trim_start();
        if t.starts_with("<?xml") || t.starts_with("<xfdf") || t.starts_with('<') {
            match import_xfdf(doc, t) {
                Err(DataError::UnknownFormat) => import_table(doc, t)?,
                other => other?,
            }
        } else {
            import_table(doc, &text)?
        }
    };
    if report.comments == 0 && report.fields == 0 && report.rejected.is_empty() {
        return Err(DataError::NothingImported);
    }
    Ok(report)
}
