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
    /// It is no text.
    NotText,
    /// More types than [`limits::WANTED`].
    TooMany(usize),
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RequestError::Unfinished => write!(f, "the request for a picture has no last line yet"),
            RequestError::NotText => write!(f, "the request for a picture is no text (UTF-8)"),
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
pub fn read(text: &[u8]) -> Result<Request, RequestError> {
    let body = text
        .strip_suffix(b"\n")
        .and_then(|t| t.strip_suffix(END.as_bytes()))
        .and_then(|t| t.strip_suffix(b"\n"))
        .ok_or(RequestError::Unfinished)?;
    let mut lines = std::str::from_utf8(body).map_err(|_| RequestError::NotText)?.split('\n');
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
            assert_eq!(read(text.as_bytes()), Ok(request));
            for n in 0..text.len() {
                assert_eq!(read(&text.as_bytes()[..n]), Err(RequestError::Unfinished), "the first {n} bytes");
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
        assert_eq!(read(text.as_bytes()), Err(RequestError::TooMany(33)));
        assert!(read(text.replacen("T\n", "", 1).as_bytes()).is_ok());
    }

    /// Whoever asked gets an answer that says so, and doesn't wait for nothing.
    #[test]
    fn what_is_no_text_is_refused() {
        assert_eq!(read(b"a\xff\nend\n"), Err(RequestError::NotText));
        assert_eq!(read(b"a\xff"), Err(RequestError::Unfinished));
    }
}
