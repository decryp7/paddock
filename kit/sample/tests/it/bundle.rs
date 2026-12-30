//! `bundle.toml` and the program say the same: macOS starts the one that `bundle.toml` names, and hands it the links named there.

use paddock_bundle::Source;
use paddock_sample::SPEC;
use std::path::Path;

#[test]
fn bundle_toml_names_the_app_as_the_program_does() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("bundle.toml");
    let source = Source::open(&file, SPEC.version.parse().unwrap()).unwrap();
    let manifest = &source.manifest;
    assert_eq!((manifest.name.as_str(), manifest.program.as_str()), (SPEC.name, SPEC.id));
    assert_eq!(manifest.links, SPEC.schemes);
    paddock_bundle::macos::items(&source).unwrap();
}
