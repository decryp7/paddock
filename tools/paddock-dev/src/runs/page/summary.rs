//! The one line of a run's own summary on the server that leads to the page, in Markdown.

use crate::shown::Shown;

/// `said` is how the run ended, when that is known; `page` is where its page lies, or why there is none. `by_hand` is the command that makes the
/// page on any machine.
pub fn line(said: Option<&Shown>, page: &Result<String, Shown>, by_hand: &str) -> String {
    let said = said.map_or_else(|| "How this run ended was not read.".into(), as_text);
    match page {
        Ok(link) => format!("**{said}** [Open the report]({link})\n"),
        Err(why) => format!(
            "**{said}** The report is not here: {}. This says nothing about the run itself. `{by_hand}` makes the report.\n",
            as_text(why)
        ),
    }
}

/// Text as it stands: every sign that could mean something in Markdown gets a backslash, so that a text from outside is no link and no picture.
fn as_text(text: &Shown) -> String {
    let sign = |c: char| [c.is_ascii_punctuation().then_some('\\'), Some(c)];
    text.as_str().chars().flat_map(sign).flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_leads_to_the_page_or_says_why_there_is_none() {
        let said: Shown = "3 jobs passed".into();
        let link = "https://ci.invalid/a/b/actions/runs/7/artifacts/run-page.html".to_string();
        assert_eq!(
            line(Some(&said), &Ok(link.clone()), "x"),
            format!("**3 jobs passed** [Open the report]({link})\n")
        );
        let none = line(None, &Err("the server is away".into()), "./dev ci run-page --run 7");
        assert_eq!(
            none,
            "**How this run ended was not read.** The report is not here: the server is away. This says nothing about the run itself. \
             `./dev ci run-page --run 7` makes the report.\n"
        );
    }

    #[test]
    fn a_text_from_outside_is_no_link_no_picture_and_no_markup() {
        let said: Shown = "![x](//a.invalid/p) <b> @all `c` a_b".into();
        let text = line(Some(&said), &Err("[y](z)".into()), "x");
        assert!(
            text.starts_with(r"**\!\[x\]\(\/\/a\.invalid\/p\) \<b\> \@all \`c\` a\_b** "),
            "{text}"
        );
        assert!(text.contains(r"\[y\]\(z\)"), "{text}");
    }
}
