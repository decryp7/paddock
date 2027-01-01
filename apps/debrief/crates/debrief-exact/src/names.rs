//! Puts one name together from the pieces that .NET gives: outer types, type arguments, array, method, parameters.

use crate::limits;
use crate::signature::{type_text, Signature};

/// Stands at the end of a name that was cut.
pub const CUT: char = '…';

/// A type with the types around it, the innermost first, as .NET gives them: `Outer+Inner`.
pub fn nested(innermost_first: &[String]) -> String {
    innermost_first.iter().rev().map(String::as_str).collect::<Vec<_>>().join("+")
}

/// A type or method with its type arguments: ``List`1<System.Int32>``.
pub fn with_arguments(name: &str, arguments: &[String]) -> String {
    if arguments.is_empty() {
        name.to_string()
    } else {
        format!("{name}<{}>", arguments.join(","))
    }
}

/// An array: `System.Byte[]`, with two dimensions `System.Byte[,]`. A dimension count that can't be right is cut.
pub fn array(element: &str, rank: u32) -> String {
    format!("{element}[{}]", ",".repeat(rank.clamp(1, 32) as usize - 1))
}

/// A method: `Shop.Orders.Save(System.Int32)`. Without a readable signature it says so: `Shop.Orders.Save(?)`.
pub fn method(
    of: &str,
    name: &str,
    arguments: &[String],
    signature: Option<&Signature>,
    name_of: &dyn Fn(u32) -> Option<String>,
) -> String {
    let parameters = match signature {
        Some(s) => s.parameters.iter().map(|t| type_text(t, name_of)).collect::<Vec<_>>().join(", "),
        None => "?".to_string(),
    };
    let name = with_arguments(name, arguments);
    clean(&if of.is_empty() {
        format!("{name}({parameters})")
    } else {
        format!("{of}.{name}({parameters})")
    })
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
        assert_eq!(with_arguments("Gen`1", &[s("System.Int32")]), "Gen`1<System.Int32>");
        assert_eq!(with_arguments("Plain", &[]), "Plain");
        assert_eq!(array("Slot", 1), "Slot[]");
        assert_eq!(array("Slot", 3), "Slot[,,]");
        assert_eq!(array("Slot", 0), "Slot[]");
        assert_eq!(array("Slot", u32::MAX).len(), "Slot[]".len() + 31);
        let two = parse(&[0x00, 0x02, 0x01, 0x08, 0x0e]).unwrap();
        assert_eq!(
            method("App.Orders", "Save", &[], Some(&two), &|_| None),
            "App.Orders.Save(System.Int32, System.String)"
        );
        assert_eq!(method("App.Orders", "Save", &[], None, &|_| None), "App.Orders.Save(?)");
        assert_eq!(method("", "Main", &[s("T")], None, &|_| None), "Main<T>(?)");
    }

    /// The reason for reading signatures at all: one name, two methods.
    #[test]
    fn two_methods_with_one_name_stay_apart() {
        let name = |bytes: &[u8]| method("Box", "Put", &[], parse(bytes).ok().as_ref(), &|_| None);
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
