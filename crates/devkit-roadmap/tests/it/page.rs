//! The frame of every page: what it lets the browser do, that no text gets out of its place, and its two looks.

use devkit_roadmap::{Attribute, Frame, Html, Script};

const HOSTILE: &str = "\"'></p><script>alert('x')</script><img src=x onerror=alert(1)>&amp;";
const ESCAPED: &str = "&quot;&#39;&gt;&lt;/p&gt;&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt;&lt;img src=x onerror=alert(1)&gt;&amp;amp;";

fn body(html: Html) -> String {
    let frame = Frame {
        mark: "<!doctype html><!-- a test -->",
        title: "A test",
        look: "p { margin: 0; }\n",
        script: None,
    };
    let page = frame.page(&Html::new(), &html, &Html::new());
    let (_, main) = page.split_once("<main>\n").unwrap();
    main.split_once("</main>").unwrap().0.to_string()
}

/// Every way a text gets into a page: as a text, in an attribute, in an element, as an address and in a link.
#[test]
fn a_text_stays_a_text_on_every_way_into_a_page() {
    assert_eq!(body(Html::text(HOSTILE)), ESCAPED);
    assert_eq!(
        body(Html::element(
            "p",
            &[(Attribute::DataOf, "1 2"), (Attribute::Title, HOSTILE)],
            Html::text(HOSTILE)
        )),
        format!("<p data-of=\"1 2\" title=\"{ESCAPED}\">{ESCAPED}</p>")
    );
    let address = format!("https://ci.invalid/{HOSTILE}");
    assert_eq!(
        body(Html::link(&address, Html::text(HOSTILE))),
        format!("<a href=\"https://ci.invalid/{ESCAPED}\">{ESCAPED}</a>")
    );
    let pieces: Html = [Html::fixed("<b>"), Html::text(HOSTILE), Html::fixed("</b>")].into();
    assert_eq!(body(pieces), format!("<b>{ESCAPED}</b>"));
}

/// A page counts its own marks. A text that looks like one is none.
#[test]
fn a_text_cannot_add_a_mark() {
    let mark = "<b>not known</b>";
    let page: Html = [Html::fixed(mark), Html::text(mark), Html::fixed(mark)].into();
    assert_eq!(page.count(mark), 2);
}

/// An address that would run something when it is tapped makes no link.
#[test]
fn only_an_address_of_the_web_makes_a_link() {
    for address in ["javascript:alert(1)", " https://x", "data:text/html,x", ""] {
        assert_eq!(body(Html::link(address, Html::text("run 7"))), "run 7");
    }
}

/// The browser loads nothing, and runs only the script that the page was made with.
#[test]
fn a_page_lets_the_browser_do_only_what_it_was_made_with() {
    let mut frame = Frame {
        mark: "<!doctype html><!-- a test -->",
        title: "A test",
        look: "",
        script: None,
    };
    let page = |f: &Frame| f.page(&Html::new(), &Html::new(), &Html::new());
    let without = page(&frame);
    assert!(without.starts_with("<!doctype html><!-- a test -->\n<html"));
    assert!(without.contains("content=\"default-src 'none'; style-src 'unsafe-inline'\">"));
    assert!(!without.contains("script"));
    frame.script = Some(Script {
        text: "let a = 1;",
        sha256: "abc=",
    });
    let with = page(&frame);
    assert!(with.contains(
        "content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'sha256-abc='\">"
    ));
    assert!(with.contains("<script>let a = 1;</script>"));
}

/// A colour that only one look names would keep the other look's value.
#[test]
fn every_colour_stands_in_both_looks() {
    let css = include_str!("../../src/page.css");
    let names = |part: &str| -> Vec<String> {
        part.split(['{', ';'])
            .filter_map(|d| Some(d.trim().strip_prefix("--")?.split_once(':')?.0.to_string()))
            .collect()
    };
    let (light, rest) = css
        .split_once("@media (prefers-color-scheme: dark) {")
        .unwrap();
    let dark = rest.split_once("\n}").unwrap().0;
    assert_eq!(names(light), names(dark));
    assert_eq!(names(light).len(), 14, "{:?}", names(light));
}
