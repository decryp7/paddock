//! What a caller knows beside the entries, for the board. The crate asks no server and reads no other folder: each part is given to it, or the
//! reason why it is not there, which the page then says.

use crate::cards::LongNotes;
use crate::sight::{Seen, Text};
use std::collections::BTreeSet;
use std::fmt;

/// The most bytes of a board when its caller names no other number: a phone still opens it at once.
const MOST: usize = 8_000_000;

/// What happens to every text before it goes into the page.
#[derive(Clone, Copy)]
pub enum Mask<'a> {
    /// Nothing: the page is only for the machine it is made on, and [`crate::Board::to_send`] refuses it.
    OnThisMachine,
    /// This function takes the secrets out.
    With(&'a dyn Fn(&str) -> String),
}

impl fmt::Debug for Mask<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Mask::OnThisMachine => "OnThisMachine",
            Mask::With(_) => "With",
        })
    }
}

/// Everything on the board that isn't an entry.
#[derive(Debug, Clone)]
pub struct Beside<'a> {
    /// What happens to every text.
    pub mask: Mask<'a>,
    /// The most bytes the page may have. A larger one leaves out its largest parts, says which, and links to them.
    pub most: usize,
    /// What the store knows, as for [`crate::overview`]: changes that are not on the server, files that are not committed.
    pub head: &'a [String],
    /// What is wrong with the files; the entries are the last committed ones then.
    pub broken: Option<&'a str>,
    /// How the main branch of each repository is.
    pub repositories: Seen<Vec<Repository>>,
    /// Where the page's links lead.
    pub links: Links,
    /// The long notes ([`crate::Store::long_notes`]).
    pub long_notes: LongNotes,
    /// The other texts beside the entries ([`crate::Store::notes`]), and what of them could not be read.
    pub texts: Seen<(Vec<Text>, Vec<String>)>,
    /// The commits of the roadmap, the oldest first.
    pub changes: Seen<Vec<Change>>,
    /// The merges that landings made.
    pub merges: Seen<Vec<Merge>>,
}

impl<'a> Beside<'a> {
    /// `mask` and what the store knows. Everything else is not known, because of `why`, until the caller puts it in.
    pub fn new(
        mask: Mask<'a>,
        head: &'a [String],
        broken: Option<&'a str>,
        why: &str,
    ) -> Beside<'a> {
        Beside {
            mask,
            most: MOST,
            head,
            broken,
            repositories: Err(why.into()),
            links: Links {
                runs: Err(why.into()),
                roadmap: Err(why.into()),
                project: Err(why.into()),
            },
            long_notes: Err(why.into()),
            texts: Err(why.into()),
            changes: Err(why.into()),
            merges: Err(why.into()),
        }
    }
}

/// A repository on the first lines of the board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    /// Its name.
    pub name: String,
    /// How its main branch is.
    pub main: Seen<Main>,
}

/// What a run said about a main branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Main {
    /// Good, bad or still going.
    pub state: MainState,
    /// Which run that is, in plain words: "the counting run of main". May be empty.
    pub says: String,
    /// The run.
    pub run: Option<Run>,
    /// When it ended, or began when it is still going; seconds since the Unix epoch.
    pub at: Option<i64>,
}

/// The answers about a main branch. "Not known" is none of them: that is an `Err` with its reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainState {
    /// Everything passed.
    Green,
    /// Something failed.
    Red,
    /// It has not ended.
    Running,
}

/// A run with its address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// What a person calls it: "run 412".
    pub name: String,
    /// Where it is.
    pub address: String,
}

/// Where the links of the page lead. Without an address a text stands there alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Links {
    /// The address of the CI runs of the project, up to the number of a run.
    pub runs: Seen<String>,
    /// The texts beside the entries.
    pub roadmap: Seen<Shelf>,
    /// The files of the project.
    pub project: Seen<Shelf>,
}

/// The files that a server shows, all of one commit, so that the page and the text agree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shelf {
    /// The address of the folder at that commit, up to the path of a file. The board writes the path behind it.
    pub address: String,
    /// The commit.
    pub commit: String,
    /// The paths of the files that the server has there, as the entries and [`Text`] name them.
    pub there: BTreeSet<String>,
}

/// One commit of the roadmap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// When, in seconds since the Unix epoch.
    pub at: i64,
    /// Its first line.
    pub subject: String,
}

/// The merge of the main branch into a branch that landed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merge {
    /// The branch.
    pub branch: String,
    /// The commit that landed, or its first digits.
    pub commit: String,
    /// The files in which both sides had changed the same lines.
    pub conflicts: Seen<Vec<String>>,
}
