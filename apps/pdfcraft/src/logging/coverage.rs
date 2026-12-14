//! A log file that stops taking writes, and the logger's flush.

use super::*;

#[test]
fn a_log_file_that_refuses_writes_is_dropped_and_the_app_goes_on() {
    let dir = std::env::temp_dir().join(format!("pdfcraft-logging-coverage-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("read-only.log");
    std::fs::write(&path, b"").unwrap();
    let mut sink = Sink::new(1 << 20);
    // Opened for reading only, so every write fails as a full disk's would.
    sink.attach(File::open(&path).unwrap());
    sink.write("first record\n");
    assert!(sink.file.is_none() && sink.capped);
    sink.write("later records go to standard error only\n");
    assert_eq!(std::fs::read(&path).unwrap(), b"");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn flushing_the_logger_does_nothing_and_never_fails() {
    let logger = AppLogger::new(Filter::parse("info"), false);
    log::Log::flush(&logger);
}
