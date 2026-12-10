//! The digital ID list reads each ID by its name, and an unusable ID cannot be chosen.

use super::*;

fn id(name: &str, unusable: Option<&str>) -> DigitalIdEntry {
    DigitalIdEntry {
        path: format!("/ids/{name}.p12"),
        name: name.into(),
        issuer: "Example Issuer".into(),
        email: String::new(),
        expires: "2030-01-01".into(),
        unusable: unusable.map(Into::into),
    }
}

#[test]
fn each_id_reads_as_its_name_and_only_usable_ones_are_enabled() {
    let ids = [id("Tess Example", None), id("Store key", Some("The key cannot be used."))];
    let rows = IdRows(&ids);
    assert_eq!((rows.text(0).as_deref(), rows.text(1).as_deref(), rows.text(2)), (Some("Tess Example"), Some("Store key"), None));
    assert_eq!((rows.enabled(0), rows.enabled(1), rows.enabled(2)), (true, false, false));
}
