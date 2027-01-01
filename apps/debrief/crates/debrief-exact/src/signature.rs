//! Reads the bytes in which .NET describes the parameters of a method (ECMA-335, part II, 23.2.1 to 23.2.12).
//!
//! Two methods may share a name and differ only in their parameters. Without these bytes their calls would be added up.

use crate::limits;
use std::fmt;

/// Why a signature can't be read. The method then keeps its name and shows "(?)" for its parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureError {
    /// The bytes end too early.
    Cut,
    /// A code that ECMA-335 doesn't name.
    UnknownCode(u8),
    /// It describes a field or something else, not a method.
    NotAMethod(u8),
    /// Types inside each other, deeper than [`limits::NESTED_TYPES`].
    TooDeep,
    /// More than [`limits::PARAMETERS`] in one list.
    TooMany(u32),
}

impl fmt::Display for SignatureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SignatureError::Cut => write!(f, "the signature ends too early"),
            SignatureError::UnknownCode(c) => write!(f, "the signature holds the unknown code {c:#04x}"),
            SignatureError::NotAMethod(c) => write!(f, "the signature {c:#04x} is not one of a method"),
            SignatureError::TooDeep => write!(f, "more than {} types inside each other", limits::NESTED_TYPES),
            SignatureError::TooMany(n) => write!(f, "{n} entries in one list; {} are read", limits::PARAMETERS),
        }
    }
}

impl std::error::Error for SignatureError {}

/// A type in a signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    /// A built-in type, such as `System.Int32`.
    Simple(&'static str),
    /// A class or value type, by its number in the module's own tables.
    Token(u32),
    /// The n-th type argument of the type.
    TypeArgument(u32),
    /// The n-th type argument of the method.
    MethodArgument(u32),
    /// An array with its number of dimensions.
    Array(Box<Type>, u32),
    /// A pointer.
    Pointer(Box<Type>),
    /// `ref`, `out` or `in`.
    Reference(Box<Type>),
    /// A generic type with its arguments.
    Generic(Box<Type>, Vec<Type>),
    /// A pointer to a function.
    Function(Box<Signature>),
}

/// The parameters of a method.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    /// How many type arguments the method takes.
    pub type_arguments: u32,
    /// What it returns.
    pub returns: Type,
    /// What it takes, without `this`.
    pub parameters: Vec<Type>,
}

/// The name of a built-in type by its code (ECMA-335 II.23.1.16).
pub fn simple(code: u8) -> Option<&'static str> {
    Some(match code {
        0x01 => "void",
        0x02 => "System.Boolean",
        0x03 => "System.Char",
        0x04 => "System.SByte",
        0x05 => "System.Byte",
        0x06 => "System.Int16",
        0x07 => "System.UInt16",
        0x08 => "System.Int32",
        0x09 => "System.UInt32",
        0x0a => "System.Int64",
        0x0b => "System.UInt64",
        0x0c => "System.Single",
        0x0d => "System.Double",
        0x0e => "System.String",
        0x16 => "System.TypedReference",
        0x18 => "System.IntPtr",
        0x19 => "System.UIntPtr",
        0x1c => "System.Object",
        _ => return None,
    })
}

const GENERIC: u8 = 0x10;
const SENTINEL: u8 = 0x41;

/// Reads the signature of a method.
pub fn parse(bytes: &[u8]) -> Result<Signature, SignatureError> {
    Reader { rest: bytes }.signature(0)
}

struct Reader<'a> {
    rest: &'a [u8],
}

impl Reader<'_> {
    fn byte(&mut self) -> Result<u8, SignatureError> {
        let (&first, rest) = self.rest.split_first().ok_or(SignatureError::Cut)?;
        self.rest = rest;
        Ok(first)
    }

    /// A compressed number of 1, 2 or 4 bytes (II.23.2).
    fn number(&mut self) -> Result<u32, SignatureError> {
        let first = self.byte()?;
        let (more, mut value) = match first {
            0x00..=0x7f => (0, u32::from(first)),
            0x80..=0xbf => (1, u32::from(first & 0x3f)),
            0xc0..=0xdf => (3, u32::from(first & 0x1f)),
            _ => return Err(SignatureError::UnknownCode(first)),
        };
        for _ in 0..more {
            value = (value << 8) | u32::from(self.byte()?);
        }
        Ok(value)
    }

    fn list_length(&mut self) -> Result<usize, SignatureError> {
        let n = self.number()?;
        if n as usize > limits::PARAMETERS {
            return Err(SignatureError::TooMany(n));
        }
        Ok(n as usize)
    }

    /// A type's number in the module's tables, packed into one number (II.23.2.8).
    fn token(&mut self) -> Result<u32, SignatureError> {
        let packed = self.number()?;
        let table = match packed & 3 {
            0 => 0x0200_0000,
            1 => 0x0100_0000,
            2 => 0x1b00_0000,
            _ => return Err(SignatureError::UnknownCode((packed & 0xff) as u8)),
        };
        Ok(table | (packed >> 2))
    }

    fn signature(&mut self, depth: usize) -> Result<Signature, SignatureError> {
        let kind = self.byte()?;
        // The low four bits say what it is: 0 to 5 and 9 are methods, 6 a field, 7 locals, 8 a property, 10 a list of type arguments.
        if !matches!(kind & 0x0f, 0..=5 | 9) {
            return Err(SignatureError::NotAMethod(kind));
        }
        let type_arguments = if kind & GENERIC != 0 { self.number()? } else { 0 };
        let count = self.list_length()?;
        let returns = self.a_type(depth)?;
        let mut parameters = Vec::with_capacity(count);
        for _ in 0..count {
            if self.rest.first() == Some(&SENTINEL) {
                self.byte()?;
            }
            parameters.push(self.a_type(depth)?);
        }
        Ok(Signature {
            type_arguments,
            returns,
            parameters,
        })
    }

    fn inner(&mut self, depth: usize) -> Result<Box<Type>, SignatureError> {
        Ok(Box::new(self.a_type(depth + 1)?))
    }

    fn a_type(&mut self, depth: usize) -> Result<Type, SignatureError> {
        if depth > limits::NESTED_TYPES {
            return Err(SignatureError::TooDeep);
        }
        let mut code = self.byte()?;
        // Notes for the compiler (`modreq`, `modopt`) and `pinned` say nothing that a person would read in a name. Each takes bytes, so this ends.
        while matches!(code, 0x1f | 0x20 | 0x45) {
            if code != 0x45 {
                self.token()?;
            }
            code = self.byte()?;
        }
        if let Some(name) = simple(code) {
            return Ok(Type::Simple(name));
        }
        Ok(match code {
            0x0f => Type::Pointer(self.inner(depth)?),
            0x10 => Type::Reference(self.inner(depth)?),
            0x11 | 0x12 => Type::Token(self.token()?),
            0x13 => Type::TypeArgument(self.number()?),
            0x1e => Type::MethodArgument(self.number()?),
            0x1d => Type::Array(self.inner(depth)?, 1),
            0x14 => {
                let element = self.inner(depth)?;
                let rank = self.number()?;
                // Sizes and lower bounds of the dimensions: read, because more follows them, and not shown.
                for _ in 0..2 {
                    for _ in 0..self.list_length()? {
                        self.number()?;
                    }
                }
                Type::Array(element, rank)
            }
            0x15 => {
                let of = self.inner(depth)?;
                let count = self.list_length()?;
                let mut arguments = Vec::with_capacity(count);
                for _ in 0..count {
                    arguments.push(self.a_type(depth + 1)?);
                }
                Type::Generic(of, arguments)
            }
            0x1b => Type::Function(Box::new(self.signature(depth + 1)?)),
            unknown => return Err(SignatureError::UnknownCode(unknown)),
        })
    }
}

/// Writes a type the way C# developers know it from stack traces. `name_of` gives the name for a number in the module's tables.
pub fn type_text(of: &Type, name_of: &dyn Fn(u32) -> Option<String>) -> String {
    let list = |types: &[Type]| types.iter().map(|t| type_text(t, name_of)).collect::<Vec<_>>().join(",");
    match of {
        Type::Simple(name) => (*name).to_string(),
        Type::Token(token) => name_of(*token).unwrap_or_else(|| "?".to_string()),
        Type::TypeArgument(n) => format!("!{n}"),
        Type::MethodArgument(n) => format!("!!{n}"),
        Type::Array(element, rank) => crate::names::array(&type_text(element, name_of), *rank),
        Type::Pointer(to) => format!("{}*", type_text(to, name_of)),
        Type::Reference(to) => format!("{}&", type_text(to, name_of)),
        Type::Generic(of, arguments) => format!("{}<{}>", type_text(of, name_of), list(arguments)),
        Type::Function(s) => format!("{}(*)({})", type_text(&s.returns, name_of), list(&s.parameters)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(bytes: &[u8]) -> Result<String, SignatureError> {
        let names = |token: u32| match token {
            0x0200_0002 => Some("App.Order".to_string()),
            0x0100_0005 => Some("System.Collections.Generic.List`1".to_string()),
            _ => None,
        };
        let s = parse(bytes)?;
        let parameters: Vec<String> = s.parameters.iter().map(|t| type_text(t, &names)).collect();
        Ok(format!("{} ({})", type_text(&s.returns, &names), parameters.join(", ")))
    }

    #[test]
    fn what_methods_take() {
        for (bytes, expected) in [
            (&[0x00, 0x00, 0x01][..], "void ()"),
            (&[0x20, 0x02, 0x08, 0x0e, 0x1d, 0x05], "System.Int32 (System.String, System.Byte[])"),
            (&[0x00, 0x01, 0x01, 0x12, 0x08], "void (App.Order)"),
            (&[0x00, 0x01, 0x01, 0x11, 0x0c], "void (?)"),
            (&[0x00, 0x01, 0x01, 0x10, 0x08], "void (System.Int32&)"),
            (&[0x00, 0x01, 0x01, 0x0f, 0x01], "void (void*)"),
            (
                &[0x10, 0x01, 0x01, 0x1e, 0x00, 0x15, 0x12, 0x15, 0x01, 0x13, 0x00],
                "!!0 (System.Collections.Generic.List`1<!0>)",
            ),
            (
                &[0x00, 0x01, 0x01, 0x14, 0x08, 0x02, 0x00, 0x02, 0x00, 0x00],
                "void (System.Int32[,])",
            ),
            (
                &[0x00, 0x01, 0x01, 0x1b, 0x00, 0x01, 0x08, 0x0d],
                "void (System.Int32(*)(System.Double))",
            ),
            // `modreq` before the type, as in an `in` parameter.
            (&[0x00, 0x01, 0x01, 0x1f, 0x0d, 0x10, 0x08], "void (System.Int32&)"),
            // vararg, with the mark before the further arguments.
            (&[0x05, 0x02, 0x01, 0x08, 0x41, 0x0e], "void (System.Int32, System.String)"),
        ] {
            assert_eq!(text(bytes).as_deref(), Ok(expected), "{bytes:02x?}");
        }
    }

    #[test]
    fn what_cannot_be_read_says_why() {
        for (bytes, expected) in [
            (&[][..], SignatureError::Cut),
            (&[0x00], SignatureError::Cut),
            (&[0x00, 0x02, 0x01, 0x08], SignatureError::Cut),
            (&[0x00, 0x01, 0x01, 0x12], SignatureError::Cut),
            (&[0x00, 0x00, 0x77], SignatureError::UnknownCode(0x77)),
            (&[0x00, 0xff], SignatureError::UnknownCode(0xff)),
            (&[0x06, 0x08], SignatureError::NotAMethod(0x06)),
            (&[0x00, 0x81, 0x01, 0x01], SignatureError::TooMany(257)),
        ] {
            assert_eq!(parse(bytes), Err(expected), "{bytes:02x?}");
        }
        let mut deep = vec![0x00, 0x00];
        deep.extend(std::iter::repeat_n(0x1d, limits::NESTED_TYPES));
        deep.push(0x08);
        assert!(parse(&deep).is_ok(), "the last depth that is read");
        deep.insert(2, 0x1d);
        assert_eq!(parse(&deep), Err(SignatureError::TooDeep));
    }

    #[test]
    fn numbers_of_each_length() {
        for (bytes, expected) in [
            (&[0x03][..], 0x03),
            (&[0x7f], 0x7f),
            (&[0x80, 0x80], 0x80),
            (&[0xbf, 0xff], 0x3fff),
            (&[0xc0, 0x00, 0x40, 0x00], 0x4000),
            (&[0xdf, 0xff, 0xff, 0xff], 0x1fff_ffff),
        ] {
            assert_eq!(Reader { rest: bytes }.number(), Ok(expected), "{bytes:02x?}");
        }
    }

    proptest::proptest! {
        #[test]
        fn never_panics(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..200)) {
            if let Ok(s) = parse(&bytes) {
                let _shown = type_text(&s.returns, &|_| None);
            }
        }
    }
}
