//! Whether a project opted out. Pure: the file system is a closure.

use std::path::Path;

/// The marker file that turns the front off for a project (the folder it is in and everything below).
pub const OPT_OUT_FILE: &str = ".devkit-front-off";

/// Whether a [`OPT_OUT_FILE`] is in `cwd` or above it, up to the project's root (the nearest folder with `.git`); `exists` says whether a
/// path exists.
pub fn opted_out(cwd: &Path, exists: &dyn Fn(&Path) -> bool) -> bool {
    for dir in cwd.ancestors() {
        if exists(&dir.join(OPT_OUT_FILE)) {
            return true;
        }
        if exists(&dir.join(".git")) {
            return false;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marker_in_or_above_the_folder_up_to_the_root_opts_out() {
        let with = |paths: &'static [&'static str]| {
            move |p: &Path| paths.iter().any(|x| Path::new(x) == p)
        };
        let here = Path::new("w/p/ui");
        assert!(opted_out(
            here,
            &with(&["w/p/.git", "w/p/.devkit-front-off"])
        ));
        assert!(opted_out(here, &with(&["w/p/ui/.devkit-front-off"])));
        // A marker above the project's root belongs to another project.
        assert!(!opted_out(
            here,
            &with(&["w/p/.git", "w/.devkit-front-off"])
        ));
        assert!(!opted_out(here, &with(&[])));
    }
}
