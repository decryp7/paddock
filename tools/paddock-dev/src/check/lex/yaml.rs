//! YAML on tree-sitter-yaml: a comment is a `comment` node, so a `#` inside a quoted scalar, a block scalar (`run: |` scripts included:
//! their content is a string; the shell comments of such a script are not YAML comments) or glued to a plain scalar is no comment, and an
//! apostrophe inside a plain scalar (`name: don't build # why`) opens no quote.

/// The tags of a YAML document as `(line, text)` (the 1-based line of the tag, the tag as written: `!cancelled()`, `!!str`).
pub fn tags(text: &str) -> Vec<(usize, String)> {
    let mut parser = tree_sitter::Parser::new();
    if parser.set_language(&tree_sitter_yaml::LANGUAGE.into()).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(text, None) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if node.kind() == "tag" {
            out.push((node.start_position().row + 1, text[node.start_byte()..node.end_byte()].to_string()));
            continue;
        }
        let mut cursor = node.walk();
        stack.extend(node.children(&mut cursor));
    }
    out.sort();
    out
}

/// The byte ranges of the comments of a YAML document.
pub fn comment_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut v = super::shell::comment_nodes(&tree_sitter_yaml::LANGUAGE.into(), text);
    v.sort_unstable();
    v
}

#[cfg(test)]
mod tests {
    use crate::check::lex::{Kind, comments_only};

    fn found(text: &str) -> Vec<String> {
        comments_only(text, Kind::Yaml)
            .split('\n')
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect()
    }

    #[test]
    fn tags_come_with_their_lines() {
        assert_eq!(
            super::tags("a:\n  if: !cancelled()\n  b: !!str 1\n"),
            [(2, "!cancelled()".to_string()), (3, "!!str".to_string())]
        );
        assert!(super::tags("a: '!x' # !y\n").is_empty());
    }

    #[test]
    fn a_plain_scalar_may_hold_an_apostrophe_and_a_block_scalar_holds_no_comment() {
        assert_eq!(found("- name: don't build # why\n"), ["# why"]);
        assert_eq!(found("run: echo '# no'\n"), Vec::<String>::new());
        assert_eq!(found("run: |\n  # in the script\n  ./dev x\n# real\n"), ["# real"]);
        assert_eq!(found("a: \"x # y\" # real\nb: 'it''s' # two\n"), ["# real", "# two"]);
    }
}
