//! `cargo xtask screenshots [name…]`: regenerate the README screenshots in `docs/images/`.
//!
//! Every image is a headless render of the real app (`examples/shot.rs`) showing the showcase
//! PDF. That PDF is built only from the OFL fonts and generated artwork in ATTRIBUTION.toml, so
//! the screenshots are contributor-original and policy-compliant (clean-room.md and licences.md). Afterwards the
//! `docs/images/*.png` entries in ATTRIBUTION.toml are rewritten with fresh hashes, and
//! ATTRIBUTION.md is regenerated.
//!
//! The document is opened by a *relative* path so no local directory names (user names) can
//! appear in a screenshot.

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

/// (file stem, title, what it shows, shot arguments after the PDF path).
pub const SCENES: &[(&str, &str, &str, &[&str])] = &[
    ("pdfcraft-viewer", "Viewer with comments", "README hero", &["--panel", "comments", "--zoom", "72"]),
    ("pdfcraft-dark", "Dark theme", "README: themes", &["--theme", "dark", "--panel", "comments", "--page", "11", "--zoom", "80", "--notice", "off"]),
    ("pdfcraft-organize", "Organize pages", "README: organize", &["--organize", "on", "--panel", "none", "--select", "5,6,7"]),
    ("pdfcraft-find", "Find text", "README: search", &["--find", "type", "--page", "4", "--zoom", "90", "--panel", "none", "--notice", "off"]),
    ("pdfcraft-bookmarks", "Bookmarks", "README: navigation", &["--panel", "bookmarks", "--page", "7", "--zoom", "75", "--notice", "off"]),
    ("pdfcraft-forms", "Interactive form", "README: forms", &["--page", "13", "--fields", "on", "--zoom", "80", "--panel", "fields"]),
    ("pdfcraft-layers", "Layers", "README: layers", &["--panel", "layers", "--page", "12", "--zoom", "75", "--notice", "off"]),
    (
        "pdfcraft-scripts",
        "Scripts of the world",
        "README: rendering",
        &["--page", "7", "--zoom", "125", "--left", "closed", "--panel", "none", "--notice", "off"],
    ),
    ("pdfcraft-properties", "Document properties", "README: metadata", &["--dialog", "properties", "--notice", "off"]),
    ("pdfcraft-palette", "Command palette", "README: tools", &["--palette", "page", "--notice", "off"]),
    ("pdfcraft-split", "Split dialog", "README: split", &["--organize", "on", "--panel", "none", "--dialog", "split", "--notice", "off"]),
    ("pdfcraft-tools", "All tools", "README: tool catalogue", &["--tools", "expanded", "--home", "on"]),
    (
        "pdfcraft-twoup",
        "Two-up reading",
        "README: layouts",
        &["--layout", "two-up", "--mode", "read", "--page", "4", "--theme", "dark", "--notice", "off"],
    ),
    ("pdfcraft-ocr-verify", "OCR Verify screen", "README: OCR review", &["--size", "1680x1000", "--ocr-verify", "on"]),
];

const PDF: &str = "dist/demo/pdfcraft-showcase.pdf";

pub fn run(args: &[String]) -> Result<()> {
    let root = crate::assets::root();
    let default_target = root.join("target");
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or(default_target, std::path::PathBuf::from);
    run_in(&root, args, Path::new(env!("CARGO")), &target, crate::demo_pdf::run, crate::assets::run)
}

fn run_in(
    root: &Path,
    args: &[String],
    cargo: &Path,
    target: &Path,
    ensure_pdf: impl FnOnce(&[String]) -> Result<()>,
    refresh_assets: impl FnOnce(&[String]) -> Result<()>,
) -> Result<()> {
    for arg in args {
        if !SCENES.iter().any(|(name, _, _, _)| name == arg) {
            bail!("unknown screenshot scene `{arg}`");
        }
    }
    if !root.join(PDF).is_file() {
        println!("screenshots: building the showcase PDF first");
        ensure_pdf(&[])?;
    }
    let status = Command::new(cargo)
        .args(["build", "--release", "-p", "pdfcraft-ui-egui", "--example", "shot"])
        .current_dir(root)
        .status()
        .context("building the shot example")?;
    if !status.success() {
        bail!("building the shot example failed");
    }
    let shot = target.join("release/examples").join(if cfg!(windows) { "shot.exe" } else { "shot" });
    std::fs::create_dir_all(root.join("docs/images"))?;
    for (name, _, _, scene) in SCENES {
        if !args.is_empty() && !args.iter().any(|a| a == name) {
            continue;
        }
        let out = format!("docs/images/{name}.png");
        let status = Command::new(&shot)
            .arg(&out)
            .arg(PDF)
            .args(["--size", "1440x900", "--scale", "2", "--width", "1600"])
            .args(*scene)
            // Published images show only the embedded, openly licensed fonts (licences.md).
            .env("PDFCRAFT_SYSTEM_FONTS", "0")
            .current_dir(root)
            .status()
            .with_context(|| format!("running shot for {name}"))?;
        if !status.success() {
            bail!("screenshot {name} failed");
        }
    }
    update_attribution(root)?;
    refresh_assets(&["--write".to_string()])
}

/// Replace the `docs/images/` entries of ATTRIBUTION.toml with one per screenshot on disk.
fn update_attribution(root: &Path) -> Result<()> {
    let path = root.join("ATTRIBUTION.toml");
    let text = std::fs::read_to_string(&path)?;
    // Split into the header and `[[…]]` blocks; drop existing screenshot blocks.
    let mut parts: Vec<String> = Vec::new();
    for (i, block) in text.split("\n[[").enumerate() {
        let block = if i == 0 { block.to_string() } else { format!("[[{block}") };
        if block.starts_with("[[asset]]") && block.contains("path = \"docs/images/") {
            continue;
        }
        parts.push(block);
    }
    let mut out = parts.join("\n");
    if !out.ends_with('\n') {
        out.push('\n');
    }
    let mut images: Vec<_> = std::fs::read_dir(root.join("docs/images"))?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    images.sort();
    for file in images.iter().filter(|f| f.ends_with(".png")) {
        let stem = file.trim_end_matches(".png");
        let scene = SCENES.iter().find(|(n, ..)| *n == stem);
        let (title, usage) = scene.map(|(_, t, u, _)| (*t, *u)).unwrap_or(("PdfCraft screenshot", "README"));
        // This fork shows no ArtCraft marks (they were removed under the upstream brand terms), so
        // every screenshot, the home screen included, holds only open or contributor-original material.
        let shows_ocr = scene.is_some_and(|(.., args)| args.windows(2).any(|w| w[0] == "--ocr-verify" && w[1] == "on"));
        let contents = if shows_ocr {
            "Shows only PdfCraft UI, its Lucide icons and a synthetic scanned page built from the embedded fonts, with a real recognition (the OCR models) loaded into the Verify screen"
        } else {
            "Shows only PdfCraft UI, Lucide icons and the showcase PDF built from the [[fetched]] OFL fonts"
        };
        let bytes = std::fs::read(root.join("docs/images").join(file))?;
        out.push_str(&format!(
            "\n[[asset]]\npath = \"docs/images/{file}\"\ntitle = \"PdfCraft screenshot: {title}\"\nauthor = \"PdfCraft contributors (generated by `cargo xtask screenshots`)\"\nsource = \"this repository\"\nlicence = \"MIT OR Apache-2.0\"\nlicence_file = \"LICENSE-MIT\"\nkind = \"image\"\nusage = \"{usage}. {contents}\"\nsha256 = \"{}\"\n",
            crate::assets::sha256_hex(&bytes)
        ));
    }
    std::fs::write(&path, out)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::update_attribution;

    #[test]
    fn update_attribution_replaces_screenshot_blocks_and_handles_all_scene_kinds() {
        let dir = crate::gates::PrivateDir::new("screenshots-attr").unwrap();
        let initial = concat!(
            "# Header\n",
            "\n[[asset]]\npath = \"docs/images/stale.png\"\ntitle = \"Old\"\n",
            "\n[[asset]]\npath = \"assets/icons/keep.svg\"\ntitle = \"Keep\""
        );
        std::fs::write(dir.path().join("ATTRIBUTION.toml"), initial).unwrap();
        let images = dir.path().join("docs/images");
        std::fs::create_dir_all(&images).unwrap();
        std::fs::write(images.join("pdfcraft-viewer.png"), b"viewer-bytes").unwrap();
        std::fs::write(images.join("pdfcraft-ocr-verify.png"), b"ocr-bytes").unwrap();
        std::fs::write(images.join("custom-extra.png"), b"extra-bytes").unwrap();
        std::fs::write(images.join("ignore.txt"), b"not-a-png").unwrap();

        update_attribution(dir.path()).unwrap();

        let updated = std::fs::read_to_string(dir.path().join("ATTRIBUTION.toml")).unwrap();
        assert!(!updated.contains("docs/images/stale.png"), "{updated}");
        assert!(updated.contains("assets/icons/keep.svg"), "{updated}");
        assert!(!updated.contains("ignore.txt"), "{updated}");
        assert!(updated.contains("title = \"PdfCraft screenshot: Viewer with comments\""), "{updated}");
        assert!(updated.contains("built from the [[fetched]] OFL fonts"), "{updated}");
        assert!(updated.contains("title = \"PdfCraft screenshot: OCR Verify screen\""), "{updated}");
        assert!(updated.contains("loaded into the Verify screen"), "{updated}");
        assert!(updated.contains("title = \"PdfCraft screenshot: PdfCraft screenshot\""), "{updated}");
        assert!(updated.contains(&crate::assets::sha256_hex(b"viewer-bytes")));
        assert!(updated.contains(&crate::assets::sha256_hex(b"ocr-bytes")));
        assert!(updated.contains(&crate::assets::sha256_hex(b"extra-bytes")));

        // Running again when the file already ends with a newline leaves the header intact.
        update_attribution(dir.path()).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn run_in_builds_shot_renders_selected_scene_and_handles_failures() {
        use std::os::unix::fs::PermissionsExt;

        let dir = crate::gates::PrivateDir::new("screenshots-run").expect("temp dir");
        let root = dir.path();
        std::fs::write(root.join("ATTRIBUTION.toml"), "# Header\n").expect("write attribution");
        let target = root.join("target");
        let examples = target.join("release/examples");
        std::fs::create_dir_all(&examples).expect("create examples dir");

        let write_script = |path: &std::path::Path, body: &str| {
            std::fs::write(path, format!("#!/bin/sh\n{body}\n")).expect("write script");
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        };
        let cargo_ok = root.join("cargo-ok");
        write_script(&cargo_ok, "exit 0");
        let cargo_fail = root.join("cargo-fail");
        write_script(&cargo_fail, "exit 1");
        let shot = examples.join("shot");
        write_script(&shot, r#"printf 'png-data' > "$1""#);

        assert!(super::run(&["unknown-scene".into()]).unwrap_err().to_string().contains("unknown screenshot scene"));
        let mut built_pdf = false;
        let mut refreshed = false;
        super::run_in(
            root,
            &["pdfcraft-viewer".into()],
            &cargo_ok,
            &target,
            |_| {
                built_pdf = true;
                std::fs::create_dir_all(root.join("dist/demo")).expect("create demo dir");
                std::fs::write(root.join(super::PDF), b"%PDF-1.7\n").expect("write pdf");
                Ok(())
            },
            |args| {
                refreshed = args == ["--write"];
                Ok(())
            },
        )
        .expect("run_in succeeds");
        assert!(built_pdf && refreshed);
        assert!(root.join("docs/images/pdfcraft-viewer.png").is_file());

        let err = super::run_in(root, &["pdfcraft-viewer".into()], &cargo_fail, &target, |_| Ok(()), |_| Ok(())).expect_err("cargo fail");
        assert!(err.to_string().contains("building the shot example failed"), "{err:#}");

        write_script(&shot, "exit 1");
        let err = super::run_in(root, &["pdfcraft-viewer".into()], &cargo_ok, &target, |_| Ok(()), |_| Ok(())).expect_err("shot fail");
        assert!(err.to_string().contains("screenshot pdfcraft-viewer failed"), "{err:#}");

        let blocked = crate::gates::PrivateDir::new("screenshots-blocked").unwrap();
        let pdf_path = blocked.path().join(super::PDF);
        std::fs::create_dir_all(pdf_path.parent().unwrap()).expect("pdf parent");
        std::fs::write(&pdf_path, b"%PDF-1.7\n").expect("stub pdf");
        std::fs::write(blocked.path().join("docs"), b"not a dir").expect("block docs dir");
        let res = super::run_in(blocked.path(), &[], &cargo_ok, &blocked.path().join("target"), |_| Ok(()), |_| Ok(()));
        assert!(res.is_err());
    }
}

#[cfg(test)]
mod tail_cov_tests {
    use super::{PDF, run_in};

    #[test]
    fn run_in_reports_spawn_error_when_shot_binary_is_missing() {
        let dir = crate::gates::PrivateDir::new("screenshots-missing-shot").expect("temp dir");
        let root = dir.path();
        let pdf_path = root.join(PDF);
        std::fs::create_dir_all(pdf_path.parent().unwrap()).expect("pdf parent");
        std::fs::write(&pdf_path, b"%PDF-1.7\n").expect("stub pdf");

        let stub_src = root.join("ok.rs");
        std::fs::write(&stub_src, "fn main() {}\n").expect("write stub source");
        let cargo_ok = root.join("cargo-ok").with_extension(std::env::consts::EXE_EXTENSION);
        let compiled = std::process::Command::new("rustc").arg(&stub_src).arg("-o").arg(&cargo_ok).status().expect("compile stub");
        assert!(compiled.success());

        let err = run_in(root, &["pdfcraft-viewer".into()], &cargo_ok, &root.join("target"), |_| Ok(()), |_| Ok(()))
            .expect_err("missing shot binary fails");
        assert!(err.to_string().contains("running shot for pdfcraft-viewer"), "{err:#}");
    }
}
