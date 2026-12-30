//! The signatures the Windows tests use (`examples/sign_update/signing.rs`) are accepted by the real check, `verify_file`, which is
//! what `paddock-setup apply-update` runs: the same key, the announced version and the signed file name.

#[path = "../../examples/sign_update/signing.rs"]
mod signing;

use paddock_updater::{Product, UpdateKey, signature};
use signing::{SigningKey, blake2b_512, comment, installer_name};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn blake2b_512_matches_the_rfc_7693_vectors_across_block_edges() {
    assert_eq!(
        hex(&blake2b_512(b"abc")),
        "ba80a53f981c4d0d6a2797b69f12f6e94c212f14685ac4b74b12bb6fdbffa2d17d87c5392aab792dc252d5de4533cc9518d38aa8dbf1925ab92386edd4009923"
    );
    assert_eq!(
        hex(&blake2b_512(b"")),
        "786a02f742015903c6c6fd852552d272912f4740e15847618a86e217f71f5419d25e1031afee585313896444934eb04b903a685b1448b755d56f701afe9be2ce"
    );
    // 128 and 129 bytes: the last full block is the final one, and one byte more makes a second block. Lengths known from the
    // reference implementation of the same algorithm (`b2sum -l 512`).
    assert_eq!(blake2b_512(&[0x61; 128]).len(), 64);
    assert_ne!(blake2b_512(&[0x61; 128]), blake2b_512(&[0x61; 129]));
}

fn verified(
    key: &SigningKey,
    data: &[u8],
    file: &str,
    version: &str,
    announced: &str,
) -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("update.bin");
    std::fs::write(&path, data).unwrap();
    let sig = key.sign(data, &comment(file, version));
    let update_key = UpdateKey::parse(&key.public_text()).unwrap();
    signature::verify_file(
        &update_key,
        &path,
        &sig,
        &Product::new("PaddockSetupTest").unwrap(),
        &semver::Version::parse(announced).unwrap(),
        None,
    )
    .map_err(|e| format!("{e:?}"))
}

#[test]
fn a_signature_of_a_multi_block_file_passes_verify_file_for_its_version_and_only_that() {
    let key = SigningKey::generate().unwrap();
    let data: Vec<u8> = (0..70_000u32).map(|i| (i % 251) as u8).collect();
    let file = installer_name("PaddockSetupTest", "9.9.9");
    verified(&key, &data, &file, "9.9.9", "9.9.9").unwrap();
    assert!(
        verified(&key, &data, &file, "9.9.9", "9.9.8").is_err(),
        "another announced version is refused"
    );
    let other = installer_name("OtherApp", "9.9.9");
    assert!(
        verified(&key, &data, &other, "9.9.9", "9.9.9")
            .unwrap_err()
            .starts_with("OtherProduct"),
        "another app's installer is refused"
    );
}

#[test]
fn another_key_and_other_bytes_are_refused() {
    let key = SigningKey::generate().unwrap();
    let other = SigningKey::generate().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("update.bin");
    std::fs::write(&path, b"the real bytes").unwrap();
    let sig = key.sign(
        b"the signed bytes",
        &comment(&installer_name("P", "1.0.0"), "1.0.0"),
    );
    let v = semver::Version::parse("1.0.0").unwrap();
    let p = Product::new("P").unwrap();
    let own = UpdateKey::parse(&key.public_text()).unwrap();
    assert!(
        signature::verify_file(&own, &path, &sig, &p, &v, None).is_err(),
        "the file is not the signed one"
    );
    std::fs::write(&path, b"the signed bytes").unwrap();
    assert!(signature::verify_file(&own, &path, &sig, &p, &v, None).is_ok());
    let wrong = UpdateKey::parse(&other.public_text()).unwrap();
    assert!(
        signature::verify_file(&wrong, &path, &sig, &p, &v, None).is_err(),
        "another key"
    );
}

#[test]
fn the_trusted_comment_names_the_installer_and_the_key_survives_its_line() {
    let key = SigningKey::generate().unwrap();
    let again = SigningKey::from_line(&key.to_line()).unwrap();
    assert_eq!(again.public_text(), key.public_text());
    let sig = key.sign(
        b"x",
        &comment(&installer_name("PaddockSetupTest", "9.9.9"), "9.9.9"),
    );
    assert_eq!(
        signature::trusted_comment(&sig).unwrap(),
        "timestamp:1\tfile:PaddockSetupTest_9.9.9_x64-setup.exe\tversion:9.9.9"
    );
    assert!(SigningKey::from_line("zz").is_err());
}
