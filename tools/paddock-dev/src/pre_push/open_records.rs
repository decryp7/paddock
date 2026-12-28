//! The pre-push record of a head, for `./dev branches open` and the cut-off list of `merge ready-check` (decision 423).
//!
//! `merge_check` is in a layer that does not use `pre_push`, so the reader lives here and the commands pass it in
//! (`merge_check::branches_open::PassRecord`). It reads the store through [`known::find`], the one reader of pass records, and looks
//! nothing up: no remote, no CI run (a record that needs one is not found, never guessed).

use std::path::Path;

use super::known::{self, Lookups};
use super::train_split::Landing;

struct NoLookups;

impl Lookups for NoLookups {
    fn ls_remote(&self, _: &str) -> Option<String> {
        None
    }
    fn ci_green(&self, _: &str) -> Result<u64, String> {
        Err("not looked up here: this list reads pass records only".into())
    }
    fn landing(&self, _: &str) -> Landing {
        Landing::NotHeld("not looked up here".into())
    }
    fn mains_tool(&self) -> Result<(), String> {
        Err("not looked up here".into())
    }
}

/// The id of the pre-push record of `head` against `base`, when it has a green one.
pub fn pass_record(root: &Path, head: &str, base: &str) -> Option<String> {
    let state = crate::git::state_dir(crate::kept_names::For::Reading("the pass records, for `./dev branches open`"), root);
    let (found, _) = known::find(root, &state, None, std::slice::from_ref(&head.to_string()), &[base], &NoLookups);
    found?.first().map(|e| e.id())
}
