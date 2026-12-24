//! no-force-push and no-remote-delete: a typed `git push` (or `send-pack`) that does one of the two harms of [`Harm`].
//!
//! Force: a force flag, `--mirror`, a `+refspec`, or `-c remote.<name>.push=+...`, which forces a plain push. Delete: `--delete`, `-d`,
//! `--prune`, `:branch`.

use crate::rules::git::Git;
use crate::rules::push::Harm;
use crate::rules::{Ask, Rule};

/// Refuses a push that does this.
pub struct NoPushHarm(pub Harm);

impl Rule for NoPushHarm {
    fn check(&self, ask: &Ask) -> Option<String> {
        let harms = ask.gits().any(|(_, git)| {
            matches!(git.command, "push" | "send-pack")
                && match self.0 {
                    Harm::Force => forces(&git),
                    Harm::Delete => git.texts().any(deletes),
                }
        });
        harms.then(|| self.0.reason().to_string())
    }
}

fn forces(git: &Git) -> bool {
    git.options
        .iter()
        .any(|(name, value)| *name == "-c" && config_forces_push(value))
        || git.texts().any(|t| is_force_flag(t) || is_force_refspec(t))
}

/// `--delete` or `--prune` (or enough of it), `-d` among short flags, or `:branch`. A lone `:` pushes what exists on both sides.
fn deletes(t: &str) -> bool {
    match t.strip_prefix("--") {
        Some(name) => {
            (name.len() > 1 && "delete".starts_with(name))
                || (name.len() > 2 && "prune".starts_with(name))
        }
        None if t.starts_with('-') => is_cluster_with(t, 'd'),
        None => t.starts_with(':') && t.len() > 1,
    }
}

fn is_cluster_with(t: &str, flag: char) -> bool {
    // What follows an `o` is that option's value.
    let flags = t[1..].split('o').next().unwrap_or("");
    flags.chars().all(|c| c.is_ascii_alphanumeric()) && flags.contains(flag)
}

/// `-c remote.<name>.push=+...` and `-c remote.<name>.mirror=true` make a plain `git push` a force. (Git config names are
/// case-insensitive in the section and the variable.)
fn config_forces_push(setting: &str) -> bool {
    let s = setting.to_ascii_lowercase();
    s.starts_with("remote.") && (s.contains(".push=+") || s.contains(".mirror=true"))
}

/// `-f`, a short cluster with an `f` (`-fu`, `-uf`, `-vf`; `f` is push's only short flag with that letter), any `--force...`
/// option (git accepts `--force-w` for `--force-with-lease`), and `--mirror` or an abbreviation of it. Lease-based forces are
/// force pushes.
fn is_force_flag(t: &str) -> bool {
    let Some(long) = t.strip_prefix("--") else {
        return t.starts_with('-') && is_cluster_with(t, 'f');
    };
    let name = long.split('=').next().unwrap_or(long);
    name.starts_with("force") || (!name.is_empty() && "mirror".starts_with(name))
}

/// `+src`, `+src:dst` or `+:dst`: a leading plus forces that ref.
fn is_force_refspec(t: &str) -> bool {
    t.starts_with('+') && t.len() > 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::try_out::verdict;

    fn denies(cmd: &str) -> bool {
        verdict(&NoPushHarm(Harm::Force), cmd).is_some()
    }

    #[test]
    fn every_force_flag_is_refused_anywhere_among_the_arguments() {
        for flag in [
            "-f",
            "--force",
            "--force-with-lease",
            "--force-with-lease=main",
            "--force-with-lease=a:b",
            "--force-if-includes",
        ] {
            for line in [
                format!("git push {flag}"),
                format!("git push origin main {flag}"),
                format!("git push {flag} origin"),
            ] {
                assert!(denies(&line), "{line}");
            }
        }
    }

    #[test]
    fn a_plus_refspec_with_a_colon_is_refused() {
        for spec in [
            "+main:main",
            "+HEAD:refs/heads/x",
            "+a.b/c_d-e:f",
            "+main",
            "+:x",
            "+HEAD",
        ] {
            assert!(denies(&format!("git push origin {spec}")), "{spec}");
        }
        for spec in ["main:main", "+", "origin+main:x", ":old"] {
            assert!(!denies(&format!("git push origin {spec}")), "{spec}");
        }
    }

    #[test]
    fn global_options_and_their_values_are_skipped_to_reach_push() {
        for line in [
            "git -C /r push -f",
            "git -c a=b push -f",
            "git --no-pager push --force",
            "git -C /a -c x=y --no-pager push -f",
            "git --git-dir=/x --work-tree=/y push -f",
        ] {
            assert!(denies(line), "{line}");
        }
        for line in ["git -C /r status -f", "git log push -f", "git fetch -f"] {
            assert!(!denies(line), "{line}");
        }
    }

    #[test]
    fn only_the_command_that_pushes_counts() {
        assert!(!denies("git push origin main && git checkout -f main"));
        assert!(!denies("git branch -f x; git push origin x"));
        assert!(denies("git status | cat; git push -f"));
        assert!(denies("git fetch && git push --force-with-lease"));
    }

    #[test]
    fn wrappers_and_nested_shells_are_read() {
        for line in [
            "sudo git push -f",
            "FOO=1 git push -f",
            "env GIT_X=1 git push -f",
            "xargs git push -f",
            "bash -c 'git push -f'",
            "sh -c \"cd x && git push --force\"",
            "eval git push -f",
            "echo $(git push -f)",
            "echo `git push -f`",
            "bash <<EOF\ngit push -f\nEOF",
            "bash -c 'bash -c \"git push -f\"'",
        ] {
            assert!(denies(line), "{line}");
        }
    }

    #[test]
    fn text_that_only_mentions_a_force_push_is_not_one() {
        for line in [
            "git commit -m 'never git push -f'",
            "echo \"git push --force\"",
            "cat <<'EOF'\ngit push -f\nEOF",
            "# git push -f\nls",
            "grep -r 'git push -f' docs",
        ] {
            assert!(!denies(line), "{line}");
        }
    }

    #[test]
    fn the_old_gaps_are_closed_and_other_short_flags_pass() {
        for line in [
            "git push -fu origin x",
            "git push -uf origin x",
            "git push -vf origin x",
            "git push origin +main",
            "git -c a=b push origin +main",
            "git --git-dir=/x push -fu origin x",
            "git -C /r push -uf origin x",
            "git -C /r -c a=b --no-pager push --force-if-includes",
        ] {
            assert!(denies(line), "{line}");
        }
        for line in [
            "git push -u origin x",
            "git push -v",
            "git push -n",
            "git push --follow-tags",
            "git push --no-verify",
            "git push -d origin x",
        ] {
            assert!(!denies(line), "{line}");
        }
    }

    #[test]
    fn long_force_options_may_be_abbreviated_and_mirror_is_refused() {
        for flag in [
            "--force-w",
            "--force-wi",
            "--force-with",
            "--force-i",
            "--force-if-includes",
            "--mirror",
            "--mirro",
            "--mir",
            "--m",
        ] {
            assert!(denies(&format!("git push {flag} origin x")), "{flag}");
        }
        for flag in [
            "--mi",
            "--follow-tags",
            "--fo",
            "--no-verify",
            "--set-upstream",
            "--delete",
            "--dry-run",
            "--atomic",
            "--",
        ] {
            // `--mi` is a prefix of `--mirror` too, so it is refused; the others are other options
            let expected = flag == "--mi";
            assert_eq!(
                denies(&format!("git push {flag} origin x")),
                expected,
                "{flag}"
            );
        }
    }

    #[test]
    fn config_that_turns_a_plain_push_into_a_force_is_refused() {
        for line in [
            "git -c remote.origin.push=+refs/heads/*:refs/heads/* push origin",
            "git -c remote.upstream.push=+HEAD push",
            "git -c Remote.Origin.Push=+x push",
            "git -c remote.origin.mirror=true push origin",
            "git -C /r -c remote.o.push=+a:b --no-pager push",
        ] {
            assert!(denies(line), "{line}");
        }
        for line in [
            "git -c user.name=x push origin main",
            "git -c remote.origin.push=main push",
            "git -c remote.origin.mirror=false push",
            "git -c push.default=simple push",
        ] {
            assert!(!denies(line), "{line}");
        }
    }

    #[test]
    fn send_pack_is_a_push_too() {
        for line in [
            "git send-pack --force origin main",
            "git send-pack -f origin main",
            "git send-pack --mirror origin",
            "git -C /r send-pack origin +main",
        ] {
            assert!(denies(line), "{line}");
        }
        for line in [
            "git send-pack origin main",
            "git send-pack --dry-run origin main",
            "git send-email --force",
        ] {
            assert!(!denies(line), "{line}");
        }
    }

    #[test]
    fn lexer_gaps_that_the_old_text_check_covered_are_covered() {
        for line in [
            "(( y = 1<<2 ))\ngit push -f",
            "echo ${x:-\"}\"}; git push -f",
            "echo $(echo $'\\''); git push -f",
            "echo x | xargs -I{} sh -c 'git push -f {}'",
            "env -S 'git push -f'",
            "cat <<EOF\n$(git push -f)\nEOF",
            "cat <<< \"$(git push -f)\"",
            "git pu\\\nsh -f",
            "'git' \"push\" '-f'",
        ] {
            assert!(denies(line), "{line}");
        }
    }

    #[test]
    fn a_push_that_deletes_or_prunes_is_refused() {
        let denies = |line: &str| verdict(&NoPushHarm(Harm::Delete), line).is_some();
        for line in [
            "git push origin --delete x",
            "git push --del origin x",
            "git push -d origin x",
            "git push -qd origin x",
            "git push origin :x",
            "git push origin a :refs/tags/v1",
            "git -C /r push origin --prune",
            "B=x; git push origin :$B",
        ] {
            assert!(denies(line), "{line}");
        }
        for line in [
            "git push origin :",
            "git push --dry-run origin x",
            "git push -o detail origin x",
            "git push origin a:b",
            "git branch -d x",
            "git push origin main",
        ] {
            assert!(!denies(line), "{line}");
        }
    }
}
