//! Not a test of the trial: it takes GPUI's compiled shaders out of a Windows build, into the results of `./dev ci run-test`. Only Windows can
//! compile them, and with them (`GPUI_SHADERS_DIR`) the Mac builds the Windows program. It starts no window.
#![cfg(windows)]
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, reason = "a test")]

use std::fs;
use std::path::{Path, PathBuf};

/// The first folder below `folder` that holds real shaders.
fn shaders(folder: &Path, deep: u32) -> Option<PathBuf> {
    if fs::metadata(folder.join("quad_vs.cso")).is_ok_and(|file| file.len() > 0) {
        return Some(folder.to_owned());
    }
    let inside = fs::read_dir(folder).ok()?.flatten().map(|entry| entry.path());
    inside
        .filter(|path| deep > 0 && path.is_dir())
        .find_map(|path| shaders(&path, deep - 1))
}

#[test]
fn the_compiled_shaders_go_into_the_results() {
    let results = PathBuf::from(std::env::var_os("PADDOCK_NOT_MEASURED_FILE").expect("only `./dev ci run-test` runs this"));
    let to = results.parent().unwrap().join("shaders");
    let program = std::env::current_exe().unwrap();
    let builds = program.ancestors().map(|above| above.join("build")).filter(|build| build.is_dir());
    let renderers = builds.flat_map(|build| fs::read_dir(build).into_iter().flatten().flatten().map(|entry| entry.path()));
    let mut renderers = renderers.filter(|path| path.file_name().unwrap().to_string_lossy().starts_with("gpui_renderer_d3d11"));
    let from = renderers.find_map(|path| shaders(&path, 3));
    let from = from.unwrap_or_else(|| panic!("no compiled shaders above {}", program.display()));
    fs::create_dir_all(&to).unwrap();
    let mut copied = 0;
    for file in fs::read_dir(&from).unwrap().flatten().map(|entry| entry.path()) {
        if file.extension().is_some_and(|end| end == "cso") {
            fs::copy(&file, to.join(file.file_name().unwrap())).unwrap();
            copied += 1;
        }
    }
    println!("{copied} shaders from {}", from.display());
    assert_eq!(copied, 16, "eight modules with two stages each");
}
