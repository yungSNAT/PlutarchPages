//! The migration's failures: an unreadable former file, every staging name taken and a folder
//! that can't be written.

use super::*;

/// A fresh, empty folder under the system's temporary folder, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("pdfcraft-settings-coverage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// Windows reports a path through a file as missing, which the move skips.
#[cfg(unix)]
#[test]
fn a_former_settings_file_that_cannot_be_opened_stops_the_move() {
    let scratch = Scratch::new("unreadable");
    // The former folder is a file, so its app.ron can't be opened, and not because it is missing.
    let legacy = scratch.0.join("legacy");
    std::fs::write(&legacy, b"not a folder").unwrap();
    let home = scratch.0.join("home");
    let result = directory(true, None, Some(legacy), None, Some(home.clone()));
    assert!(result.is_err(), "{result:?}");
    assert!(!home.join(".config/pdfcraft/app.ron").exists());
}

#[test]
fn migration_gives_up_when_every_staging_name_is_taken() {
    let scratch = Scratch::new("taken");
    let source_path = scratch.0.join("source.ron");
    std::fs::write(&source_path, b"(settings)").unwrap();
    let directory = scratch.0.join("pdfcraft");
    std::fs::create_dir_all(&directory).unwrap();
    // Take the names the next 64 attempts would use; another test can only move the counter on.
    let start = STAGING_ID.load(Ordering::Relaxed);
    for id in start..start + 64 {
        std::fs::write(directory.join(format!(".app.ron-migrate-{}-{id}", std::process::id())), b"").unwrap();
    }
    let mut source = std::fs::File::open(&source_path).unwrap();
    let e = migrate(&mut source, &directory, &directory.join("app.ron")).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists, "{e}");
    assert!(!directory.join("app.ron").exists());
}

#[cfg(unix)]
#[test]
fn migration_into_a_read_only_folder_fails_without_a_copy() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new("read-only");
    let source_path = scratch.0.join("source.ron");
    std::fs::write(&source_path, b"(settings)").unwrap();
    let directory = scratch.0.join("pdfcraft");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o500)).unwrap();
    let mut source = std::fs::File::open(&source_path).unwrap();
    let result = migrate(&mut source, &directory, &directory.join("app.ron"));
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    // Root writes anyway; everyone else is refused before anything is staged.
    if let Err(e) = result {
        assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied, "{e}");
        assert!(!directory.join("app.ron").exists());
    }
}
