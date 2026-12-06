//! The control channel's token options.

use super::Arguments;

#[test]
fn control_token_options_take_their_values() {
    let parsed = Arguments::parse(["--control-token", "s3cret-ledger", "--control-token-file", "/run/pdfcraft/token"].map(String::from));
    assert_eq!(parsed.control_token.as_deref(), Some("s3cret-ledger"));
    assert_eq!(parsed.control_token_file.as_deref(), Some("/run/pdfcraft/token"));
    // An option at the end with no value names none.
    let parsed = Arguments::parse(["--control-token"].map(String::from));
    assert_eq!(parsed.control_token, None);
}
