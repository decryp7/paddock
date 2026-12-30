//! Whether an edit of a script changed only its comments and blank lines (user decision 257, 2026-12-04): such an edit reaches nothing,
//! because no job, step or test can behave differently. Train ax: one comment line in `scripts/vm-lock.sh` marked the installers and
//! release jobs of seven apps.
//!
//! The two revisions are compared as [`code_text`]: the text with its comments and blank lines taken out. Where the comments are is
//! the language's own answer, never a line pattern (ER-42): shell on tree-sitter-bash (a `#` in a quote, `$'..'`, `${#v}`, `$#` or the
//! body of a here-document is no comment) and JavaScript and TypeScript on oxc (its comment list, with the spans of string and
//! template literals kept whole). Every other language (PowerShell, Python) answers `None`, and so does a text the parser cannot
//! read: `None` on either side means "changed", the fail-closed answer.
//!
//! What stays code: the `#!` line, every line that starts inside a string, a template literal or a here-document (their blank lines
//! and `#` are data), and the trailing white space of a line without a comment (an escaped space ends a shell word). A line
//! continuation (`\` at the end of a shell line) makes the next line part of the same command, so a comment or blank line right after
//! one is not removable: `None`.

use oxc_allocator::Allocator;
use oxc_ast::ast::{StringLiteral, TemplateLiteral};
use oxc_ast_visit::Visit;
use oxc_parser::Parser;
use oxc_span::SourceType;
use tree_sitter::Node;

/// What a language's reader found in a text: the byte ranges of its comments and of the literals whose insides are data.
struct Found {
    comments: Vec<(usize, usize)>,
    data: Vec<(usize, usize)>,
    /// A backslash at the end of a line continues the command (shell only).
    continuation: bool,
}

/// The comments of `path`'s language in `text`, or `None` for a language without a reader or a text the reader cannot parse.
fn find(path: &str, text: &str) -> Option<Found> {
    let ext = path.rsplit('.').next().unwrap_or("");
    match ext {
        "sh" | "bash" => shell(text),
        "mjs" | "cjs" | "js" | "ts" | "mts" | "cts" => javascript(path, text),
        _ => None,
    }
}

fn shell(text: &str) -> Option<Found> {
    let mut parser = tree_sitter::Parser::new();
    // conformance: dropped-error — without a reader the text counts as changed
    parser.set_language(&tree_sitter_bash::LANGUAGE.into()).ok()?;
    let tree = parser.parse(text, None)?;
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }
    let mut found = Found {
        comments: Vec::new(),
        data: Vec::new(),
        continuation: true,
    };
    collect_shell(root, &mut found);
    found.comments.sort_unstable();
    found.data.sort_unstable();
    Some(found)
}

fn collect_shell(node: Node, out: &mut Found) {
    match node.kind() {
        "comment" => out.comments.push((node.start_byte(), node.end_byte())),
        // The insides of these are data: a blank line or a `#` there changes the value.
        "heredoc_body" | "string" | "raw_string" | "ansi_c_string" | "translated_string" => {
            out.data.push((node.start_byte(), node.end_byte()));
        }
        _ => {}
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_shell(child, out);
    }
}

/// Spans of the string and template literals.
struct Literals(Vec<(usize, usize)>);

impl<'a> Visit<'a> for Literals {
    fn visit_string_literal(&mut self, it: &StringLiteral<'a>) {
        self.0.push((it.span.start as usize, it.span.end as usize));
    }

    fn visit_template_literal(&mut self, it: &TemplateLiteral<'a>) {
        self.0.push((it.span.start as usize, it.span.end as usize));
    }
}

fn javascript(path: &str, text: &str) -> Option<Found> {
    // conformance: dropped-error — as above
    let source_type = SourceType::from_path(path).ok()?;
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, text, source_type).parse();
    if parsed.fatal_error || parsed.diagnostics.iter().next().is_some() {
        return None;
    }
    let mut literals = Literals(Vec::new());
    literals.visit_program(&parsed.program);
    let mut comments: Vec<(usize, usize)> = parsed
        .program
        .comments
        .iter()
        .map(|c| (c.span.start as usize, c.span.end as usize))
        .collect();
    comments.sort_unstable();
    literals.0.sort_unstable();
    Some(Found {
        comments,
        data: literals.0,
        continuation: false,
    })
}

/// Whether `at` is inside one of the sorted `ranges` (after its first byte, up to its last): a line that starts there starts inside it.
fn inside(ranges: &[(usize, usize)], at: usize) -> bool {
    let i = ranges.partition_point(|r| r.0 < at);
    // Ranges can nest (a string in a command substitution in a string), so look back at every earlier start.
    ranges[..i].iter().any(|r| r.1 > at)
}

/// The text of `path` with its comments and blank lines taken out, or `None` when that cannot be told (a language without a reader, a
/// text the reader cannot parse, a comment or blank line that a line continuation makes part of a command).
pub fn code_text(path: &str, text: &str) -> Option<String> {
    let found = find(path, text)?;
    let mut out = String::with_capacity(text.len());
    let mut start = 0;
    let mut previous_continues = false;
    for line in text.split_inclusive('\n') {
        let end = start + line.len();
        let body = line.strip_suffix('\n').unwrap_or(line);
        let body_end = start + body.len();
        let starts_in_data = inside(&found.data, start);
        // The comment bytes of this line (a block comment can span lines: the part on this line).
        let removed: Vec<(usize, usize)> = if starts_in_data {
            Vec::new()
        } else {
            found
                .comments
                .iter()
                .filter(|c| c.0 < body_end && c.1 > start)
                // A comment that starts inside a literal (a command substitution in a string) stays as it is.
                .filter(|c| !inside(&found.data, c.0))
                // The `#!` line is code, not a comment.
                .filter(|c| !(c.0 == 0 && text.starts_with("#!")))
                .map(|c| (c.0.max(start), c.1.min(body_end)))
                .collect()
        };
        let mut kept = String::new();
        let mut at = start;
        for (a, b) in &removed {
            kept.push_str(&text[at..*a]);
            at = (*b).max(at);
        }
        kept.push_str(&text[at..body_end]);
        let dropped = if removed.is_empty() {
            !starts_in_data && body.trim().is_empty()
        } else {
            kept = kept.trim_end().to_string();
            kept.trim().is_empty()
        };
        // A comment or blank line after a continuation is part of the command: removing it can change what the command is.
        if dropped && previous_continues {
            return None;
        }
        if !dropped {
            out.push_str(&kept);
            out.push('\n');
        }
        previous_continues = found.continuation && !starts_in_data && ends_in_odd_backslashes(&kept);
        start = end;
    }
    Some(out)
}

/// Whether `line` ends in an odd number of backslashes (the last one escapes the newline).
fn ends_in_odd_backslashes(line: &str) -> bool {
    (line.len() - line.trim_end_matches('\\').len()) % 2 == 1
}

/// Whether `before` and `after` differ only in comments and blank lines: both read, and equal as [`code_text`]. `false` for anything
/// that cannot be told (the fail-closed answer: the file counts as changed).
pub fn comment_only(path: &str, before: &str, after: &str) -> bool {
    match (code_text(path, before), code_text(path, after)) {
        (Some(b), Some(a)) => b == a,
        _ => false,
    }
}

#[cfg(test)]
mod tests;
