//! How Debrief asks the running program for a picture of memory: a small file beside the results. The library removes it when the picture is in
//! the results.
//!
//! The first line is the picture's name, the following ones are types whose holders are wanted, and the last line is `end`. Without that line the
//! file is still being written. A type stands on a line of its own, because type names hold commas.

use crate::limits;
use std::fmt;

/// What the request's file is called: the results' file with this behind it.
pub const SUFFIX: &str = ".picture";
const END: &str = "end";

/// A request for a picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The picture's name.
    pub label: String,
    /// Types whose holders are wanted.
    pub types: Vec<String>,
}

/// Why there is no picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestError {
    /// The last line is missing: whoever writes it isn't done. Look again later.
    Unfinished,
    /// More types than [`limits::WANTED`].
    TooMany(usize),
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RequestError::Unfinished => write!(f, "the request for a picture has no last line yet"),
            RequestError::TooMany(n) => write!(f, "{n} types in one request; {} are possible", limits::WANTED),
        }
    }
}

impl std::error::Error for RequestError {}

/// Writes a request as text.
pub fn write(request: &Request) -> String {
    let mut text = one_line(&request.label);
    for t in &request.types {
        text.push('\n');
        text.push_str(&one_line(t));
    }
    text.push('\n');
    text.push_str(END);
    text.push('\n');
    text
}

fn one_line(text: &str) -> String {
    crate::names::clean(text)
}

/// Reads it.
pub fn read(text: &str) -> Result<Request, RequestError> {
    let body = text
        .strip_suffix('\n')
        .and_then(|t| t.strip_suffix(END))
        .ok_or(RequestError::Unfinished)?;
    let mut lines = body.strip_suffix('\n').ok_or(RequestError::Unfinished)?.split('\n');
    let label = crate::names::clean(lines.next().unwrap_or_default());
    let types: Vec<String> = lines.filter(|l| !l.is_empty()).map(crate::names::clean).collect();
    if types.len() > limits::WANTED {
        return Err(RequestError::TooMany(types.len()));
    }
    Ok(Request { label, types })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_reads_back_the_same() {
        for types in [vec![], vec!["Shop.Order".to_string(), "D`2<System.Int32,Shop.Order>".to_string()]] {
            let request = Request {
                label: "after login".into(),
                types,
            };
            let text = write(&request);
            assert_eq!(read(&text), Ok(request));
            for n in 0..text.len() {
                assert_eq!(read(&text[..n]), Err(RequestError::Unfinished), "the first {n} letters");
            }
        }
        assert_eq!(
            write(&Request {
                label: "a\nb".into(),
                types: vec![]
            }),
            "a\u{fffd}b\nend\n"
        );
    }

    #[test]
    fn too_many_types() {
        let text = format!("x\n{}end\n", "T\n".repeat(limits::WANTED + 1));
        assert_eq!(read(&text), Err(RequestError::TooMany(33)));
        assert!(read(&text.replacen("T\n", "", 1)).is_ok());
    }
}
