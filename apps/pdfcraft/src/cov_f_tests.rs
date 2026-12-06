//! The control channel's command-line options as the launch resolves them.

use super::control_options;

#[test]
fn no_port_means_no_control_channel() {
    assert_eq!(control_options(None, None, None), Ok(None));
}

#[test]
fn a_port_that_is_not_a_number_is_refused() {
    let error = control_options(Some("ledger".into()), Some("s3cret".into()), None).unwrap_err();
    assert!(error.contains("ledger") && error.contains("<PORT>"), "{error}");
}

#[test]
fn a_port_needs_a_token_or_a_token_file() {
    let error = control_options(Some("4567".into()), None, None).unwrap_err();
    assert!(error.contains("needs") && error.contains("<TOKEN>") && error.contains("<FILE>"), "{error}");
}

#[test]
fn a_port_and_a_token_open_the_channel_with_that_token() {
    let token = "0123456789abcdef".repeat(4);
    assert_eq!(control_options(Some("4567".into()), Some(token.clone()), None), Ok(Some((4567, token))));
}

#[test]
fn a_token_that_is_not_64_hexadecimal_characters_is_refused() {
    let error = control_options(Some("4567".into()), Some("s3cret-ledger".into()), None).unwrap_err();
    assert!(error.contains("64 hexadecimal"), "{error}");
}
