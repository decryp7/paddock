use crate::cmd::{Flow, Io};
use crate::completion::ZSH;
use paddock_cli::Report;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;

/// Print the completion for zsh. It changes no file of yours: try it with `eval "$(./dev completion zsh)"`, and keep it by writing it
/// into a file that your .zshrc reads after `compinit`.
#[derive(clap::Args)]
pub(crate) struct Args {}

pub(crate) fn run(_args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(Ok(Report::new(serde_json::json!({"zsh": ZSH}), ZSH)))
}

// Every Mac has zsh; the Linux image and Windows don't, and a test there could only say that it can't look.
#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    /// Stand-ins for git, the tool and the functions of zsh's own completion, each of which says what it was given.
    const STAND_INS: &str = r#"
        git() { if [[ $2 == $HOME/r ]] { print -r -- $HOME/r/.git } else { print -u2 "no repository: $2"; return 1 } }
        mkdir -p $HOME/r/.git/paddock/hooks && cd $HOME/r/.git/paddock/hooks || exit 1
        print -r -- '#!/bin/sh
            case "$*" in *broken*) echo "unknown command"; exit 1 ;; *none*) exit 0 ;; esac
            printf "12\ttitle a\n"; echo "asked: $*."' > paddock-dev
        chmod +x paddock-dev
        compdef() { print "compdef $*" }
        _message() { print -r -- "message: $2" }
        _files() { print files }
        compadd() { print -rl -- "word: $values" "shown: $shown" }
        press() { words=("$@") CURRENT=$#; PREFIX=${@[-1]} COLUMNS=12; _paddock_dev }
    "#;

    /// Roadmap 1993: a line of the function that breaks shows here, and not when somebody presses Tab.
    #[test]
    fn tab_in_zsh_asks_the_tool_and_shows_its_answer() {
        let presses = r#"
            press '~/r/dev' roadmap 'a\ b' 1
            press ~/r/dev ''
            press ~/r/dev none ''
            press ~/r/dev broken ''
            press /x/dev ''
            rm paddock-dev; press ~/r/dev ''
            true
        "#;
        let out = paddock_testkit::process::TestCommand::new("/bin/zsh")
            .args(["-f", "-c", &format!("{STAND_INS}\n{ZSH}\n{presses}")])
            .output()
            .unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        let expected = "compdef _paddock_dev dev
message: asked: completion answer -- roadmap a b 1.
word: 12
shown: 12  title a
message: asked: completion answer -- .
word: 12
shown: 12  title a
files
message: unknown command An older tool is renewed by ./dev hooks install.
message: no repository: /x
message: Tab asks the tool that ./dev hooks install puts into the repository, and none is there yet.
";
        assert_eq!(String::from_utf8(out.stdout).unwrap(), expected);
    }
}
