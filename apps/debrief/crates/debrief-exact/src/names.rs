//! Puts one name together from the pieces that .NET gives: outer types, type arguments, array, method, parameters.

use crate::limits;
use crate::signature::{type_text, Signature};
use std::cell::Cell;
use std::fmt;

/// Stands at the end of a name that was cut.
pub const CUT: char = '…';

/// What is known of a name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Name {
    /// All of it.
    Whole(String),
    /// Some of it. A `?` stands in the text for each part that .NET didn't say. To show only: no other name may be compared with it.
    Part(String),
    /// Nothing.
    Unknown,
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.text())
    }
}

impl Name {
    /// To show.
    pub fn text(&self) -> &str {
        match self {
            Name::Whole(text) | Name::Part(text) => text,
            Name::Unknown => "?",
        }
    }

    /// Whether this is the type or method with that name. `None`: it may be, and nobody knows.
    pub fn is(&self, name: &str) -> Option<bool> {
        match self {
            Name::Whole(text) => Some(text == name),
            Name::Part(_) | Name::Unknown => None,
        }
    }

    /// Whether all of it is known.
    pub fn whole(&self) -> bool {
        matches!(self, Name::Whole(_))
    }

    /// A text put together from parts. It is whole only when each part is.
    fn joined(text: String, whole: bool) -> Name {
        let text = clean(&text);
        if whole {
            Name::Whole(text)
        } else {
            Name::Part(text)
        }
    }
}

impl From<Option<String>> for Name {
    fn from(said: Option<String>) -> Name {
        said.map_or(Name::Unknown, |text| Name::Whole(clean(&text)))
    }
}

/// A type with the types around it, the innermost first, as .NET gives them: `Outer+Inner`.
pub fn nested(innermost_first: &[String]) -> String {
    innermost_first.iter().rev().map(String::as_str).collect::<Vec<_>>().join("+")
}

/// A type or method with its type arguments: ``List`1<System.Int32>``.
pub fn with_arguments(name: &Name, arguments: &[Name]) -> Name {
    if arguments.is_empty() {
        return name.clone();
    }
    let texts: Vec<&str> = arguments.iter().map(Name::text).collect();
    Name::joined(
        format!("{name}<{}>", texts.join(",")),
        name.whole() && arguments.iter().all(Name::whole),
    )
}

/// An array of a type.
pub fn array_of(element: &Name, rank: u32) -> Name {
    Name::joined(array(element.text(), rank), element.whole())
}

/// An array: `System.Byte[]`, with two dimensions `System.Byte[,]`. A dimension count that can't be right is cut.
pub fn array(element: &str, rank: u32) -> String {
    format!("{element}[{}]", ",".repeat(rank.clamp(1, 32) as usize - 1))
}

/// A method: `Shop.Orders.Save(System.Int32)`. Without a readable signature it says so: `Shop.Orders.Save(?)`.
pub fn method(of: &Name, name: &str, arguments: &[Name], signature: Option<&Signature>, name_of: &dyn Fn(u32) -> Option<String>) -> Name {
    let all_said = Cell::new(signature.is_some());
    let noted = |token| {
        let said = name_of(token);
        all_said.set(all_said.get() && said.is_some());
        said
    };
    let parameters = match signature {
        Some(s) => s.parameters.iter().map(|t| type_text(t, &noted)).collect::<Vec<_>>().join(", "),
        None => "?".to_string(),
    };
    let name = with_arguments(&Name::Whole(name.to_string()), arguments);
    let text = if of.text().is_empty() {
        format!("{name}({parameters})")
    } else {
        format!("{of}.{name}({parameters})")
    };
    Name::joined(text, all_said.get() && of.whole() && name.whole())
}

/// A name without control characters and no longer than [`limits::NAME`] letters; a cut one ends with [`CUT`].
pub fn clean(name: &str) -> String {
    let mut letters = name.chars().map(|c| if c.is_control() { '\u{fffd}' } else { c });
    let mut kept: String = letters.by_ref().take(limits::NAME).collect();
    if letters.next().is_some() {
        kept.pop();
        kept.push(CUT);
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signature::parse;

    #[test]
    fn names_as_a_developer_knows_them() {
        let s = |x: &str| x.to_string();
        assert_eq!(nested(&[s("Inner"), s("Middle"), s("Shop.Outer")]), "Shop.Outer+Middle+Inner");
        assert_eq!(nested(&[]), "");
        assert_eq!(with_arguments(&w("Gen`1"), &[w("System.Int32")]), w("Gen`1<System.Int32>"));
        assert_eq!(with_arguments(&w("Plain"), &[]), w("Plain"));
        assert_eq!(array_of(&w("Slot"), 1), w("Slot[]"));
        assert_eq!(array("Slot", 1), "Slot[]");
        assert_eq!(array("Slot", 3), "Slot[,,]");
        assert_eq!(array("Slot", 0), "Slot[]");
        assert_eq!(array("Slot", u32::MAX).len(), "Slot[]".len() + 31);
        let two = parse(&[0x00, 0x02, 0x01, 0x08, 0x0e]).unwrap();
        assert_eq!(
            method(&w("App.Orders"), "Save", &[], Some(&two), &|_| None),
            w("App.Orders.Save(System.Int32, System.String)")
        );
        assert_eq!(
            method(&w(""), "Main", &[w("T")], Some(&two), &|_| None),
            w("Main<T>(System.Int32, System.String)")
        );
    }

    fn w(text: &str) -> Name {
        Name::Whole(text.to_string())
    }

    /// A gap anywhere makes the whole name one that nobody may compare.
    #[test]
    fn a_name_with_a_gap_says_so() {
        let p = |text: &str| Name::Part(text.to_string());
        let gap = Name::Unknown;
        assert_eq!(with_arguments(&w("List`1"), &[w("A"), gap.clone()]), p("List`1<A,?>"));
        assert_eq!(
            with_arguments(&w("List`1"), &[with_arguments(&w("List`1"), std::slice::from_ref(&gap))]),
            p("List`1<List`1<?>>")
        );
        assert_eq!(with_arguments(&gap, &[w("A")]), p("?<A>"));
        assert_eq!(with_arguments(&gap, &[]), Name::Unknown);
        assert_eq!(array_of(&gap, 2), p("?[,]"));
        let none = parse(&[0x00, 0x00, 0x01]).unwrap();
        let of_a_class = parse(&[0x00, 0x01, 0x01, 0x12, 0x0c]).unwrap();
        assert_eq!(
            method(&w("A"), "Save", &[], None, &|_| None),
            p("A.Save(?)"),
            "its parameters can't be read"
        );
        assert_eq!(
            method(&w("A"), "Save", &[], Some(&of_a_class), &|_| None),
            p("A.Save(?)"),
            "a parameter's type"
        );
        assert_eq!(
            method(&w("A"), "Save", &[], Some(&of_a_class), &|_| Some("B".into())),
            w("A.Save(B)")
        );
        assert_eq!(method(&gap, "Save", &[], Some(&none), &|_| None), p("?.Save()"));
        assert_eq!(method(&w("A"), "Save", &[gap], Some(&none), &|_| None), p("A.Save<?>()"));
        assert_eq!((w("?").is("?"), p("?").is("?"), Name::Unknown.is("?")), (Some(true), None, None));
        assert_eq!(w("A").is("B"), Some(false));
        assert_eq!((Name::from(None), Name::from(Some("A".to_string()))), (Name::Unknown, w("A")));
    }

    /// The reason for reading signatures at all: one name, two methods.
    #[test]
    fn two_methods_with_one_name_stay_apart() {
        let name = |bytes: &[u8]| method(&w("Box"), "Put", &[], parse(bytes).ok().as_ref(), &|_| None);
        assert_ne!(name(&[0x00, 0x01, 0x01, 0x08]), name(&[0x00, 0x01, 0x01, 0x0e]));
    }

    #[test]
    fn long_names_are_cut_and_say_so() {
        assert_eq!(clean(&"é".repeat(limits::NAME)).chars().count(), limits::NAME);
        assert!(!clean(&"é".repeat(limits::NAME)).ends_with(CUT));
        let cut = clean(&"é".repeat(limits::NAME + 1));
        assert_eq!(cut.chars().count(), limits::NAME);
        assert!(cut.ends_with(CUT));
        assert_eq!(clean("a\0b\nc"), "a\u{fffd}b\u{fffd}c");
    }
}
