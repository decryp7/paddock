//! Makes the throw-away key and the three update signatures of the Windows tests (`tests/vm/windows.rs`); run by
//! `./dev ci setup-windows-tests prepare`. Test support only: it installs and signs nothing else.
//!
//! - `sign_update make-key --dir <folder>` writes `signing.key` (the throw-away key) and `update.pub` (its public key, Tauri's text form).
//! - `sign_update sign --dir <folder> --installer <file> --product <name>` writes, for the bytes of the installer: `signature.txt` (for
//!   9.9.9 under the product's installer name), `signature-9.9.8.txt` (for 9.9.8) and `signature-other.txt` (9.9.9 under another
//!   product's installer name).

use paddock_updater::signing::{SigningKey, comment, installer_name};
use std::path::PathBuf;

fn value(args: &[String], name: &str) -> Result<String, String> {
    args.windows(2)
        .find(|w| w[0] == name)
        .map(|w| w[1].clone())
        .ok_or_else(|| format!("{name} is needed"))
}

fn run(args: &[String]) -> Result<(), String> {
    let dir = PathBuf::from(value(args, "--dir")?);
    let write = |name: &str, text: &str| {
        std::fs::write(dir.join(name), text).map_err(|e| format!("{name}: {e}"))
    };
    match args.first().map(String::as_str) {
        Some("make-key") => {
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let key = SigningKey::generate()?;
            write("signing.key", &key.to_line())?;
            write("update.pub", &key.public_text())
        }
        Some("sign") => {
            let key = SigningKey::from_line(
                &std::fs::read_to_string(dir.join("signing.key"))
                    .map_err(|e| format!("signing.key: {e}"))?,
            )?;
            let installer = value(args, "--installer")?;
            let data = std::fs::read(&installer).map_err(|e| format!("{installer}: {e}"))?;
            let product = value(args, "--product")?;
            write(
                "signature.txt",
                &key.sign(&data, &comment(&installer_name(&product, "9.9.9"), "9.9.9")),
            )?;
            write(
                "signature-9.9.8.txt",
                &key.sign(&data, &comment(&installer_name(&product, "9.9.8"), "9.9.8")),
            )?;
            write(
                "signature-other.txt",
                &key.sign(
                    &data,
                    &comment(&installer_name("OtherApp", "9.9.9"), "9.9.9"),
                ),
            )
        }
        _ => Err(
            "usage: sign_update make-key|sign --dir <folder> [--installer <file> --product <name>]"
                .into(),
        ),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("sign_update: {e}");
        std::process::exit(1);
    }
}
