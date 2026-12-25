//! Whether a project opted out. Pure: the file system is a closure.

use paddock_env::{There, there};
use std::io::{Error, Result};
use std::path::Path;

/// The marker file that turns the front off for a project (the folder it is in and everything below).
pub const OPT_OUT_FILE: &str = ".devkit-front-off";

/// Whether a [`OPT_OUT_FILE`] is in `cwd` or above it, up to the project's root (the nearest folder with `.git`); `look` looks at a
/// path.
///
/// # Errors
///
/// When a place on the way cannot be looked at.
pub fn opted_out(cwd: &Path, look: &dyn Fn(&Path) -> Result<()>) -> Result<bool> {
    for dir in cwd.ancestors() {
        for (name, answer) in [(OPT_OUT_FILE, true), (".git", false)] {
            let path = dir.join(name);
            match there(look(&path)) {
                There::Yes(()) => return Ok(answer),
                There::No => {}
                There::NotKnown(why) => {
                    return Err(Error::other(format!("{}: {why}", path.display())));
                }
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marker_in_or_above_the_folder_up_to_the_root_opts_out() {
        let with = |paths: &'static [&'static str]| {
            move |p: &Path| match paths.iter().any(|x| Path::new(x) == p) {
                true => Ok(()),
                false => Err(std::io::ErrorKind::NotFound.into()),
            }
        };
        let opted_out = |cwd, look: &dyn Fn(&Path) -> Result<()>| opted_out(cwd, look).unwrap();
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
