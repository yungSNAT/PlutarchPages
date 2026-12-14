use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{PACKAGES, SHARED_REV, VENDORED, validate, vendored_base};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

/// What `cargo metadata` reports for this fork: the vendored packages from their local copies,
/// the other Hayro packages from craft-libs at the shared revision, lopdf from its vendor copy.
fn metadata(root: &Path, local: &[&str]) -> Value {
    let git = format!("git+https://github.com/storytold/craft-libs?rev={SHARED_REV}#{SHARED_REV}");
    let mut packages: Vec<Value> = PACKAGES
        .iter()
        .map(|&(name, version)| {
            let manifest = root.join("vendor").join(name).join("Cargo.toml");
            let source = if local.contains(&name) { Value::Null } else { json!(git) };
            json!({ "name": name, "version": version, "id": name, "source": source, "manifest_path": manifest })
        })
        .collect();
    packages
        .push(json!({ "name": "lopdf", "version": "0.45.0", "id": "lopdf", "source": null, "manifest_path": root.join("vendor/lopdf/Cargo.toml") }));
    json!({ "packages": packages, "resolve": { "nodes": [{ "id": "craft-pdf", "features": ["read", "interpret", "raster"] }] } })
}

#[test]
fn the_vendored_craft_pdf_and_hayro_interpret_pass() {
    let root = root();
    assert_eq!(validate(&root, &metadata(&root, VENDORED)), Ok(()));
}

#[test]
fn a_vendored_package_resolved_from_git_fails() {
    // Building craft-libs' own craft-pdf or hayro-interpret would drop the fork's patches.
    let root = root();
    for name in VENDORED {
        let local: Vec<&str> = VENDORED.iter().copied().filter(|n| n != name).collect();
        let err = validate(&root, &metadata(&root, &local)).unwrap_err();
        assert!(err.starts_with(&format!("{name}: expected")), "{err}");
    }
}

#[test]
fn another_hayro_package_from_a_local_copy_fails() {
    let root = root();
    let mut local = VENDORED.to_vec();
    local.push("hayro-syntax");
    let err = validate(&root, &metadata(&root, &local)).unwrap_err();
    assert!(err.starts_with("hayro-syntax: expected"), "{err}");
}

#[test]
fn a_vendored_copy_at_another_base_fails() {
    let at = |rev: &str| format!("# craft-pdf, vendored\n\nBase: `{rev}` (storytold/craft-libs `crates/pdf`).\n");
    assert_eq!(vendored_base("vendor/x/PATCHES.md", &at(SHARED_REV)), Ok(()));
    let stale = vendored_base("vendor/x/PATCHES.md", &at("8e03cd016d42032b867fef6bad86bc69bf2c1920")).unwrap_err();
    assert!(stale.starts_with("vendor/x/PATCHES.md: expected base"), "{stale}");
    assert!(vendored_base("vendor/x/PATCHES.md", "no base line\n").is_err());
}

#[test]
fn a_package_resolved_twice_fails() {
    let root = root();
    let mut metadata = metadata(&root, VENDORED);
    let first = metadata["packages"][0].clone();
    metadata["packages"].as_array_mut().unwrap().push(first.clone());
    let err = validate(&root, &metadata).unwrap_err();
    assert_eq!(err, format!("{}: expected one resolved package, found 2", first["name"].as_str().unwrap()));
}

#[test]
fn another_lopdf_or_a_craft_pdf_without_the_reader_features_fails() {
    let root = root();
    let mut metadata = metadata(&root, VENDORED);
    let lopdf = metadata["packages"].as_array_mut().unwrap().iter_mut().find(|p| p["name"] == "lopdf").unwrap();
    lopdf["version"] = json!("0.46.0");
    let err = validate(&root, &metadata).unwrap_err();
    assert!(err.starts_with("lopdf: expected the existing local vendor/lopdf inspector"), "{err}");

    let mut metadata = self::metadata(&root, VENDORED);
    metadata["resolve"]["nodes"][0]["features"] = json!(["read", "interpret"]);
    let err = validate(&root, &metadata).unwrap_err();
    assert!(err.starts_with("craft-pdf: expected reader features"), "{err}");
    metadata["resolve"]["nodes"][0]["features"] = json!(["read", "interpret", "raster"]);
    assert_eq!(validate(&root, &metadata), Ok(()));
}

#[test]
fn cargo_metadata_that_cannot_start_or_fails_is_reported() {
    let missing = std::env::temp_dir().join(format!("plutarch-pdf-deps-missing-{}", std::process::id()));
    let err = super::run(&missing).unwrap_err();
    assert!(err.starts_with("cargo metadata: "), "{err}");

    // A folder without a Cargo.toml: cargo starts and refuses.
    let empty = std::env::temp_dir().join(format!("plutarch-pdf-deps-empty-{}", std::process::id()));
    std::fs::create_dir_all(&empty).unwrap();
    let err = super::run(&empty).unwrap_err();
    assert!(err.starts_with("cargo metadata: "), "{err}");
    let _ = std::fs::remove_dir_all(empty);
}
