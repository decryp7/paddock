//! [`only_on_ci!`]: the mark of a test that may run in a CI job only.

/// The first line of a test that cleans up, ends programs that it did not start, or uses a program that is installed:
/// `only_on_ci!("removes the stores of ended sessions")`. Outside a CI job the test returns here as not measured, and on
/// our macOS runner too, because somebody works on that computer all day. Many functions that act ask the same guard and stop a test without this line; `paddock_env::test_guard` names them. A test
/// that has others act (`paddock-chromium`, `-startup`, `-plugin-host`, `-runtime`, `-setup`) needs the line by reading.
#[macro_export]
macro_rules! only_on_ci {
    ($what:expr) => {
        if let Err(where_it_is) = $crate::only_on_ci::permit() {
            $crate::not_measured!(
                &format!("not run here: {where_it_is}, and the test {}", $what),
                "run it on a CI machine with `./dev ci run-test --os linux`"
            );
        }
    };
}

pub use paddock_env::test_guard::permit;

/// Whether the function in `source` that begins with `signature` names `call` in one of its first `lines` lines of code: for a test that
/// keeps the question to the guard in front of what the function does.
///
/// # Panics
/// `source` has no such function.
#[track_caller]
pub fn asks_first(source: &str, signature: &str, call: &str, lines: usize) -> bool {
    let from = source
        .find(signature)
        .unwrap_or_else(|| panic!("there is no `{signature}`"));
    source[from..]
        .lines()
        .skip_while(|line| !line.ends_with('{'))
        .skip(1)
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with("//"))
        .take(lines)
        .any(|line| line.contains(call))
}

#[cfg(test)]
mod tests {
    use super::asks_first;

    #[test]
    fn a_question_counts_only_where_it_comes_first() {
        let source = "fn a(\n    x: u8,\n) {\n    // why\n    ask(x);\n    act(x);\n}\nfn b() {\n    act(1);\n    ask(1);\n}\n";
        assert!(asks_first(source, "fn a(", "ask(", 1));
        assert!(!asks_first(source, "fn b(", "ask(", 1));
        assert!(asks_first(source, "fn b(", "ask(", 2));
    }
}
