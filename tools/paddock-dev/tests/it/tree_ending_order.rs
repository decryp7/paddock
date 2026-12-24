//! A tree is ended parent first (the case `bounded.sh` had as `bounded_sh_ends_a_process_tree_parent_first`, deleted with it, 670).
//! Ending the children first let the phase's shell see its child killed and write bash's `Killed: 9` note into the phase's error output,
//! which then stood in a warning's `Last output`. `paddock_proc::kill_tree` answers root first, then what is below it. The tree is the
//! test's own: a shell it starts and the `sleep` that shell starts, ended by the test, nothing else.
// windows-twin: none: the shell tree needs `sh` and `sleep`; the ending order is one code path in paddock-proc for every system
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_proc::{Ending, Supervised, descendants_of, kill_tree};
use paddock_testkit::TestCommand;

#[test]
fn a_tree_is_ended_root_first_and_every_process_below_it_after() {
    let mut cmd = TestCommand::new("sh");
    cmd.args(["-c", "sleep 600 & wait"]);
    let (plain, _private) = cmd.into_parts();
    let mut tree = Supervised::spawn(plain).unwrap();
    let root = tree.process().unwrap();
    // The condition the test needs: the shell has started its `sleep`.
    paddock_testkit::lock::await_held("the shell has started its sleep", || !descendants_of(root).is_empty());
    let below = descendants_of(root);
    let ended = kill_tree(root);
    assert_eq!(ended.first().map(|(id, _)| *id), Some(root), "the root is first: {ended:?}");
    assert_eq!(ended.len(), 1 + below.len(), "{ended:?}");
    for (id, _) in &ended[1..] {
        assert!(below.contains(id), "{id:?} is below the root: {ended:?}");
    }
    assert!(ended.iter().all(|(_, e)| matches!(e, Ending::Ended | Ending::Gone)), "{ended:?}");
    assert!(tree.wait().is_some());
}
