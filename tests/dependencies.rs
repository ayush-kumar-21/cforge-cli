//! The direct dependencies are a deliberate, short list. A new one is a new
//! party to trust with a binary that downloads and unpacks things, so adding
//! one has to be done here on purpose, in the same change, where a reviewer
//! sees it.
const APPROVED: &[&str] = &["dialoguer", "flate2", "lzma-rs", "serde", "tar", "toml", "ureq", "zip"];

fn manifest() -> toml::Table {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
    text.parse().unwrap()
}

#[test]
fn the_direct_dependencies_are_exactly_the_approved_ones() {
    let m = manifest();
    let mut have: Vec<&str> = m["dependencies"].as_table().unwrap().keys().map(String::as_str).collect();
    have.sort();
    assert_eq!(
        have, APPROVED,
        "a dependency was added or removed: update APPROVED in tests/dependencies.rs deliberately"
    );
    assert!(m.get("build-dependencies").is_none(), "build scripts run arbitrary code at build time");
}

#[test]
fn the_xz_decoder_is_pinned_to_the_exact_version_that_was_reviewed() {
    let m = manifest();
    let lzma = &m["dependencies"]["lzma-rs"];
    assert_eq!(lzma["version"].as_str(), Some("=0.3.0"));
    assert_eq!(lzma["default-features"].as_bool(), Some(false), "no optional features (logging, streaming)");
}
