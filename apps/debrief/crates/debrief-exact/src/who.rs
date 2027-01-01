//! Who and what a number belongs to. "Outside", "not known" and "free" are cases of their own here and never a number with a second meaning.
//!
//! Every table and the file use these types. So "not known" can't be taken for a method or a type, and nothing can vanish under a number that
//! stands for "nothing here".

use std::fmt;
use std::num::{NonZeroU32, NonZeroU64};

/// A counted method: 1 for the first one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Method(NonZeroU32);

/// A type that .NET named: 1 for the first one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClassNumber(NonZeroU32);

macro_rules! numbered {
    ($of:ident) => {
        impl $of {
            /// The one with this number. `None`: there is no number 0.
            pub const fn new(number: u32) -> Option<$of> {
                match NonZeroU32::new(number) {
                    Some(number) => Some($of(number)),
                    None => None,
                }
            }

            /// Its number, from 1.
            pub const fn number(self) -> u32 {
                self.0.get()
            }

            /// Its place in a list of them, from 0.
            pub const fn place(self) -> usize {
                self.0.get() as usize - 1
            }
        }
    };
}
numbered!(Method);
numbered!(ClassNumber);

/// Who called a method or made an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum By {
    /// This counted method.
    Method(Method),
    /// Code that isn't counted, with no counted method around it on its thread.
    Outside,
    /// Nobody followed the calls there.
    Unknown,
}

/// The type of an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    /// This one.
    Known(ClassNumber),
    /// There were too many types.
    Unknown,
}

/// Where in an object something stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Place {
    /// So many bytes from its beginning. Never 0: there stands the object's type.
    At(NonZeroU32),
    /// It was not looked for, or not found.
    Unknown,
}

impl Place {
    /// So many bytes from the object's beginning.
    pub fn at(bytes: usize) -> Place {
        u32::try_from(bytes)
            .ok()
            .and_then(NonZeroU32::new)
            .map_or(Place::Unknown, Place::At)
    }
}

impl fmt::Display for By {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            By::Method(m) => write!(f, "method {}", m.number()),
            By::Outside => write!(f, "outside the counted methods"),
            By::Unknown => write!(f, "not known: the calls were not followed there"),
        }
    }
}

impl fmt::Display for Class {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Class::Known(c) => write!(f, "type {}", c.number()),
            Class::Unknown => write!(f, "not known: there were too many types"),
        }
    }
}

/// A pair of two such values as one number for a table. Never 0, so a table can use 0 for "free" without hiding a pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pair(NonZeroU64);

/// What can stand in a [`Pair`]: a code of 32 bits that is never 0.
pub trait Code: Sized {
    /// The code.
    fn code(self) -> NonZeroU32;
    /// The value of a code; `None` for one that [`Code::code`] never gives.
    fn of(code: NonZeroU32) -> Option<Self>;
}

/// The codes of the cases without a number. They stand at the upper end, where no method or type comes: each list has a limit far below.
const OUTSIDE: NonZeroU32 = NonZeroU32::MAX;
const UNKNOWN: NonZeroU32 = NonZeroU32::new(u32::MAX - 1).unwrap();
const _: () = assert!(crate::limits::METHODS < UNKNOWN.get() && (crate::limits::CLASSES as u64) < UNKNOWN.get() as u64);

impl Code for Method {
    #[inline(always)]
    fn code(self) -> NonZeroU32 {
        self.0
    }
    fn of(code: NonZeroU32) -> Option<Method> {
        Some(Method(code))
    }
}

impl Code for By {
    #[inline(always)]
    fn code(self) -> NonZeroU32 {
        match self {
            By::Method(m) => m.0,
            By::Outside => OUTSIDE,
            By::Unknown => UNKNOWN,
        }
    }
    fn of(code: NonZeroU32) -> Option<By> {
        Some(match code {
            OUTSIDE => By::Outside,
            UNKNOWN => By::Unknown,
            n => By::Method(Method(n)),
        })
    }
}

impl Code for Class {
    #[inline(always)]
    fn code(self) -> NonZeroU32 {
        match self {
            Class::Known(c) => c.0,
            Class::Unknown => UNKNOWN,
        }
    }
    fn of(code: NonZeroU32) -> Option<Class> {
        match code {
            OUTSIDE => None,
            UNKNOWN => Some(Class::Unknown),
            n => Some(Class::Known(ClassNumber(n))),
        }
    }
}

impl Pair {
    /// Two values as one number.
    #[inline(always)]
    pub fn new(first: impl Code, second: impl Code) -> Pair {
        let (first, second) = (NonZeroU64::from(first.code()), NonZeroU64::from(second.code()));
        // The lower half is never 0, so the whole isn't either.
        Pair(second | (first.get() << 32))
    }

    /// The number for the table.
    #[inline(always)]
    pub fn number(self) -> u64 {
        self.0.get()
    }

    /// The two values of a number out of the table. `None`: the place is free.
    pub fn read<A: Code, B: Code>(number: u64) -> Option<(A, B)> {
        let half = |n: u64| NonZeroU32::new(n as u32);
        Some((A::of(half(number >> 32)?)?, B::of(half(number)?)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_case_comes_back_out_of_a_table_and_none_is_free() {
        let (m, c) = (
            |n| By::Method(Method::new(n).unwrap()),
            |n| Class::Known(ClassNumber::new(n).unwrap()),
        );
        let whos = [m(1), m(crate::limits::METHODS - 1), By::Outside, By::Unknown];
        let whats = [c(1), c(crate::limits::CLASSES as u32), Class::Unknown];
        let mut seen = std::collections::BTreeSet::new();
        for who in whos {
            for what in whats {
                let number = Pair::new(who, what).number();
                assert_ne!(number, 0);
                assert!(seen.insert(number), "two pairs with one number");
                assert_eq!(Pair::read::<By, Class>(number), Some((who, what)));
            }
        }
        assert_eq!(Pair::read::<By, Class>(0), None, "a free place");
        assert_eq!(Pair::read::<By, Class>(1 << 32), None, "half a pair");
        assert_eq!(Method::new(0), None);
    }

    #[test]
    fn a_case_takes_no_more_room_than_a_number() {
        assert_eq!((size_of::<Class>(), size_of::<Place>()), (4, 4));
    }

    #[test]
    fn each_case_says_what_it_is() {
        assert_eq!(By::Outside.to_string(), "outside the counted methods");
        assert!(By::Unknown.to_string().starts_with("not known"));
        assert!(Class::Unknown.to_string().starts_with("not known"));
        assert_eq!(By::Method(Method::new(3).unwrap()).to_string(), "method 3");
        assert_eq!(Place::at(0), Place::Unknown);
    }
}
