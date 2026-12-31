//! The test program stands in for `paddock-setup` too, and the bundler refuses one that takes its libraries from beside it.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=paddock-bundle-test-program=/DEPENDENTLOADFLAG:0x800");
    }
}
