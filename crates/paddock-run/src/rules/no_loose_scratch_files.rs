//! no-loose-scratch-files: a folder that all agents of a session share holds only their own folders, no files.
//!
//! Which folders these are says the project's file (`names`, each part of the path a pattern). Refused is what writes or removes a file that
//! lies directly in one: a file tool, a redirection, and the usual programs (`tee`, `cp`, `rm`, `curl -o`). Making and removing a folder there
//! is fine. With a pattern for a name (`rm *.log`) the folder in front of it decides. A path that is not known before the line runs
//! (`> "$OUT"`) passes, as most such paths lie elsewhere.

use crate::rules::file::glob;
use crate::rules::lex::Word;
use crate::rules::walk::{Step, resolve};
use crate::rules::{Ask, Rule};

/// Refuses files directly in a shared folder.
pub struct NoLooseScratchFiles {
    shared: Vec<String>,
}

impl NoLooseScratchFiles {
    /// The rule for the folders `shared`.
    pub fn new(shared: &[String]) -> NoLooseScratchFiles {
        NoLooseScratchFiles {
            shared: shared.to_vec(),
        }
    }

    /// Whether `path` lies directly in a shared folder.
    fn loose(&self, path: &str) -> bool {
        let Some((folder, _)) = path.rsplit_once('/') else {
            return false;
        };
        self.shared.iter().any(|pattern| {
            let (parts, folders) = (pattern.split('/'), folder.split('/'));
            parts.clone().count() == folders.clone().count()
                && parts.zip(folders).all(|(p, f)| glob(p, f))
        })
    }
}

impl Rule for NoLooseScratchFiles {
    fn check(&self, ask: &Ask) -> Option<String> {
        let edited = ask.edits.map(str::to_string);
        let written = ask.steps.iter().flat_map(|step| {
            let var = |name: &str| ask.see.var(name);
            let known = |w: &Word| resolve(step.folder.as_deref(), w, &var);
            // The folder is known also when the name behind it is a pattern.
            let path = |w: &Word| {
                known(w).or_else(|| {
                    let name = w.text.rfind('/').map_or(0, |slash| slash + 1);
                    let folder = match name {
                        0 => step.folder.clone(),
                        _ => known(&w.part(0..name)),
                    };
                    let open = w.part(name..w.text.len()).open();
                    folder
                        .filter(|_| !open)
                        .map(|f| format!("{f}/{}", &w.text[name..]))
                })
            };
            let (files, target) = changes(step);
            // What is copied to a folder goes into it.
            let into = target.filter(|w| !w.text.ends_with('/')).and_then(path);
            step.writes
                .iter()
                .chain(&files)
                .filter_map(path)
                .chain(into.filter(|t| !ask.see.is_folder(t)))
                .collect::<Vec<_>>()
        });
        let path = edited.into_iter().chain(written).find(|p| self.loose(p))?;
        Some(format!(
            "{path} lies directly in the folder that all agents of this session share, where their files mix."
        ))
    }
}

/// The files that `step` writes or removes, and the file or folder that it copies to.
fn changes(step: &Step) -> (Vec<Word>, Option<&Word>) {
    let args = step.args();
    let plain = || args.iter().filter(|w| !w.text.starts_with('-'));
    match step.program() {
        "tee" | "touch" | "truncate" => (plain().cloned().collect(), None),
        "rm" if !args.iter().any(removes_folders) => (plain().cloned().collect(), None),
        "dd" => {
            let of = args.iter().filter(|w| w.text.starts_with("of="));
            (of.map(|w| w.part(3..w.text.len())).collect(), None)
        }
        "curl" => (behind(args, ["-o", "--output"]), None),
        "wget" => (behind(args, ["-O", "--output-document"]), None),
        // With `-t`, the folder is named, and it stays one.
        "cp" | "mv" | "install" | "ln" | "rsync"
            if behind(args, ["-t", "--target-directory"]).is_empty() =>
        {
            (Vec::new(), plain().next_back())
        }
        _ => (Vec::new(), None),
    }
}

/// The words behind the options `names`.
fn behind(args: &[Word], names: [&str; 2]) -> Vec<Word> {
    let named = args
        .windows(2)
        .filter(|pair| names.contains(&pair[0].text.as_str()));
    named.map(|pair| pair[1].clone()).collect()
}

/// `-r`, alone or among other letters.
fn removes_folders(word: &Word) -> bool {
    let t = word.text.as_str();
    t == "--recursive" || (t.starts_with('-') && !t.starts_with("--") && t.contains(['r', 'R']))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_lies_directly_in_a_shared_folder_is_loose() {
        let rule = NoLooseScratchFiles::new(&["/tmp/agent-*/*/pad".into()]);
        for (path, loose) in [
            ("/tmp/agent-1/s/pad/a.txt", true),
            ("/tmp/agent-1/s/pad/mine/a.txt", false),
            ("/tmp/agent-1/s/pad/pad/a.txt", false),
            ("/tmp/agent-1/s/t/pad/a.txt", false),
            ("/tmp/agent-1/s/pad", false),
            ("/tmp/other/s/pad/a.txt", false),
            ("a.txt", false),
        ] {
            assert_eq!(rule.loose(path), loose, "{path}");
        }
    }

    #[test]
    fn what_a_program_changes_is_found_among_its_words() {
        let rule = NoLooseScratchFiles::new(&["/pad".into()]);
        for (line, refused) in [
            ("tee -a /x/a /pad/b", true),
            ("cp /pad/a /pad/b", true),
            ("cp a /pad/mine/", false),
            ("cp -t /pad/mine a", false),
            ("cp /pad/a b", false),
            ("mv a /pad/b", true),
            ("rm -f /pad/a", true),
            ("rm -fr /pad/a", false),
            ("rm --recursive /pad/a", false),
            ("curl -o /pad/a https://x", true),
            ("curl https://x -T /pad/a", false),
            ("wget -O /pad/a https://x", true),
            ("make > /pad/a", true),
            ("cd /pad && make 2> a", true),
            ("cat /pad/a", false),
            ("rm -f /pad/*.log", true),
            ("cd /pad && rm -f a?", true),
            ("rm -f /pad/mine/*.log", false),
            ("rm -f *.log", false),
        ] {
            let said = crate::rules::try_out::verdict(&rule, line);
            assert_eq!(said.is_some(), refused, "{line}: {said:?}");
        }
    }
}
