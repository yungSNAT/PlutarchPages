//! `gsettings` itself, where the runner has it, without depending on the desktop's schema.

#[test]
fn gsettings_output_is_read_when_the_command_succeeds() {
    // `--version` needs no schema; a system without `gsettings` gives None, which launch accepts.
    if let Some(out) = super::gsettings(&["--version"]) {
        assert!(out.len() <= 256, "{out:?}");
        assert!(out.trim().chars().next().is_some_and(|c| c.is_ascii_digit()), "{out:?}");
    }
    assert_eq!(super::gsettings(&["no-such-gsettings-command"]), None);
}
