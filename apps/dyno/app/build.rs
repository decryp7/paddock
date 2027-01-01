//! Gives the program for Windows its version and its icon.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    Ok(paddock_bundle::windows::build("bundle.toml")?)
}
