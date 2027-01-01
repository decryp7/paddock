//! Parsing never panics, on any input; masking never leaks a following secret.

use paddock_run::mask::Secrets;
use paddock_run::rules::file::Rules;
use paddock_run::rules::input::ToolCall;
use paddock_run::rules::{Place, See, decide};
use paddock_run::safe::Argv;
use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, ..ProptestConfig::default() })]

    #[test]
    fn a_text_is_masked_without_a_panic(s in ".{0,60}") {
        let _ = paddock_env::secret_names::says_secret(&s);
        let _ = Secrets::default().text(&s);
    }

    #[test]
    fn a_command_is_masked_on_one_line_and_never_panics(args in proptest::collection::vec(".{0,80}", 0..12), known in 0usize..2) {
        let args: Vec<String> = ["cargo".to_string()].into_iter().take(known).chain(args).collect();
        let argv = Argv::new(args);
        let m = Secrets::default().command(&argv).cut(500);
        prop_assert!(!m.as_str().contains(['\n', '\r', '\t']));
        prop_assert!(m.as_str().chars().count() <= 500);
        let name = Secrets::default().log_name(&argv);
        prop_assert!(name.as_str().bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)));
    }

    /// Of a program nobody knows, no value stays, wherever it stands. The one exception is written in `safe.rs`: a value that is itself the
    /// name of a flag, dashes and small letters only.
    #[test]
    fn no_value_given_to_an_unknown_program_appears_anywhere(
        v in "[!-~]{4,24}",
        glue in proptest::sample::select(vec!["", "-u", "-H", "--as=", "--password=", "--to:", "NAME=", "Authorization: Bearer ", "https://h?t=", "bob:"]),
        before in proptest::collection::vec("-{0,2}[a-z]{1,8}", 0..4),
        program in proptest::sample::select(vec!["tool", "/opt/x/tool.exe", "bash", "env", "curl", "docker", "npx tool", "throttle run a -- tool"]),
    ) {
        prop_assume!(!v.trim_start_matches('-').bytes().all(|b| b.is_ascii_lowercase() || b == b'-'));
        // What is shown of the command anyway: its program and the marks of what was hidden.
        prop_assume!(!program.contains(&v) && !"*** ".contains(&v));
        let words = program.split(' ').map(String::from).chain(before.iter().cloned()).chain([format!("{glue}{v}"), "next".into()]);
        let argv = Argv::new(words);
        let secrets = Secrets::default();
        let command = secrets.command(&argv);
        prop_assert!(!command.as_str().contains(&v), "{command}");
        prop_assert!(!secrets.log_name(&argv).as_str().contains(&v));
    }

    #[test]
    fn the_value_after_a_name_that_says_secret_is_always_hidden(v in "[a-zA-Z0-9]{6,20}") {
        for words in [vec!["cargo", "--token", &v], vec!["cargo", "x", "--token", &v, "y"]] {
            prop_assert!(!Secrets::default().command(&Argv::new(words)).as_str().contains(&v));
        }
        let m = Secrets::default().command(&Argv::new(["git".to_string(), format!("password={v}")]));
        prop_assert!(!m.as_str().contains(&v));
    }

    /// A mark comes from the environment, so from anybody.
    #[test]
    fn a_mark_of_any_text_is_read_without_a_panic(text in "[0-9:a-z-]{0,40}|.{0,40}") {
        for name in [paddock_run::runner::HELD_VAR, paddock_run::runner::HELD_BEFORE] {
            let of = paddock_run::runner::part_of(&|k| (k == name).then(|| text.clone()));
            prop_assert!(of.is_none_or(|mark| mark == text));
        }
    }

    #[test]
    fn guard_paths_never_panic(dir in ".{0,80}") {
        let cwd = std::path::Path::new("/");
        let _ = paddock_run::testing::violation(std::slice::from_ref(&dir), Some(&paddock_testkit::path::abs(["home", "x"])), cwd);
        let _ = paddock_run::build_dirs(Some(&dir), Some(&dir), &[dir.clone(), "--target-dir".into(), dir.clone()]);
    }

    /// Whatever a line holds, a hook answers: it reads it or says that it cannot, without a panic and within the reader's own limits.
    #[test]
    fn a_shell_line_of_any_text_gets_an_answer(
        line in "\\PC{0,200}|[a-z $`'\"(){}<>|&;\\\\\n=!#*~-]{0,200}",
        words in proptest::collection::vec(proptest::sample::select(SHELL), 0..60),
    ) {
        let rules = rules();
        for line in [line, words.concat()] {
            let call = ToolCall {
                tool_name: "Bash".into(),
                command: Some(line),
                file_path: None,
                cwd: Some("/w".into()),
                agent_id: None,
                agent_type: None,
            };
            let _ = decide(&call, &rules, &NotHere);
        }
    }
}

/// Pieces that a shell line is made of, those that open something above all.
const SHELL: &[&str] = &[
    "git ",
    "push ",
    "-f ",
    "-C ",
    "x ",
    "/w ",
    "cd ",
    "sudo ",
    "timeout ",
    "--frob ",
    "xargs ",
    "bash ",
    "-c ",
    "eval ",
    "env ",
    "kill ",
    "$! ",
    "$X",
    "${X}",
    "${X:-",
    "X=",
    "P=$!",
    "$(",
    "`",
    "<(",
    ")",
    "(",
    "{ ",
    "} ",
    "'",
    "\"",
    "$'",
    "\\",
    "\n",
    "; ",
    " && ",
    " || ",
    " | ",
    " & ",
    "> ",
    "<<E\n",
    "<<'E'\n",
    "E\n",
    "<<< ",
    "for a in x y; do ",
    "while ",
    "until ",
    "do ",
    "done ",
    "if ",
    "then ",
    "fi ",
    "case x in ",
    "esac ",
    "#",
    "find . -exec ",
    "{} ",
    "\\; ",
    "*",
    "\0",
    "\u{e9}",
];

/// Every rule that is code, and one that is words.
fn rules() -> Rules {
    let mut text = String::from(
        "[[tool]]\nname = \"x\"\ncommands = [\"x\"]\nruns_what_follows = true\n\
         [[rule]]\nid = \"words\"\nkind = \"arguments\"\ntool = \"x\"\nstarts = [[\"x\", \"*\"]]\nreason = \"r\"\ninstead = \"i\"\n",
    );
    for id in CODED {
        text += &format!("[[rule]]\nid = \"{id}\"\nkind = \"built-in\"\ninstead = \"i\"\n");
        if matches!(*id, "no-protected-config" | "no-loose-scratch-files") {
            text += "names = [\"a\"]\n";
        }
    }
    Rules::parse(&text).unwrap()
}

const CODED: &[&str] = &[
    "no-blind-search",
    "no-force-push",
    "no-foreign-containers",
    "no-foreign-kill",
    "no-hook-bypass",
    "no-loose-cd",
    "no-loose-push",
    "no-loose-scratch-files",
    "no-main-checkout-writes",
    "no-pgrep-wait",
    "no-plain-cargo-test",
    "no-protected-config",
    "no-remote-delete",
    "no-unbounded-wait",
    "no-worktree-prune",
];

/// A machine on which nothing can be looked up.
struct NotHere;

impl See for NotHere {
    fn var(&self, _: &str) -> Option<String> {
        None
    }
    fn checkout(&self, _: &str) -> Result<Option<Place>, String> {
        Err("not here".into())
    }
    fn is_folder(&self, _: &str) -> bool {
        false
    }
    fn process(&self, _: u32, _: &str) -> Result<(), String> {
        Err("not here".into())
    }
    fn is_macos(&self) -> bool {
        true
    }
}
