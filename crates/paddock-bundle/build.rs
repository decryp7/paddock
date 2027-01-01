//! The test programs are `paddock-setup` in a test's app, and the bundler refuses one that takes its libraries from beside it.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        for program in ["paddock-bundle-test-program", "paddock-bundle-test-setup"] {
            println!("cargo:rustc-link-arg-bin={program}=/DEPENDENTLOADFLAG:0x800");
        }
    }
}
