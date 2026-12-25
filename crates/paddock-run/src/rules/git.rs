//! A step that starts git, read as git reads it: the folder it works in, its options and its command.

use super::See;
use super::lex::Word;
use super::walk::{Step, resolve, tidy};

/// The options before the command that take the next word as their value.
const VALUED: &[&str] = &[
    "-C",
    "-c",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--exec-path",
    "--super-prefix",
    "--config-env",
    "--attr-source",
];

/// One call of git.
pub(crate) struct Git<'a> {
    /// The folder it works in; `None`: the line does not say.
    pub folder: Option<String>,
    /// The line names the folder itself (`-C /x`), so no `cd` before it counts.
    pub placed: bool,
    /// The options before the command, each with its value (empty when it has none).
    pub options: Vec<(&'a str, &'a str)>,
    /// `push`, `commit`...
    pub command: &'a str,
    /// What stands behind it.
    pub args: &'a [Word],
}

impl<'a> Git<'a> {
    /// The call that `step` makes, if it starts git with a command.
    pub fn of(step: &'a Step, see: &dyn See) -> Option<Git<'a>> {
        if step.program() != "git" {
            return None;
        }
        let var = |name: &str| see.var(name);
        let mut folder = step.folder.clone();
        let (mut placed, mut options) = (false, Vec::new());
        let mut words = step.args();
        while let [word, rest @ ..] = words
            && word.text.starts_with('-')
        {
            let (name, joined) = match word.text.split_once('=') {
                Some((name, value)) if name.starts_with("--") => (name, Some(value)),
                _ => (word.text.as_str(), None),
            };
            let apart = joined.is_none() && VALUED.contains(&name);
            let value = rest.first().filter(|_| apart);
            if name == "-C"
                && let Some(to) = value
            {
                folder = resolve(folder.as_deref(), to, &var);
                placed = folder.is_some() && resolve(None, to, &var).is_some();
            }
            options.push((
                name,
                joined.or(value.map(|w| w.text.as_str())).unwrap_or(""),
            ));
            words = &rest[usize::from(value.is_some())..];
        }
        let (command, args) = words.split_first()?;
        // A repository that is named by its own folder: `--git-dir /x/.git` works on `/x`.
        let named = options.iter().find(|o| o.0 == "--git-dir").map(|o| o.1);
        let named = named.or(step.env.get("GIT_DIR").map(|w| w.text.as_str()));
        if let Some(dir) = named {
            let word = Word {
                text: tidy(&format!("{dir}/..")),
                ..Word::default()
            };
            folder = resolve(folder.as_deref(), &word, &var);
        }
        Some(Git {
            folder,
            placed,
            options,
            command: command.text.as_str(),
            args,
        })
    }

    /// Its arguments as text.
    pub fn texts(&self) -> impl Iterator<Item = &'a str> + use<'a> {
        self.args.iter().map(|w| w.text.as_str())
    }
}
