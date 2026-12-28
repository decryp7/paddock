//! The one way to write a line of this tool's own output.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use std::fmt::Arguments;
use std::io::Write;

/// Writes `line` and a line end to `out`: `say(out, format_args!("{n} folders"))`.
///
/// A line that could not be written is dropped, and only here: whoever read our output has gone, and nobody is left to hear of it. The result of
/// the command is its exit code, which doesn't depend on it. It is not for a file that somebody reads later: there the error belongs to the caller.
pub fn say(out: &mut (impl Write + ?Sized), line: Arguments<'_>) {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "the reader of our output has gone, and nobody is left to tell"
    )]
    let _ = writeln!(out, "{line}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_written_whole_and_a_reader_that_has_gone_ends_nothing() {
        let mut out = Vec::new();
        say(&mut out, format_args!("{} folders", 3));
        assert_eq!(out, b"3 folders\n");
        let (reader, mut writer) = std::io::pipe().unwrap();
        drop(reader);
        say(&mut writer, format_args!("nobody reads this"));
    }
}
