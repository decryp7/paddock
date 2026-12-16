//! Four jobs:
//!
//! 1. Embeds the input hash the wrapper builds the tool for (`PADDOCK_DEV_HASH`), so `./dev self hash` can show that the
//!    binary and the wrapper agree. Without the variable (a plain `cargo build`) nothing is embedded.
//! 2. Writes the two lists that name every check from the files that hold them (user decision 2026-11-28, ER-40): each check is its
//!    own `src/check/c<n>.rs` and declares itself once, in its `impl Check`, so nothing else lists it.
//!    - `check_registry.rs` (included by `src/check/mod.rs`): `pub mod c<n>;` and the registry, one entry per `src/check/c<n>.rs`
//!      in id order, each the unit struct `C<n>` of its module.
//!
//! 4. Writes the module lists of `src/lib.rs` and `tests/it/main.rs` (`lib_mods.rs`, `it_mods.rs`): a `mod` line for every file, so a new module or
//!    test file edits no list.
//! 3. Writes the `./dev` command registry (user decision 417): for the commands folder `src/cmd/` and every group folder under it,
//!    the enum of its commands and its `run`, one variant per module (`src/cmd_scan.rs`), so a new command is a new file and no list
//!    is edited. `cli.rs` and each group's `mod.rs` include the result.
//!
//!    The scan reads file names only (never file text), and the files go to `OUT_DIR`, so no committed list exists for two parallel
//!    branches to conflict on. Why a build script and not `inventory` or `linkme` (ER-37): those are two more dependencies that
//!    gather items by linker sections (a known gap on some targets and under LTO) and still need a `mod` line per file; a
//!    `build.rs` is the standard cargo mechanism, is already here, adds nothing to the lockfile and works the same on every OS
//!    and without a network. Its list of modules is cargo's own rerun-if-changed folder scan.
#[path = "src/cmd_scan.rs"]
#[allow(dead_code)]
mod cmd_scan;
#[path = "src/check/scan.rs"]
#[allow(dead_code)]
mod scan;

fn main() {
    println!("cargo:rerun-if-env-changed=PADDOCK_DEV_HASH");
    let manifest = std::path::PathBuf::from(
        std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|e| panic!("build.rs: cargo sets CARGO_MANIFEST_DIR: {e}")),
    );
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap_or_else(|e| panic!("build.rs: cargo sets OUT_DIR: {e}")));
    // The embedded hash goes to a file `src/input_hash.rs` includes, so the source names no `PADDOCK_*` variable by a literal (C175,
    // `option_env!` takes only a literal): empty when the wrapper passed none.
    std::fs::write(out.join("embedded_hash.txt"), std::env::var("PADDOCK_DEV_HASH").unwrap_or_default())
        .unwrap_or_else(|e| panic!("build.rs: cannot write embedded_hash.txt: {e}"));
    println!("cargo:rerun-if-changed=src/check");
    println!("cargo:rerun-if-changed=tests/it");
    println!("cargo:rerun-if-changed=src/cmd");
    println!("cargo:rerun-if-changed=src");
    let write = |name: &str, text: Result<String, String>| {
        let text = text.unwrap_or_else(|e| panic!("build.rs: {e}"));
        std::fs::write(out.join(name), text).unwrap_or_else(|e| panic!("build.rs: cannot write {name}: {e}"));
    };
    write("check_registry.rs", scan::registry_source(&manifest.join("src/check")));
    // The `mod` lines of lib.rs and of the integration tests' main.rs (user decision 417): every file is a module, so no list is edited.
    write(
        "lib_mods.rs",
        cmd_scan::mods_source(&manifest.join("src"), "pub", &["lib", "main", "test_sleeper", "cli"]),
    );
    write("it_mods.rs", cmd_scan::mods_source(&manifest.join("tests/it"), "", &["main"]));
    match cmd_scan::all_sources(&manifest.join("src/cmd")) {
        Ok(files) => files.into_iter().for_each(|(name, text)| write(&name, Ok(text))),
        Err(e) => panic!("build.rs: {e}"),
    }
}
