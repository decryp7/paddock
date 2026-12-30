//! Gives the program for Windows its version and its icon, and the one for Linux the place of the libraries in its AppImage.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    paddock_bundle::linux::build("bundle.toml")?;
    Ok(paddock_bundle::windows::build("bundle.toml")?)
}
