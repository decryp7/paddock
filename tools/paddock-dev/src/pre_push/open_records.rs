//! The pre-push record of a head, for `./dev branches open` (decision 423).
//!
//! `merge_check` is in a layer that does not use `pre_push`, so the reader lives here and the commands pass it in
//! (`merge_check::branches_open::PassRecord`). It reads the store through [`known`], the one reader of pass records, and looks nothing up.

use super::known;
use std::path::Path;

/// The id of the pre-push record of `head` against `base`, when it has a green one.
///
/// # Errors
/// One is there and does not count, or could not be read.
pub fn pass_record(root: &Path, head: &str, base: &str) -> Result<Option<String>, String> {
    let state = crate::git::known_state_dir(crate::kept_names::For::Reading("the pass records, for `./dev branches open`"), root)?;
    known::record_of(root, &state, head, base)
}
