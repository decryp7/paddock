//! Whether a test may count on a folder's mode to deny something. Root ignores it, and CI's Linux jobs run as root.

/// Whether this process is refused what a folder's mode denies, tried on a folder of its own. A test that takes the right away first
/// asks this, and is `not_measured!` where the answer is no.
#[cfg(unix)]
pub fn modes_bind() -> bool {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().expect("a temp folder");
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o500))
        .expect("its owner may change its mode");
    let refused = std::fs::write(d.path().join("f"), "x").is_err();
    // So that the folder can go again.
    let _ = std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700));
    refused
}

/// What such a test says where [`modes_bind`] is false.
pub const NOT_BOUND: &str = "this user is refused nothing by a folder's mode (root)";
