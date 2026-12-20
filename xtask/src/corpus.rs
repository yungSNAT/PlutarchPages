//! The pdf.js test corpus, pinned to one commit and verified by content (clean-room.md: shared
//! fixtures are "fetched pinned by commit and sha256-verified").
//!
//! Why this exists: the corpus is the evidence behind "963 of 983 files open with 0 crashes" and
//! behind the robustness baseline in `xtask/baselines/pdfjs.json`. Fetching upstream `HEAD`
//! instead of a fixed commit means those numbers describe a moving target — a file added or
//! changed upstream silently shifts the result, and a compromised upstream is never noticed. The
//! corpus is never committed here (it is git-ignored, and its files keep their own terms); only
//! the pin is.
//!
//! Verification is two-layer. The **commit** fixes which tree we asked for. The **manifest
//! digest** fixes what actually landed on disk: one `<sha256>  <path>` line per file, sorted by
//! path, then one sha256 over that text. Git's own object ids are SHA-1, so the manifest is what
//! makes this a sha256 check rather than a SHA-1 one.
//!
//! `cargo xtask corpus` fetches and verifies; `--update-pin` re-records the constants below after
//! a deliberate bump. A successful verification writes `corpus/pdfjs/.pdfcraft-corpus.json`, the
//! stamp that corpus tests look for so they never run against an unverified tree.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};

use crate::assets::sha256_hex;
use crate::gates::root;

/// The pdf.js commit the corpus is pinned to. Bump deliberately, with `--update-pin`, and say in
/// the commit message why.
pub const PDFJS_COMMIT: &str = "5d923c9600b1da6772cca2e167356b13b8a9aa9e";

/// sha256 over the manifest of `test/pdfs` at [`PDFJS_COMMIT`]. See the module docs.
pub const PDFJS_MANIFEST_SHA256: &str = "692bfde052a16b191314da14e770178436b7c412f29d3d6cc0d9824b1e6be494";

/// How many files the manifest covered when the pin was recorded. A sanity check that a partial
/// or empty checkout can't pass as a match.
pub const PDFJS_FILES: usize = 1455;

/// The stamp a verified fetch leaves behind, named so tests can look for it.
pub const STAMP: &str = ".pdfcraft-corpus.json";

/// `corpus/pdfjs`, the checkout.
pub fn checkout() -> PathBuf {
    root().join("corpus").join("pdfjs")
}

/// `corpus/pdfjs/test/pdfs`, the PDFs themselves.
pub fn pdfs() -> PathBuf {
    checkout().join("test").join("pdfs")
}

/// Every regular file under `dir`, as paths relative to it with `/` separators, sorted. Symbolic
/// links and directories are not followed or included, so the manifest describes real bytes.
fn files_under(dir: &Path) -> anyhow::Result<Vec<(String, PathBuf)>> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).with_context(|| format!("reading {}", d.display()))? {
            let path = entry?.path();
            // `symlink_metadata` does not follow links, so a link is skipped rather than hashed
            // through to wherever it points.
            let meta = std::fs::symlink_metadata(&path)?;
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                let rel = path.strip_prefix(dir).unwrap_or(&path).to_string_lossy().replace('\\', "/");
                out.push((rel, path));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// The manifest digest of `dir` and the number of files it covers.
pub fn manifest(dir: &Path) -> anyhow::Result<(String, usize)> {
    let files = files_under(dir)?;
    let mut text = String::with_capacity(files.len() * 80);
    for (rel, path) in &files {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        text.push_str(&sha256_hex(&bytes));
        text.push_str("  ");
        text.push_str(rel);
        text.push('\n');
    }
    Ok((sha256_hex(text.as_bytes()), files.len()))
}

/// What a check of the corpus on disk found.
#[derive(Debug, PartialEq)]
pub enum State {
    /// Nothing fetched. Corpus tests skip; the sweep refuses to run.
    Absent,
    /// Present and matching the pin.
    Verified { files: usize },
    /// Present but not what the pin describes. Never silently ignored.
    Mismatch { detail: String },
}

const PDFJS_ORIGIN: &str = "https://github.com/mozilla/pdf.js.git";

struct Pin<'a> {
    origin: &'a str,
    commit: &'a str,
    manifest_sha256: &'a str,
    files: usize,
}

const PDFJS_PIN: Pin<'static> = Pin { origin: PDFJS_ORIGIN, commit: PDFJS_COMMIT, manifest_sha256: PDFJS_MANIFEST_SHA256, files: PDFJS_FILES };

/// Check the corpus on disk against the pin, without fetching.
pub fn state() -> anyhow::Result<State> {
    state_in(&pdfs(), &PDFJS_PIN)
}

fn state_in(dir: &Path, pin: &Pin<'_>) -> anyhow::Result<State> {
    if !dir.is_dir() {
        return Ok(State::Absent);
    }
    let (digest, files) = manifest(dir)?;
    if files != pin.files {
        return Ok(State::Mismatch { detail: format!("{files} files on disk, the pin records {}", pin.files) });
    }
    if digest != pin.manifest_sha256 {
        return Ok(State::Mismatch { detail: format!("manifest sha256 is {digest}, the pin records {}", pin.manifest_sha256) });
    }
    Ok(State::Verified { files })
}

fn git(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.current_dir(dir);
    c
}

fn run(cmd: &mut Command, what: &str) -> anyhow::Result<()> {
    let status = cmd.status().with_context(|| format!("running {what}"))?;
    if !status.success() {
        bail!("{what} failed with {status}");
    }
    Ok(())
}

fn capture(cmd: &mut Command, what: &str) -> anyhow::Result<String> {
    let out = cmd.output().with_context(|| format!("running {what}"))?;
    if !out.status.success() {
        bail!("{what} failed with {}", out.status);
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Set up the checkout. `core.autocrlf=false` and `core.eol=lf` matter: with the global
/// `autocrlf=true` this repository uses, git would rewrite line endings on checkout and the same
/// commit would produce different bytes — and so a different manifest digest — on Windows than on
/// Linux. The pin has to mean the same thing everywhere.
fn init_with(dir: &Path, origin: &str) -> anyhow::Result<()> {
    run(git(dir).args(["init", "-q"]), "git init")?;
    run(git(dir).args(["config", "core.autocrlf", "false"]), "git config core.autocrlf")?;
    run(git(dir).args(["config", "core.eol", "lf"]), "git config core.eol")?;
    run(git(dir).args(["remote", "add", "origin", origin]), "git remote add")?;
    run(git(dir).args(["sparse-checkout", "set", "test/pdfs"]), "git sparse-checkout set")?;
    Ok(())
}

/// Fetch exactly `commit` from `origin` into `dir`, without the history or the blobs we don't need.
fn fetch_in(dir: &Path, origin: &str, commit: &str) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    if !dir.join(".git").is_dir() {
        init_with(dir, origin)?;
    }
    // Asking for one commit by id: GitHub serves these, and it keeps the fetch to the tree we
    // pinned rather than whatever HEAD happens to be.
    run(git(dir).args(["fetch", "-q", "--depth", "1", "--filter=blob:none", "origin", commit]), "git fetch")?;
    run(git(dir).args(["checkout", "-q", "--force", commit]), "git checkout")?;
    Ok(())
}

/// Write the stamp that corpus tests look for.
fn write_stamp_in(dir: &Path, origin: &str, commit: &str, digest: &str, files: usize) -> anyhow::Result<()> {
    let stamp = serde_json::json!({
        "source": origin,
        "commit": commit,
        "manifest_sha256": digest,
        "files": files,
    });
    std::fs::write(dir.join(STAMP), serde_json::to_string_pretty(&stamp)? + "\n")?;
    Ok(())
}

/// `cargo xtask corpus [--update-pin]`.
pub fn run_cmd(args: &[String]) -> anyhow::Result<()> {
    run_cmd_in(&checkout(), &PDFJS_PIN, args)
}

fn run_cmd_in(dir: &Path, pin: &Pin<'_>, args: &[String]) -> anyhow::Result<()> {
    let mut update = false;
    for arg in args {
        match arg.as_str() {
            "--update-pin" => update = true,
            other => anyhow::bail!("unexpected argument `{other}`\nUsage: cargo xtask corpus [--update-pin]"),
        }
    }
    let pdf_dir = dir.join("test").join("pdfs");

    if update {
        // Bumping on purpose: take whatever the default branch points at now, record it, and
        // print the constants to paste back. Nothing is verified against the old pin.
        std::fs::create_dir_all(dir)?;
        if !dir.join(".git").is_dir() {
            init_with(dir, pin.origin)?;
        }
        run(git(dir).args(["fetch", "-q", "--depth", "1", "--filter=blob:none", "origin", "HEAD"]), "git fetch HEAD")?;
        run(git(dir).args(["checkout", "-q", "--force", "FETCH_HEAD"]), "git checkout FETCH_HEAD")?;
        let commit = capture(git(dir).args(["rev-parse", "HEAD"]), "git rev-parse")?;
        let (digest, files) = manifest(&pdf_dir)?;
        write_stamp_in(dir, pin.origin, &commit, &digest, files)?;
        println!(
            "Pin these in xtask/src/corpus.rs, and say in the commit message why the bump:\n\n\
             pub const PDFJS_COMMIT: &str = \"{commit}\";\n\
             pub const PDFJS_MANIFEST_SHA256: &str = \"{digest}\";\n\
             pub const PDFJS_FILES: usize = {files};\n"
        );
        return Ok(());
    }

    match state_in(&pdf_dir, pin)? {
        State::Verified { files } => {
            println!("corpus/pdfjs already present and verified: {files} files at {}", pin.commit);
            write_stamp_in(dir, pin.origin, pin.commit, pin.manifest_sha256, files)?;
            return Ok(());
        }
        State::Mismatch { detail } => {
            // Re-fetching can repair a half-finished checkout, so say what was wrong and carry on
            // to the fetch; the check after it is the one that decides.
            println!("corpus/pdfjs does not match the pin ({detail}); re-fetching");
        }
        State::Absent => {}
    }

    fetch_in(dir, pin.origin, pin.commit)?;

    let head = capture(git(dir).args(["rev-parse", "HEAD"]), "git rev-parse")?;
    if head != pin.commit {
        bail!("checked out {head}, expected {}", pin.commit);
    }
    match state_in(&pdf_dir, pin)? {
        State::Verified { files } => {
            write_stamp_in(dir, pin.origin, pin.commit, pin.manifest_sha256, files)?;
            println!(
                "corpus/pdfjs verified: {files} files at {}\n  \
                 manifest sha256 {}\n  \
                 git-ignored and never committed; individual files keep their own terms",
                pin.commit, pin.manifest_sha256
            );
            Ok(())
        }
        State::Absent => bail!("the fetch left no {} directory", pdf_dir.display()),
        State::Mismatch { detail } => bail!(
            "corpus does not match the pin after fetching: {detail}\n\
             Upstream may have changed, or the checkout is damaged. Delete corpus/pdfjs and retry; \
             if it still differs, the pin needs a deliberate bump with `--update-pin`."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pdfcraft-corpus-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("temp dir");
        d
    }

    #[test]
    fn manifest_is_stable_and_order_independent() {
        let a = tmp("order-a");
        std::fs::create_dir_all(a.join("sub")).expect("sub");
        std::fs::write(a.join("b.pdf"), b"two").expect("write");
        std::fs::write(a.join("a.pdf"), b"one").expect("write");
        std::fs::write(a.join("sub/c.pdf"), b"three").expect("write");
        let first = manifest(&a).expect("manifest");

        // The same bytes written in a different order hash the same: the manifest sorts by path.
        let b = tmp("order-b");
        std::fs::create_dir_all(b.join("sub")).expect("sub");
        std::fs::write(b.join("sub/c.pdf"), b"three").expect("write");
        std::fs::write(b.join("a.pdf"), b"one").expect("write");
        std::fs::write(b.join("b.pdf"), b"two").expect("write");
        assert_eq!(first, manifest(&b).expect("manifest"));
        assert_eq!(first.1, 3);

        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn one_changed_byte_changes_the_digest() {
        let d = tmp("changed");
        std::fs::write(d.join("a.pdf"), b"one").expect("write");
        let before = manifest(&d).expect("manifest");
        std::fs::write(d.join("a.pdf"), b"onX").expect("write");
        let after = manifest(&d).expect("manifest");
        assert_ne!(before.0, after.0, "a changed byte must change the manifest digest");
        assert_eq!(before.1, after.1, "the file count is unchanged");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_renamed_file_changes_the_digest() {
        let d = tmp("renamed");
        std::fs::write(d.join("a.pdf"), b"one").expect("write");
        let before = manifest(&d).expect("manifest");
        std::fs::rename(d.join("a.pdf"), d.join("b.pdf")).expect("rename");
        let after = manifest(&d).expect("manifest");
        assert_ne!(before.0, after.0, "the path is part of the manifest, not just the bytes");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_added_file_changes_the_count() {
        let d = tmp("added");
        std::fs::write(d.join("a.pdf"), b"one").expect("write");
        assert_eq!(manifest(&d).expect("manifest").1, 1);
        std::fs::write(d.join("b.pdf"), b"two").expect("write");
        assert_eq!(manifest(&d).expect("manifest").1, 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_empty_directory_hashes_without_failing() {
        let d = tmp("empty");
        let (digest, files) = manifest(&d).expect("manifest");
        assert_eq!(files, 0);
        assert_eq!(digest, sha256_hex(b""), "an empty manifest is the digest of no text");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_missing_directory_is_absent_not_a_failure() {
        let d = tmp("missing");
        let _ = std::fs::remove_dir_all(&d);
        assert!(manifest(&d).is_err(), "manifest of a missing directory is an error the caller reports");
    }

    #[test]
    fn paths_state_git_helpers_and_local_init_work() {
        assert_eq!(checkout(), root().join("corpus").join("pdfjs"));
        assert_eq!(pdfs(), checkout().join("test").join("pdfs"));
        let _ = state().expect("state check succeeds");

        // A file count other than the pin's is a mismatch, whether the rest of the corpus is there
        // or not. Checked here, not in a test of its own, so no other `state` call races it. The
        // extra file and any directory made for it go again; it is not a `.pdf`, so fuzz seeds
        // never pick it up.
        std::fs::create_dir_all(pdfs()).expect("corpus dir");
        let extra = pdfs().join(format!("pdfcraft-corpus-test-{}.txt", std::process::id()));
        std::fs::write(&extra, b"not the pin").expect("extra file");
        let found = state();
        std::fs::remove_file(&extra).expect("remove the extra file");
        for made in [pdfs(), checkout().join("test"), checkout(), root().join("corpus")] {
            let _ = std::fs::remove_dir(made);
        }
        let wanted = format!("files on disk, the pin records {PDFJS_FILES}");
        assert!(matches!(&found, Ok(State::Mismatch { detail }) if detail.ends_with(&wanted)), "{found:?}");

        let blocked = crate::gates::PrivateDir::new("corpus-blocked").unwrap();
        let blocked_file = blocked.path().join("corpus");
        std::fs::write(&blocked_file, b"not a dir").expect("block corpus dir");
        let res = run_cmd_in(&blocked_file.join("pdfjs"), &PDFJS_PIN, &[]);
        assert!(res.is_err());

        let dir = crate::gates::PrivateDir::new("corpus-git-init").unwrap();
        run(git(dir.path()).args(["--version"]), "git version").unwrap();
        assert!(run(git(dir.path()).args(["--no-such-flag"]), "bad git").is_err());
        let ver = capture(git(dir.path()).args(["--version"]), "git version").unwrap();
        assert!(ver.contains("git version"), "{ver}");
        assert!(capture(git(dir.path()).args(["--no-such-flag"]), "bad git").is_err());

        init_with(dir.path(), PDFJS_ORIGIN).unwrap();
        assert_eq!(capture(git(dir.path()).args(["config", "--get", "core.autocrlf"]), "autocrlf").unwrap(), "false");
        assert_eq!(capture(git(dir.path()).args(["config", "--get", "core.eol"]), "eol").unwrap(), "lf");
        assert_eq!(capture(git(dir.path()).args(["remote", "get-url", "origin"]), "origin").unwrap(), "https://github.com/mozilla/pdf.js.git");
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_skipped_and_run_cmd_in_covers_fetch_update_and_errors() {
        let dir = crate::gates::PrivateDir::new("corpus-local-remote").expect("temp dir");

        // Symlinks are skipped by files_under.
        let sym_dir = dir.path().join("sym");
        std::fs::create_dir_all(&sym_dir).expect("sym dir");
        std::fs::write(sym_dir.join("real.pdf"), b"real").expect("write real");
        std::os::unix::fs::symlink(sym_dir.join("real.pdf"), sym_dir.join("link.pdf")).expect("symlink");
        assert_eq!(manifest(&sym_dir).expect("manifest").1, 1);

        // Local upstream repo with two commits: one without test/pdfs, one with test/pdfs/a.pdf.
        let upstream = dir.path().join("upstream");
        std::fs::create_dir_all(&upstream).expect("upstream dir");
        run(git(&upstream).args(["init", "-q", "-b", "main"]), "init upstream").expect("init");
        run(git(&upstream).args(["config", "user.name", "Corpus Fixture"]), "user.name").expect("name");
        run(git(&upstream).args(["config", "user.email", "fixture@example.invalid"]), "user.email").expect("email");
        run(git(&upstream).args(["config", "uploadpack.allowFilter", "true"]), "allowFilter").expect("allowFilter");
        run(git(&upstream).args(["config", "uploadpack.allowAnySHA1InWant", "true"]), "allowAnySHA1").expect("allowAnySHA1");

        std::fs::write(upstream.join("README.md"), b"empty\n").expect("readme");
        run(git(&upstream).args(["add", "README.md"]), "add readme").expect("add");
        run(git(&upstream).args(["commit", "-qm", "no pdfs"]), "commit 1").expect("commit 1");
        let empty_commit = capture(git(&upstream).args(["rev-parse", "HEAD"]), "rev-parse 1").expect("rev 1");

        std::fs::create_dir_all(upstream.join("test/pdfs")).expect("pdfs dir");
        std::fs::write(upstream.join("test/pdfs/a.pdf"), b"%PDF-1.7\n").expect("a.pdf");
        run(git(&upstream).args(["add", "test/pdfs/a.pdf"]), "add pdf").expect("add pdf");
        run(git(&upstream).args(["commit", "-qm", "add pdf"]), "commit 2").expect("commit 2");
        let pdf_commit = capture(git(&upstream).args(["rev-parse", "HEAD"]), "rev-parse 2").expect("rev 2");
        let (digest, files) = manifest(&upstream.join("test/pdfs")).expect("upstream manifest");
        let origin = crate::demo_pdf::file_url(&upstream);

        let good_pin = Pin { origin: &origin, commit: &pdf_commit, manifest_sha256: &digest, files };

        // 1. Fresh checkout fetch + verify.
        let co = dir.path().join("checkout");
        run_cmd_in(&co, &good_pin, &[]).expect("fetch and verify");
        assert!(co.join(STAMP).is_file());

        // 2. Already verified fast path.
        run_cmd_in(&co, &good_pin, &[]).expect("already verified");

        // 3. Mismatch on disk -> re-fetch repairs it.
        std::fs::write(co.join("test/pdfs/a.pdf"), b"tampered").expect("tamper");
        run_cmd_in(&co, &good_pin, &[]).expect("repair mismatch");

        // 4. --update-pin on a fresh checkout, and unknown arguments fail fast through run_cmd.
        assert!(run_cmd(&["--unknown".into()]).unwrap_err().to_string().contains("unexpected argument"));
        let upd = dir.path().join("update-pin");
        run_cmd_in(&upd, &good_pin, &["--update-pin".into()]).expect("update-pin");
        assert!(upd.join(STAMP).is_file());

        // 5. Post-fetch digest mismatch fails.
        let bad_sha = Pin { origin: &origin, commit: &pdf_commit, manifest_sha256: "0000", files };
        let err = run_cmd_in(&dir.path().join("bad-sha"), &bad_sha, &[]).expect_err("bad sha");
        assert!(err.to_string().contains("does not match the pin after fetching"), "{err:#}");

        // 6. Post-fetch missing test/pdfs fails.
        let no_pdfs = Pin { origin: &origin, commit: &empty_commit, manifest_sha256: &digest, files };
        let err = run_cmd_in(&dir.path().join("no-pdfs"), &no_pdfs, &[]).expect_err("no pdfs");
        assert!(err.to_string().contains("the fetch left no"), "{err:#}");

        // 7. Ref name instead of full SHA triggers commit mismatch check on an existing checkout.
        let ref_pin = Pin { origin: &origin, commit: "HEAD", manifest_sha256: "0000", files };
        let err = run_cmd_in(&co, &ref_pin, &[]).expect_err("ref mismatch");
        assert!(err.to_string().contains("checked out"), "{err:#}");
    }
}

#[cfg(test)]
mod tail_cov_tests {
    use super::{Pin, STAMP, capture, git, init_with, manifest, run, run_cmd_in};

    #[test]
    fn update_pin_reuses_existing_git_checkout_without_reinitializing() {
        let dir = crate::gates::PrivateDir::new("corpus-update-existing").expect("temp dir");
        let upstream = dir.path().join("upstream");
        std::fs::create_dir_all(upstream.join("test/pdfs")).expect("upstream dir");
        run(git(&upstream).args(["init", "-q", "-b", "main"]), "init upstream").expect("init");
        run(git(&upstream).args(["config", "user.name", "Corpus Fixture"]), "user.name").expect("name");
        run(git(&upstream).args(["config", "user.email", "fixture@example.invalid"]), "user.email").expect("email");
        run(git(&upstream).args(["config", "uploadpack.allowFilter", "true"]), "allowFilter").expect("allowFilter");
        std::fs::write(upstream.join("test/pdfs/a.pdf"), b"%PDF-1.7\n").expect("a.pdf");
        run(git(&upstream).args(["add", "test/pdfs/a.pdf"]), "add pdf").expect("add pdf");
        run(git(&upstream).args(["commit", "-qm", "add pdf"]), "commit").expect("commit");
        let commit = capture(git(&upstream).args(["rev-parse", "HEAD"]), "rev-parse").expect("rev");
        let (digest, files) = manifest(&upstream.join("test/pdfs")).expect("manifest");
        let origin = crate::demo_pdf::file_url(&upstream);
        let pin = Pin { origin: &origin, commit: &commit, manifest_sha256: &digest, files };

        let upd = dir.path().join("existing");
        std::fs::create_dir_all(&upd).expect("existing dir");
        init_with(&upd, &origin).expect("pre-init git repo");
        run_cmd_in(&upd, &pin, &["--update-pin".into()]).expect("update-pin on existing checkout");
        assert!(upd.join(STAMP).is_file());
    }
}
