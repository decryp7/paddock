//! Gives the program for Windows its version and its icon, and `paddock-setup` the link option that its own build.rs gives it.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let is = |name: &str, value: &str| std::env::var(name).as_deref() == Ok(value);
    if is("CARGO_CFG_TARGET_OS", "windows") && is("CARGO_CFG_TARGET_ENV", "msvc") {
        // The bundler refuses a package whose `paddock-setup.exe` takes libraries from beside it.
        println!("cargo:rustc-link-arg-bin=paddock-setup=/DEPENDENTLOADFLAG:0x800");
    }
    Ok(paddock_bundle::windows::build("bundle.toml")?)
}
