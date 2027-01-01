//! Small methods. .NET melts them into their callers, and a melted call is no call any more: nobody can count it.
//!
//! Before it does that, .NET asks. The answer decides between two kinds of result: the program as it is, where such a method says "at least N
//! calls", or every call counted in a program that runs slower.

use std::collections::BTreeSet;

use crate::who::Method;

/// What the person chose at the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SmallMethods {
    /// The program runs as always. Counts of melted methods are "at least".
    #[default]
    AsAlways,
    /// .NET may melt everything but the methods that are counted.
    KeepCounted,
    /// .NET melts nothing at all.
    KeepAll,
}

/// Whether .NET may melt a method into its caller. `counted`: the method is one that we count.
pub fn may_melt(choice: SmallMethods, counted: bool) -> bool {
    match choice {
        SmallMethods::AsAlways => true,
        SmallMethods::KeepCounted => !counted,
        SmallMethods::KeepAll => false,
    }
}

/// The counted methods that .NET melted somewhere. Their counts are too low.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Melted(BTreeSet<Method>);

impl Melted {
    /// .NET asked about a method. Gives the answer and writes down what it means for the count.
    pub fn asked(&mut self, choice: SmallMethods, method: Option<Method>) -> bool {
        let yes = may_melt(choice, method.is_some());
        if let (true, Some(m)) = (yes, method) {
            self.0.insert(m);
        }
        yes
    }

    /// Whether the count of this method is only "at least".
    pub fn contains(&self, method: Method) -> bool {
        self.0.contains(&method)
    }

    /// All of them.
    pub fn iter(&self) -> impl Iterator<Item = Method> + '_ {
        self.0.iter().copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_and_the_note() {
        let m = Method::new(4);
        for (choice, method, answer, noted) in [
            (SmallMethods::AsAlways, m, true, true),
            (SmallMethods::AsAlways, None, true, false),
            (SmallMethods::KeepCounted, m, false, false),
            (SmallMethods::KeepCounted, None, true, false),
            (SmallMethods::KeepAll, m, false, false),
            (SmallMethods::KeepAll, None, false, false),
        ] {
            let mut melted = Melted::default();
            assert_eq!(melted.asked(choice, method), answer, "{choice:?} {method:?}");
            assert_eq!(melted.contains(Method::new(4).unwrap()), noted, "{choice:?} {method:?}");
            assert_eq!(melted.iter().count(), usize::from(noted));
        }
    }
}
