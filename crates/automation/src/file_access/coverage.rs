//! Windows device names, checked by name on every platform, and a path with no top to follow.

use super::*;

#[test]
fn device_names_are_recognised_with_extensions_numbers_and_trailing_spaces() {
    for name in ["CON", "nul", "Aux.txt", "PRN .pdf", "clock$", "CONIN$", "conout$", "COM1", "lpt9.log"] {
        assert!(is_device_name(name), "{name}");
    }
    for name in ["CONSOLE", "COM0", "COM10", "LPT", "report.pdf", "", "nul-file"] {
        assert!(!is_device_name(name), "{name}");
    }
}

#[test]
fn a_relative_path_has_no_top_to_follow_and_counts_as_outside() {
    let root = std::env::temp_dir();
    assert!(matches!(follow("relative/file.pdf", Path::new("relative/file.pdf"), &root), Toward::Outside));
}
