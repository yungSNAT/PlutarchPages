use super::*;

#[test]
fn startup_migrates_legacy_storage_only_when_current_storage_is_absent() {
    use std::fs;
    use std::os::unix::fs::DirBuilderExt;

    // Cargo's per-target scratch folder, so no other user can plant the path.
    let root = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("pdfcraft-migration-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    for (label, current_exists) in [("fresh", false), ("existing", true)] {
        let home = root.join(label);
        let data = home.join("data");
        let legacy = data.join("printcraft");
        let current = data.join("pdfcraft");
        let runtime = home.join("run");
        fs::create_dir_all(&legacy).unwrap();
        fs::DirBuilder::new().mode(0o700).create(&runtime).unwrap();
        fs::write(legacy.join("prefs.fixture"), b"legacy").unwrap();
        if current_exists {
            fs::create_dir(&current).unwrap();
            fs::write(current.join("prefs.fixture"), b"current").unwrap();
        }
        let out = run_with(
            Command::new(BIN)
                .current_dir(&home)
                .env("HOME", &home)
                .env("XDG_CONFIG_HOME", home.join("config"))
                .env("XDG_DATA_HOME", &data)
                .env("XDG_RUNTIME_DIR", &runtime)
                .env_remove("DISPLAY")
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("WAYLAND_SOCKET"),
            Stdio::null(),
        );
        assert_eq!(out.status.code(), Some(1), "{label}: {}", String::from_utf8_lossy(&out.stderr));
        if current_exists {
            assert_eq!(fs::read(legacy.join("prefs.fixture")).unwrap(), b"legacy");
            assert_eq!(fs::read(current.join("prefs.fixture")).unwrap(), b"current");
        } else {
            assert!(!legacy.exists());
            assert_eq!(fs::read(current.join("prefs.fixture")).unwrap(), b"legacy");
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn handed_off_launch_exits_without_rotating_primary_logs() {
    use std::fs;
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::os::unix::fs::DirBuilderExt as _;
    use std::os::unix::net::UnixListener;

    // Short path under temp_dir so the Unix socket path stays well below Linux's 108-byte sun_path limit.
    let root = std::env::temp_dir().join(format!("pc-ho-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    let data = root.join("data");
    let logs = data.join("pdfcraft/logs");
    let runtime = root.join("run");
    let sock_dir = runtime.join("pdfcraft");
    fs::create_dir_all(&logs).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&runtime).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&sock_dir).unwrap();
    fs::write(logs.join("pdfcraft.log"), b"primary log").unwrap();

    let sock = sock_dir.join("instance.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap()).read_line(&mut line).unwrap();
        stream.write_all(b"ok\n").unwrap();
        line
    });

    let out = run_with(
        Command::new(BIN)
            .arg("report.pdf")
            .current_dir(&root)
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_HOME", &data)
            .env("XDG_RUNTIME_DIR", &runtime)
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("WAYLAND_SOCKET"),
        Stdio::null(),
    );
    assert!(out.status.success(), "{:?} {}", out.status, String::from_utf8_lossy(&out.stderr));
    assert!(server.join().unwrap().contains("report.pdf"));
    assert_eq!(fs::read(logs.join("pdfcraft.log")).unwrap(), b"primary log");
    assert!(!logs.join("pdfcraft.1.log").exists());

    // Without XDG_RUNTIME_DIR, claim returns Alone and proceeds normally (fails here with no display).
    let alone = run_with(
        Command::new(BIN)
            .current_dir(&root)
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_HOME", &data)
            .env_remove("XDG_RUNTIME_DIR")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("WAYLAND_SOCKET"),
        Stdio::null(),
    );
    assert_eq!(alone.status.code(), Some(1), "{}", String::from_utf8_lossy(&alone.stderr));
    fs::remove_dir_all(root).unwrap();
}
