//! Refusals before anything is fetched: a folder git doesn't know and a symlinked destination.

use super::*;

/// A fresh folder outside any repository, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("plutarch-assets-coverage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn listing_files_outside_a_repository_fails() {
    let scratch = Scratch::new("not-a-repo");
    // Where the temporary folder is itself inside a repository, git lists it instead.
    if Command::new("git").args(["rev-parse", "--git-dir"]).current_dir(&scratch.0).output().is_ok_and(|o| o.status.success()) {
        return;
    }
    let error = repo_files(&scratch.0).unwrap_err().to_string();
    assert!(error.contains("git ls-files failed"), "{error}");
}

#[cfg(unix)]
#[test]
fn a_symlinked_destination_is_never_written_through() {
    let scratch = Scratch::new("symlink");
    let target = scratch.0.join("elsewhere.bin");
    std::fs::write(&target, b"keep").unwrap();
    let link = scratch.0.join("model.onnx");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let mut fetched = false;
    let error = fetch_verified("primary", None, &link, &sha256_hex(b"keep"), |_, _| {
        fetched = true;
        Ok(())
    })
    .unwrap_err()
    .to_string();
    assert!(error.contains("refusing to use a symlink"), "{error}");
    assert!(!fetched);
    assert_eq!(std::fs::read(&target).unwrap(), b"keep");
}
