//! `cargo xtask demo-pdf`: build the PdfCraft showcase PDF.
//!
//! 1. Render a procedural PNG and fill the placeholders in `assets/demo/showcase.html`.
//! 2. Print the HTML with headless Chrome (tagged PDF, outline from headings).
//! 3. Post-process with `lopdf`: turn marker links into annotations, append an
//!    AcroForm page, add layers, page labels, attachments, metadata and outline.

mod annots;
mod chrome;
mod form;
mod pdf;
mod postprocess;
mod raster;
mod viewers;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

const USAGE: &str = "Usage: cargo xtask demo-pdf [--chrome <path>] [--out <file.pdf>]";

pub fn run(args: &[String]) -> Result<()> {
    let mut chrome_override = None;
    let mut out_override = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--chrome" => chrome_override = Some(PathBuf::from(it.next().context(USAGE)?)),
            "--out" => out_override = Some(PathBuf::from(it.next().context(USAGE)?)),
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            other => bail!("unexpected argument `{other}`\n{USAGE}"),
        }
    }

    run_in(&repo_root(), chrome_override.as_deref(), out_override.as_deref())
}

fn run_in(root: &Path, chrome_override: Option<&Path>, out_override: Option<&Path>) -> Result<()> {
    let chrome = chrome::find(chrome_override)?;
    let out = out_override.map_or_else(|| root.join("dist/demo/pdfcraft-showcase.pdf"), Path::to_path_buf);
    let build = root.join("dist/demo/build");
    fs::create_dir_all(&build).with_context(|| format!("creating {}", build.display()))?;
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent)?;
    }

    // Fonts: only the pinned, openly licensed files listed in ATTRIBUTION.toml (clean-room.md and licences.md).
    let manifest = crate::assets::load(root)?;
    let fonts = root.join("target/demo-fonts");
    crate::assets::fetch_all(&manifest, &fonts, "font")?;

    println!("demo-pdf: rendering raster");
    let png = raster::mandelbrot_png(640)?;
    fs::write(build.join("mandelbrot.png"), &png)?;

    let source = root.join("assets/demo/showcase.html");
    let html = fs::read_to_string(&source).with_context(|| format!("reading {}", source.display()))?;
    let html = html
        .replace("{{ASSETS}}", &file_url(&root.join("assets")))
        .replace("{{FONTS}}", &file_url(&fonts))
        .replace("{{MANDELBROT_PNG}}", &format!("data:image/png;base64,{}", raster::base64(&png)));
    let html_path = build.join("showcase.html");
    fs::write(&html_path, html)?;

    println!("demo-pdf: printing with {}", chrome.display());
    let raw = build.join("chrome.pdf");
    chrome::print_to_pdf(&chrome, &html_path, &raw, &build.join("chrome.log"))?;

    println!("demo-pdf: post-processing");
    let mut doc = lopdf::Document::load(&raw).with_context(|| format!("loading {}", raw.display()))?;
    let summary = postprocess::enhance(&mut doc, pdf::Stamp::now())?;
    doc.compress();
    let foreign = foreign_fonts(&doc);
    if !foreign.is_empty() {
        bail!("the PDF embeds fonts that are not in ATTRIBUTION.toml (Chrome fell back to system fonts; AGENTS.md §1): {}", foreign.join(", "));
    }
    doc.save(&out).with_context(|| format!("writing {}", out.display()))?;

    println!(
        "demo-pdf: wrote {} ({} pages, {} annotations, {} form fields, outline: {})",
        out.display(),
        summary.pages,
        summary.annotations,
        summary.fields,
        summary.outline
    );
    Ok(())
}

/// The workspace root (the parent of this crate's manifest directory).
fn repo_root() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = manifest.canonicalize().unwrap_or_else(|_| manifest.to_path_buf());
    manifest.parent().map(Path::to_path_buf).unwrap_or(manifest)
}

/// A `file://` URL for an absolute path, percent-encoding unsafe bytes.
pub(crate) fn file_url(path: &Path) -> String {
    let abs = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mut s = abs.to_string_lossy().replace('\\', "/");
    // Windows `canonicalize` returns a verbatim `\\?\C:\...` path; after the slash swap that is
    // `//?/C:/...`, which must not be mistaken for an absolute Unix path, or the URL Chrome is
    // handed becomes `file:////?/C:/...` and it prints one blank page instead of the document.
    if let Some(rest) = s.strip_prefix("//?/") {
        s = rest.to_string();
    }
    let mut url = String::from(if s.starts_with('/') { "file://" } else { "file:///" });
    for byte in s.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' | b':' => url.push(byte as char),
            _ => url.push_str(&format!("%{byte:02X}")),
        }
    }
    url
}

/// PostScript-name prefixes of the fonts the showcase may embed: the OFL fonts in
/// ATTRIBUTION.toml. Standard-14 names are allowed only as non-embedded references.
const ALLOWED_FONT_PREFIXES: &[&str] = &[
    "Inter",
    "JetBrainsMono",
    "EBGaramond",
    "PlayfairDisplay",
    "GreatVibes",
    "STIXTwoMath",
    "Amiri",
    "NotoSansHebrew",
    "NotoSansDevanagari",
    "NotoSansThai",
    "NotoSansArmenian",
    "NotoSansGeorgian",
    "NotoSansTamil",
    "CharisSIL",
    "ZCOOLXiaoWei",
    "ShipporiMincho",
    "GowunBatang",
    "NotoColorEmoji",
];
const STANDARD_14: &[&str] = &[
    "Helvetica",
    "Helvetica-Bold",
    "Helvetica-Oblique",
    "Helvetica-BoldOblique",
    "Times-Roman",
    "Times-Bold",
    "Times-Italic",
    "Times-BoldItalic",
    "Courier",
    "Courier-Bold",
    "Courier-Oblique",
    "Courier-BoldOblique",
    "Symbol",
    "ZapfDingbats",
];

/// Fonts in the document that are not allowed, as "name (embedded|referenced)".
fn foreign_fonts(doc: &lopdf::Document) -> Vec<String> {
    let mut bad = std::collections::BTreeSet::new();
    for obj in doc.objects.values() {
        let Ok(d) = obj.as_dict() else { continue };
        if d.get(b"Type").and_then(|t| t.as_name()).ok() != Some(b"Font") {
            continue;
        }
        let subtype = d.get(b"Subtype").and_then(|t| t.as_name()).unwrap_or(b"");
        if subtype == b"Type0" {
            continue; // checked through its descendant CIDFont
        }
        let name = d.get(b"BaseFont").and_then(|n| n.as_name()).map(|n| String::from_utf8_lossy(n).into_owned()).unwrap_or_default();
        // Strip the subset tag ("ABCDEF+Name").
        let plain = match name.split_once('+') {
            Some((tag, rest)) if tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_uppercase()) => rest.to_string(),
            _ => name.clone(),
        };
        let embedded = d
            .get(b"FontDescriptor")
            .ok()
            .and_then(|r| r.as_reference().ok())
            .and_then(|r| doc.get_dictionary(r).ok())
            .is_some_and(|fd| fd.has(b"FontFile") || fd.has(b"FontFile2") || fd.has(b"FontFile3"));
        let allowed = if subtype == b"Type3" {
            // Chrome emits colour-emoji glyphs as Type 3 fonts named after the source font.
            plain.is_empty() || ALLOWED_FONT_PREFIXES.iter().any(|p| plain.starts_with(p))
        } else if embedded {
            ALLOWED_FONT_PREFIXES.iter().any(|p| plain.starts_with(p))
        } else {
            STANDARD_14.contains(&plain.as_str())
        };
        if !allowed {
            bad.insert(format!("{plain} ({})", if embedded { "embedded" } else { "referenced" }));
        }
    }
    bad.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On Windows `canonicalize` returns a verbatim `\?\C:\...` path; the URL must not carry the
    /// `//?/` prefix over (regression test for `file:////?/C:/...`, which Chrome prints as one
    /// blank page).
    #[test]
    fn file_url_has_no_verbatim_prefix() {
        let url = file_url(&std::env::temp_dir());
        assert!(!url.contains("//?/"), "{url}");
        assert!(url.starts_with("file:///"), "{url}");
    }

    #[test]
    fn run_handles_help_and_argument_errors() {
        assert!(run(&["--help".into()]).is_ok());
        assert!(run(&["-h".into()]).is_ok());
        assert!(run(&["--chrome".into()]).is_err());
        assert!(run(&["--out".into()]).is_err());
        assert!(run(&["--chrome".into(), "c".into(), "--out".into(), "o".into(), "--help".into()]).is_ok());
        let err = run(&["--unknown".into()]).unwrap_err();
        assert!(err.to_string().contains("unexpected argument"));
        let dir = crate::gates::PrivateDir::new("demo-pdf-missing-chrome").expect("temp dir");
        let missing = dir.path().join("no-such-chrome");
        let err = run(&["--chrome".into(), missing.to_string_lossy().into_owned()]).expect_err("missing chrome");
        assert!(err.to_string().contains("does not exist"), "{err:#}");
    }

    #[test]
    fn repo_root_and_file_url_encoding_work() {
        let root = repo_root();
        assert!(root.join("Cargo.toml").is_file());

        let encoded = file_url(Path::new("//?/C:/demo dir/file #1.html"));
        assert_eq!(encoded, "file:///C:/demo%20dir/file%20%231.html");
    }

    #[test]
    fn foreign_fonts_classifies_standard_embedded_type0_and_type3_fonts() {
        use lopdf::{Document, Object, dictionary};

        let mut doc = Document::with_version("1.7");
        doc.add_object(Object::Integer(7));
        doc.add_object(dictionary! { "Type" => "Page" });
        // Type0 skipped (checked via descendant CIDFont).
        doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "ForeignType0" });
        // Allowed non-embedded Standard-14 and disallowed non-embedded font.
        doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
        doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "ComicSans" });
        // Allowed and disallowed embedded fonts (with 6-letter subset prefix).
        let stream = doc.add_object(lopdf::Stream::new(lopdf::Dictionary::new(), b"font".to_vec()));
        let fd = doc.add_object(dictionary! { "Type" => "FontDescriptor", "FontFile2" => stream });
        doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "TrueType", "BaseFont" => "ABCDEF+Inter-Regular", "FontDescriptor" => fd });
        doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "TrueType", "BaseFont" => "ABCDEF+ArialMT", "FontDescriptor" => fd });
        // Type3 fonts: unnamed allowed, allowed prefix allowed, foreign prefix flagged.
        doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type3" });
        doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type3", "BaseFont" => "NotoColorEmoji" });
        doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type3", "BaseFont" => "UnknownEmoji" });

        assert_eq!(
            foreign_fonts(&doc),
            vec!["ArialMT (embedded)".to_string(), "ComicSans (referenced)".to_string(), "UnknownEmoji (referenced)".to_string()]
        );
    }

    #[cfg(unix)]
    #[test]
    fn run_in_renders_enhances_and_rejects_foreign_fonts() {
        use std::os::unix::fs::PermissionsExt;

        use lopdf::{Document, Object, dictionary};

        let make_twelve_page_pdf = |foreign: bool| {
            let mut doc = Document::with_version("1.7");
            let pages_id = doc.new_object_id();
            let mut kids = Vec::new();
            for _ in 0..12 {
                let content = doc.add_object(lopdf::Stream::new(lopdf::Dictionary::new(), Vec::new()));
                let page = doc.add_object(dictionary! {
                    "Type" => "Page",
                    "Parent" => pages_id,
                    "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                    "Contents" => content,
                });
                kids.push(Object::Reference(page));
            }
            if foreign {
                doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "ComicSans" });
            }
            doc.objects.insert(pages_id, dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 12 }.into());
            let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set("Root", catalog);
            let mut bytes = Vec::new();
            doc.save_to(&mut bytes).expect("save 12-page pdf");
            bytes
        };

        let dir = crate::gates::PrivateDir::new("demo-pdf-run").expect("temp dir");
        let root = dir.path();
        fs::write(root.join("ATTRIBUTION.toml"), "").expect("write attribution");
        fs::create_dir_all(root.join("assets/demo")).expect("create assets/demo");
        fs::write(root.join("assets/demo/showcase.html"), "<html>{{ASSETS}} {{FONTS}} {{MANDELBROT_PNG}}</html>").expect("write html");
        let template = root.join("template.pdf");
        fs::write(&template, make_twelve_page_pdf(false)).expect("write clean template");

        let chrome = root.join("fake-chrome");
        fs::write(
            &chrome,
            format!("#!/bin/sh\nfor arg do case \"$arg\" in --print-to-pdf=*) pdf=${{arg#*=}} ;; esac; done\ncp '{}' \"$pdf\"\n", template.display()),
        )
        .expect("write fake chrome");
        fs::set_permissions(&chrome, fs::Permissions::from_mode(0o755)).expect("chmod chrome");

        let out = root.join("custom/out.pdf");
        run_in(root, Some(&chrome), Some(&out)).expect("run_in succeeds");
        assert!(out.is_file());

        fs::write(&template, make_twelve_page_pdf(true)).expect("write foreign template");
        let err = run_in(root, Some(&chrome), None).expect_err("foreign font rejected");
        assert!(err.to_string().contains("embeds fonts that are not in ATTRIBUTION.toml"), "{err:#}");
    }
}

#[cfg(test)]
mod tail_cov_tests {
    use std::path::Path;

    use super::run_in;

    #[test]
    fn run_in_skips_parent_creation_for_root_output_path() {
        let dir = crate::gates::PrivateDir::new("demo-pdf-root-out").expect("temp dir");
        let chrome = dir.path().join("chrome-stub");
        std::fs::write(&chrome, b"").expect("chrome stub");
        let err = run_in(dir.path(), Some(&chrome), Some(Path::new("/"))).expect_err("missing ATTRIBUTION.toml");
        assert!(err.to_string().contains("ATTRIBUTION.toml"), "{err:#}");
    }
}
