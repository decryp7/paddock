//! Lists the icons of `assets/dyno/icons`, sorted by name, for `src/assets.rs`.

use std::{env, fs, path::Path};

fn main() {
    let folder = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("assets/dyno/icons");
    println!("cargo:rerun-if-changed={}", folder.display());
    let mut names: Vec<_> = fs::read_dir(&folder).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    let rows: String = names.iter().map(|n| format!("({n:?}, include_bytes!({:?})),\n", folder.join(n))).collect();
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("icons.rs"), format!("const ICONS: &[(&str, &[u8])] = &[\n{rows}];\n")).unwrap();
}
