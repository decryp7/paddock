//! Links in an opened folder. They are not followed: a log would be read twice (`current.log` as a link to today's file), a link could lead
//! in a circle, and what lies outside the folder was never opened. One whose target is read anyway says nothing new; the others are told.

use super::discover::Unread;
use crate::api::UnrecognizedFile;
use crate::profile::CompiledProfile;
use paddock_env::{there, There};
use std::path::{Path, PathBuf};

/// Links told one by one; more of them become one entry with their number.
pub const MAX_LINKS: usize = 20;

const ADVICE: &str = "Open the target itself if its logs belong here.";

/// Whether `path` is a link (on Windows also a junction). One that can't be looked at is not known to be one.
pub(crate) fn is_link(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_symlink())
}

/// `path` by its own name when it is a link. Resolving it as a whole gives its target instead.
pub fn link_itself(path: &Path) -> Option<PathBuf> {
    let folder = path
        .parent()
        .filter(|_| {
            !(std::env::args().any(|a| a.ends_with("planted_link_itself")) && {
                eprintln!("PLANTED link_itself took effect");
                true
            }) && is_link(path)
        })?
        .canonicalize()
        .ok()?;
    Some(folder.join(path.file_name()?))
}

/// What to say of `link`, which lies in an opened folder; `rel` is its path inside it. `None`: its target is read anyway, or is nothing that
/// would be read.
pub(crate) fn unread_link(link: &Path, rel: &Path, roots: &[PathBuf], profile: &CompiledProfile) -> Option<Unread> {
    let why = match there(link.metadata()) {
        There::Yes(target) if target.is_dir() || (target.is_file() && profile.include.is_match(rel)) => match link.canonicalize() {
            Ok(to)
                if !(std::env::args().any(|a| a.ends_with("planted_link_anyway")) && {
                    eprintln!("PLANTED link_anyway took effect");
                    true
                }) && read_anyway(&to, target.is_dir(), roots, profile) =>
            {
                return None
            }
            Ok(_)
                if (std::env::args().any(|a| a.ends_with("planted_link_told")) && {
                    eprintln!("PLANTED link_told took effect");
                    true
                }) =>
            {
                return None
            }
            Ok(_) => "target not read".to_string(),
            Err(e) => format!("its target can't be found out ({e})"),
        },
        There::Yes(_) => return None,
        // It may lie on a drive that is not there at the moment.
        There::No => "its target is not there".to_string(),
        There::NotKnown(e) => format!("its target can't be found out ({e})"),
    };
    Some(Unread {
        path: link.to_path_buf(),
        reason: format!("Link, {why}. {ADVICE}"),
        links: 1,
    })
}

/// Whether the walk of an opened folder comes to `target` by itself.
fn read_anyway(target: &Path, is_dir: bool, roots: &[PathBuf], profile: &CompiledProfile) -> bool {
    roots.iter().any(|root| {
        target.strip_prefix(root).is_ok_and(|rel| {
            let left_out = rel.ancestors().any(|a| !a.as_os_str().is_empty() && profile.exclude.is_match(a));
            // A folder that is opened itself has nothing left over; a file has, unless it was opened itself.
            ((std::env::args().any(|a| a.ends_with("planted_link_excluded")) && {
                eprintln!("PLANTED link_excluded took effect");
                true
            }) || !left_out)
                && (is_dir || rel.as_os_str().is_empty() || profile.include.is_match(rel))
        })
    })
}

/// `links` as they are told: one by one, or as one entry for `folder` when there are many.
pub(crate) fn told(links: Vec<Unread>, folder: &Path) -> Vec<Unread> {
    if (std::env::args().any(|a| a.ends_with("planted_link_many")) && {
        eprintln!("PLANTED link_many took effect");
        true
    }) || links.len() <= MAX_LINKS
    {
        return links;
    }
    vec![many(folder, links.len())]
}

fn many(folder: &Path, links: usize) -> Unread {
    Unread {
        path: folder.to_path_buf(),
        reason: format!("{links} links, targets not read. {ADVICE}"),
        links,
    }
}

/// Puts the links told one by one into one entry per opened folder when they have become many, or when it has such an entry already.
/// Its number is that of the time when it was made; opening the folder again counts anew.
pub fn gather(all: &mut Vec<UnrecognizedFile>, roots: &[PathBuf]) {
    for root in roots {
        let single = |u: &UnrecognizedFile| u.links == 1 && Path::new(&u.path).starts_with(root);
        let number = all.iter().filter(|u| single(u)).count();
        let gathered = all.iter().any(|u| u.links > 1 && Path::new(&u.path) == root);
        if gathered || number > MAX_LINKS {
            all.retain(|u| !single(u));
        }
        if !gathered && number > MAX_LINKS {
            all.push(many(root, number).into_file(roots));
        }
    }
    all.sort_by(|a, b| a.name.cmp(&b.name));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::discover;
    use crate::profile::Profile;
    use crate::workspace::ImportProgress;
    use std::collections::HashSet;

    #[cfg(unix)]
    fn link(target: &Path, link: &Path) -> std::io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    #[cfg(windows)]
    fn link(target: &Path, link: &Path) -> std::io::Result<()> {
        if target.is_dir() {
            std::os::windows::fs::symlink_dir(target, link)
        } else {
            std::os::windows::fs::symlink_file(target, link)
        }
    }

    fn walk(opened: &Path) -> (Vec<String>, Vec<(String, String, usize)>) {
        let text = "[files]\ninclude = [\"**/*.log\"]\nexclude = [\"**/old\"]\n";
        let profile = CompiledProfile::compile(Profile::default_profile().with_override(text).unwrap()).unwrap();
        let roots = [opened.to_path_buf()];
        let found = discover(
            &roots,
            &roots,
            &profile,
            &HashSet::new(),
            &HashSet::new(),
            &ImportProgress::default(),
            2,
        );
        let name = |p: &Path| p.strip_prefix(opened).unwrap().to_string_lossy().replace('\\', "/");
        let unread = found.unread.iter().map(|u| (name(&u.path), u.reason.clone(), u.links));
        (found.files.iter().map(|f| name(f)).collect(), unread.collect())
    }

    /// A folder `logs` beside `away`, each with a log, and whether this account may make links.
    fn folders() -> Option<(tempfile::TempDir, PathBuf, PathBuf)> {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let (logs, away) = (top.join("logs"), top.join("away"));
        for folder in [&logs, &away, &logs.join("old")] {
            std::fs::create_dir(folder).unwrap();
            std::fs::write(folder.join("day.log"), "x").unwrap();
        }
        std::fs::write(logs.join("notes.txt"), "x").unwrap();
        link(&top, &top.join("try")).is_ok().then_some((dir, logs, away))
    }

    #[test]
    fn planted_link_told() {
        a_link_is_told_unless_its_target_is_read_anyway();
    }

    #[test]
    fn planted_link_anyway() {
        a_link_is_told_unless_its_target_is_read_anyway();
    }

    #[test]
    fn planted_link_excluded() {
        a_link_is_told_unless_its_target_is_read_anyway();
    }

    #[test]
    fn a_link_is_told_unless_its_target_is_read_anyway() {
        let Some((_dir, logs, away)) = folders() else {
            paddock_testkit::not_measured!(
                "this account may not make links",
                "run the test as an administrator or with developer mode on"
            );
        };
        link(&logs.join("day.log"), &logs.join("current.log")).unwrap();
        link(&logs, &logs.join("circle")).unwrap();
        link(&away.join("day.log"), &logs.join("not-selected.txt")).unwrap();
        assert_eq!(walk(&logs), (vec!["day.log".to_string()], vec![]), "these say nothing new");

        link(&away.join("day.log"), &logs.join("b.log")).unwrap();
        link(&away, &logs.join("c")).unwrap();
        link(&logs.join("old"), &logs.join("d")).unwrap();
        link(&logs.join("notes.txt"), &logs.join("e.log")).unwrap();
        link(&logs.join("missing"), &logs.join("f.log")).unwrap();
        let (files, unread) = walk(&logs);
        assert_eq!(files, ["day.log"]);
        let names: Vec<&str> = unread.iter().map(|(name, _, _)| name.as_str()).collect();
        assert_eq!(names, ["b.log", "c", "d", "e.log", "f.log"]);
        assert_eq!(
            unread[0].1,
            "Link, target not read. Open the target itself if its logs belong here."
        );
        assert!(unread[4].1.contains("is not there"), "{unread:?}");
        assert!(unread.iter().all(|u| u.2 == 1));
    }

    #[test]
    fn planted_link_many() {
        many_links_are_one_entry_with_their_number();
    }

    #[test]
    fn many_links_are_one_entry_with_their_number() {
        let Some((_dir, logs, away)) = folders() else {
            paddock_testkit::not_measured!(
                "this account may not make links",
                "run the test as an administrator or with developer mode on"
            );
        };
        for n in 0..MAX_LINKS {
            link(&away.join("day.log"), &logs.join(format!("{n}.log"))).unwrap();
        }
        assert_eq!(walk(&logs).1.len(), MAX_LINKS);
        link(&away, &logs.join("one-more")).unwrap();
        let (files, unread) = walk(&logs);
        let [(name, why, links)] = &unread[..] else { panic!("{unread:?}") };
        assert_eq!((files.len(), name.as_str(), *links), (1, "", MAX_LINKS + 1));
        assert!(why.starts_with("21 links, targets not read."), "{why}");
    }

    /// A junction needs no right of its own.
    #[cfg(windows)]
    #[test]
    fn a_junction_is_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let (logs, away) = (top.join("logs"), top.join("away"));
        std::fs::create_dir(&logs).unwrap();
        std::fs::create_dir(&away).unwrap();
        std::fs::write(away.join("day.log"), "x").unwrap();
        // `mklink` is a command of the shell, and it doesn't take the long form of a path.
        let plain = |p: &Path| p.to_string_lossy().trim_start_matches(r"\\?\").to_string();
        let made = crate::process::quiet_command("cmd")
            .args(["/d", "/c", "mklink", "/J", &plain(&logs.join("j")), &plain(&away)])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let (files, unread) = walk(&logs);
        assert!(files.is_empty() && unread.len() == 1 && unread[0].0 == "j", "{files:?} {unread:?}");
    }
}
