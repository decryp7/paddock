//! What helps after a failure: a sentence, and what of it the window can do. A window draws its buttons from [`Next::steps`] and gives their
//! labels to [`Next::text`], so the sentence can't name a button that isn't there.

/// What a window can do after a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Does again what failed. After an install, the package that was checked is taken again when it is still there.
    Again,
    /// Looks for a new version.
    Check,
    /// Opens the page with the releases.
    Releases,
    /// Ends the program.
    Quit,
}

impl Step {
    /// Every step.
    pub const ALL: [Step; 4] = [Step::Again, Step::Check, Step::Releases, Step::Quit];

    /// Its label where nobody gives another.
    pub fn label(self) -> &'static str {
        match self {
            Step::Again => "Try again",
            Step::Check => "Check now",
            Step::Releases => "Open releases",
            Step::Quit => "Quit",
        }
    }

    /// Where a sentence names it.
    fn mark(self) -> &'static str {
        match self {
            Step::Again => "{again}",
            Step::Check => "{check}",
            Step::Releases => "{releases}",
            Step::Quit => "{quit}",
        }
    }
}

/// What helps after a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Next {
    /// What the window can do of it.
    pub steps: &'static [Step],
    /// With the mark of each step that it names.
    words: &'static str,
}

impl Next {
    pub(crate) const fn new(steps: &'static [Step], words: &'static str) -> Next {
        Next { steps, words }
    }

    /// The same where the window can do only the steps `can`. When the sentence names another one, a sentence without it stands in its place.
    pub fn with(self, can: &[Step]) -> Next {
        let names = |step: Step| self.words.contains(step.mark());
        let gone = |step| names(step) && !can.contains(&step);
        if gone(Step::Check) {
            // It is said where the package may be somebody else's.
            return REPORT;
        }
        if Step::ALL.into_iter().any(gone) {
            return BY_HAND;
        }
        self
    }

    /// The sentence, with the labels of the window's buttons.
    pub fn text(self, label: impl Fn(Step) -> String) -> String {
        let named = Step::ALL
            .into_iter()
            .filter(|step| self.words.contains(step.mark()));
        named.fold(self.words.into(), |text: String, step| {
            text.replace(step.mark(), &format!("\"{}\"", label(step)))
        })
    }
}

/// Another way in place of the update.
pub(crate) const BY_HAND: Next = Next::new(
    &[Step::Releases],
    "Download the new version from the releases page, and install it by hand.",
);
const REPORT: Next = Next::new(
    &[],
    "Don't install it by hand, and report it to the maintainers.",
);
/// For what may go well the next time.
pub(crate) const AGAIN_OR_BY_HAND: Next = Next::new(
    &[Step::Again, Step::Releases],
    "Click {again}. If that doesn't help, download the new version from the releases page, and install it by hand.",
);
/// For a package that isn't the right one.
pub(crate) const ANEW: Next = Next::new(
    &[Step::Check],
    "Click {check}, and download it anew. If this happens again, don't install it by hand, and report it to the maintainers.",
);
pub(crate) const FREE_SPACE: Next = again("Free some space, then click {again}.");
/// For what the user puts right first.
pub(crate) const fn again(words: &'static str) -> Next {
    Next::new(&[Step::Again], words)
}

/// For what helps only while the program doesn't run.
pub(crate) const fn quit(words: &'static str) -> Next {
    Next::new(&[Step::Quit], words)
}

/// For what the window can't help with.
pub(crate) const fn only(words: &'static str) -> Next {
    Next::new(&[], words)
}
