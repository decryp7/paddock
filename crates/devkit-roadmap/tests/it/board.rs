//! The board: what stands in which column, that no text of an entry becomes part of the page, and that it can be read.

use crate::common::{MONDAY, at, decision, entry, map, now, with_branch};
use devkit_roadmap::{BOARD_MARK, Blind, Filter, Kind, Roadmap, Settings, State, board};

fn page(m: &Roadmap, settings: &Settings, tag: Option<&str>) -> String {
    let filter = Filter {
        tag: tag.map(String::from),
        adrs: false,
    };
    let head = ["2 changes are not on the server".to_string()];
    let clock = at(MONDAY + 3 * 3600);
    board(m, settings, &Blind, &clock, &filter, &head, None)
}

/// The text of the column `name`, up to the next one.
fn column<'a>(html: &'a str, name: &str) -> &'a str {
    let from = html
        .split_once(&format!("aria-label=\"{name}\">"))
        .unwrap_or_else(|| panic!("no column {name}"))
        .1;
    from.split_once("</section>").unwrap().0
}

fn cards(column: &str) -> Vec<&str> {
    column.split("<li>").skip(1).collect()
}

fn ann() -> Settings {
    let mut s = Settings::default();
    s.me = Some("ann".into());
    s
}

/// One entry of every kind of card.
fn busy() -> Roadmap {
    let mut mine = entry(1, State::Next);
    mine.owner = Some("ann".into());
    let mut blocked = entry(2, State::Next);
    blocked.needs = vec![1, 4];
    let mut question = entry(3, State::Next);
    question.kind = Kind::Question;
    let mut hot = with_branch(5, State::Building);
    hot.urgent = Some("main is red".into());
    let mut ready = with_branch(6, State::Building);
    ready.ready = true;
    let mut cleared = with_branch(8, State::Landing);
    cleared.cleared = Some(devkit_roadmap::Cleared {
        head: "98ecb7f4f8".into(),
        review: "r.md".into(),
        at: now().at,
    });
    let mut theirs = entry(16, State::Next);
    theirs.kind = Kind::Question;
    theirs.owner = Some("bob".into());
    let mut own_but_finished = decision(17);
    own_but_finished.owner = Some("ann".into());
    let mut own_but_blocked = entry(19, State::Next);
    own_but_blocked.owner = Some("ann".into());
    own_but_blocked.needs = vec![1];
    let mut part = entry(11, State::Next);
    part.serves = vec![10];
    let mut finished = entry(12, State::Done);
    finished.serves = vec![10, 13, 17];
    finished.moved = Some(now().at);
    let mut old = entry(14, State::Done);
    old.moved = Some(at(MONDAY - 2 * 86_400).at);
    Roadmap::new(
        vec![
            mine,
            blocked,
            question,
            with_branch(4, State::Building),
            hot,
            ready,
            with_branch(7, State::Review),
            cleared,
            entry(9, State::Inbox),
            decision(10),
            part,
            decision(13),
            theirs,
            own_but_finished,
            own_but_blocked,
            entry(18, State::Building),
            entry(15, State::Parked),
        ],
        vec![finished, old],
    )
}

#[test]
fn every_entry_stands_in_its_column_with_its_marks() {
    let html = page(&busy(), &ann(), None);
    assert!(html.starts_with(BOARD_MARK));
    // Should a text ever get through, the browser still loads and runs nothing.
    assert!(html.contains("content=\"default-src 'none'; style-src 'unsafe-inline'\""));
    let ids = |name: &str| -> Vec<String> {
        let id = |c: &&str| {
            let foot = c.split_once("class=\"foot\">").unwrap().1;
            foot.split([' ', '<']).next().unwrap().to_string()
        };
        cards(column(&html, name)).iter().map(id).collect()
    };
    assert_eq!(ids("inbox"), ["9"]);
    assert_eq!(ids("waits for you"), ["1", "3"]);
    assert_eq!(ids("next"), ["2", "11", "16", "19"]);
    assert_eq!(ids("building"), ["4", "5", "6", "18"]);
    assert_eq!(ids("review"), ["7"]);
    assert_eq!(ids("landing"), ["8"]);
    assert_eq!(
        ids("done today"),
        ["12"],
        "not the one of the day before yesterday"
    );
    // The columns are the page's order: what waits for the person first.
    assert!(html.find("waits for you") < html.find("aria-label=\"inbox\""));
    let foot = html.split_once("<footer>").unwrap().1;
    assert!(
        foot.contains("3 decisions and headings are not cards: `roadmap find &lt;words&gt;`"),
        "{foot}"
    );
    assert!(
        foot.contains("The parts of 2 are all finished: `roadmap` names"),
        "{foot}"
    );
    let has = |name: &str, n: usize, marks: &[&str]| {
        let all = cards(column(&html, name));
        let got: Vec<&str> = all[n]
            .split("<span class=\"mark ")
            .skip(1)
            .map(|m| m.split_once('>').unwrap().1.split_once('<').unwrap().0)
            .collect();
        assert_eq!(got, marks, "{name} {n}");
    };
    has("waits for you", 0, &[]);
    has("waits for you", 1, &["question"]);
    has("next", 0, &["blocked by 1, 4"]);
    has("next", 1, &[]);
    has("next", 2, &["question"]);
    has("next", 3, &["blocked by 1"]);
    has("building", 0, &[]);
    has("building", 1, &["urgent: main is red", "not counted"]);
    has("building", 2, &["ready for review"]);
    has("building", 3, &["no branch, not counted"]);
    has("landing", 0, &["cleared"]);
    assert!(
        column(&html, "waits for you").contains("<p class=\"foot\">1 \u{b7} "),
        "number, age, owner"
    );
    assert!(cards(column(&html, "waits for you"))[0].contains(" \u{b7} ann</p>"));
    assert!(
        html.contains("`roadmap` names what to close. Not measured: "),
        "{html}"
    );
    assert!(html.contains("As of 2026-03-02 12:00; 2 changes are not on the server"));
}

/// What the page of a phone shows as "for you" is what the board shows there.
#[test]
fn for_you_is_what_only_the_person_can_do_or_answer() {
    let of =
        |m: &Roadmap, s: &Settings| -> Vec<u32> { m.for_you(s).iter().map(|e| e.id).collect() };
    assert_eq!(of(&busy(), &ann()), [1, 3]);
    // Nobody is named in the settings: a question that nobody owns still waits for the person.
    assert_eq!(of(&busy(), &Settings::default()), [3]);
}

/// The count and the limit stand on top; over the limit is a word, not only a colour. The urgent one does not count.
#[test]
fn a_column_says_its_count_and_its_limit() {
    let html = page(&busy(), &ann(), None);
    let used = busy().holding(State::Building).len();
    let head = column(&html, "building").split_once("</h2>").unwrap().0;
    assert!(
        head.contains(&format!("{used} of 1")) && head.contains("over the limit"),
        "{head}"
    );
    let head = column(&html, "review").split_once("</h2>").unwrap().0;
    assert!(head.contains("1 of 1") && !head.contains("over"), "{head}");
    assert!(column(&page(&map(vec![]), &ann(), None), "next").contains("nothing here"));
}

/// The page names its warnings itself, folded, and a text in one stays a text.
#[test]
fn the_warnings_stand_on_the_page_folded() {
    let none = page(&map(vec![entry(1, State::Next)]), &ann(), None);
    assert!(!none.contains("<details>"));
    let mut late = entry(1, State::Next);
    late.due = Some("2026-02-01".parse().unwrap());
    let mut twice = with_branch(2, State::Building);
    twice.branch = vec!["<b>".into()];
    let html = page(
        &map(vec![late, twice, with_branch(3, State::Building)]),
        &ann(),
        None,
    );
    let (_, folded) = html.split_once("<details><summary>").unwrap();
    let folded = folded.split_once("</details>").unwrap().0;
    assert!(
        folded.contains("<li>date: 1 was due 2026-02-01") && folded.contains("--due &lt;day&gt;"),
        "{folded}"
    );
    assert!(
        folded.contains("<li>limit: ") && !html.contains("<b>"),
        "{folded}"
    );
}

/// Hundreds of cards: the first ones are open to see, the others one click away and in the page for the browser's search.
#[test]
fn a_long_column_shows_its_first_cards_and_folds_the_rest() {
    let many = map((1..=412).map(|id| entry(id, State::Next)).collect());
    let html = page(&many, &ann(), None);
    let (open, folded) = column(&html, "next").split_once("<details>").unwrap();
    assert_eq!((cards(open).len(), cards(folded).len()), (25, 387));
    assert!(open.contains("412</span>") && folded.contains("<summary>387 more</summary>"));
    assert!(cards(open)[0].contains("entry 1<"), "in the order of work");
}

#[test]
fn a_tag_shows_only_its_entries_and_the_limits_stay_whole() {
    let mut m = busy();
    let mut tagged = entry(20, State::Next);
    tagged.tags = vec!["docs".into()];
    let mut all = m.open().to_vec();
    all.push(tagged);
    m = Roadmap::new(all, vec![]);
    let html = page(&m, &ann(), Some("docs"));
    assert_eq!(cards(html.split_once("<main>").unwrap().1).len(), 1);
    assert!(
        html.contains("only entries tagged docs") && column(&html, "review").contains("1 of 1")
    );
}

/// The texts of `m` with signs that mean something in HTML, in every place a board shows one.
fn hostile() -> (Roadmap, Settings) {
    let bad = "</p><script>document.title='x'</script><img src=x onerror=\"document.title='y'\">&amp; 'q'";
    let mut e = with_branch(1, State::Building);
    e.title = bad.into();
    e.owner = Some(bad.into());
    e.urgent = Some(bad.into());
    let mut d = decision(2);
    d.title = bad.into();
    let mut s = Settings::default();
    s.names
        .insert(State::Next, "\" onfocus=\"x\"><script>x</script>".into());
    (map(vec![e, d]), s)
}

#[test]
fn no_text_of_an_entry_becomes_part_of_the_page() {
    let (m, s) = hostile();
    let broken = "<b>line 3</b>";
    let filter = Filter {
        tag: Some("<i>".into()),
        adrs: false,
    };
    let whole = board(
        &m,
        &s,
        &Blind,
        &now(),
        &Filter::default(),
        &["<u>".into()],
        Some(broken),
    );
    let tagged = board(&m, &s, &Blind, &now(), &filter, &[], None);
    for html in [&whole, &tagged] {
        for tag in ["<script", "<img", "<b>", "<u>", "<i>"] {
            assert!(!html.contains(tag), "{tag} got into the page");
        }
    }
    assert!(
        !whole.contains("\" onfocus="),
        "a text got out of its attribute"
    );
    // The control: the texts are there, as texts.
    assert!(
        whole.contains("&lt;script&gt;document.title=&#39;x&#39;") && whole.contains("&amp;amp;")
    );
    assert!(whole.contains("&lt;b&gt;line 3&lt;/b&gt;") && tagged.contains("tagged &lt;i&gt;"));
}

/// The page is opened from the disk and is all there is: no script, no picture, no style or address from elsewhere.
#[test]
fn the_page_loads_nothing() {
    let html = page(&busy(), &ann(), None);
    for sign in [
        "<script", "<img", "<link", "<iframe", "src=", "href=", "url(", "@import", "://",
    ] {
        assert!(!html.contains(sign), "{sign}");
    }
}

/// A long title takes six lines of its card; the whole of it is still in the page.
#[test]
fn a_long_title_is_cut_by_the_style_and_whole_in_the_page() {
    let mut e = entry(1, State::Next);
    e.title = "long \"title\" ".repeat(60).trim().into();
    let html = page(&map(vec![e]), &ann(), None);
    let whole = "long &quot;title&quot; ".repeat(60);
    let whole = whole.trim();
    assert!(html.contains(&format!("<p class=\"title\" title=\"{whole}\">{whole}</p>")));
    assert!(html.contains(".cut li .title {") && html.contains("-webkit-line-clamp: 6;"));
    // What waits for the person is read whole: an exception at its end must not be missed.
    let of = |name: &str| {
        let before = html
            .split_once(&format!("aria-label=\"{name}\""))
            .unwrap()
            .0;
        before.rsplit_once("<section").unwrap().1.to_string()
    };
    assert!(of("next").contains("class=\"cut\"") && !of("waits for you").contains("cut"));
}

/// The colours of one look, by name.
fn colours(style: &str) -> std::collections::BTreeMap<&str, [f64; 3]> {
    let part =
        |hex: &str, at: usize| f64::from(u8::from_str_radix(&hex[at..at + 2], 16).unwrap()) / 255.0;
    style
        .split(['{', ';'])
        .filter_map(|d| d.trim().strip_prefix("--")?.split_once(": #"))
        .map(|(name, hex)| (name, [part(hex, 0), part(hex, 2), part(hex, 4)]))
        .collect()
}

/// WCAG's relative luminance.
fn light(rgb: [f64; 3]) -> f64 {
    let [r, g, b] = rgb.map(|v| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn contrast(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Every text on every ground the style puts it on, in the light and in the dark look: WCAG AA for small text.
#[test]
fn every_text_can_be_read_in_the_light_and_in_the_dark_look() {
    let html = page(&busy(), &ann(), None);
    let style = html
        .split_once("<style>")
        .unwrap()
        .1
        .split_once("</style>")
        .unwrap()
        .0;
    let (first, rest) = style
        .split_once("@media (prefers-color-scheme: dark) {")
        .unwrap();
    let dark = colours(rest.split_once("\n}").unwrap().0);
    let bright = colours(first);
    assert!(
        light(bright["bg"]) > 0.8 && light(dark["bg"]) < 0.05,
        "which look is which"
    );
    for look in [&bright, &dark] {
        for (text, grounds) in [
            ("text", &["bg", "column", "card", "plain"][..]),
            ("soft", &["bg", "column", "card"]),
            ("on-you", &["you"]),
            ("on-good", &["good"]),
            ("on-bad", &["bad"]),
            // Another page writes its links in it.
            ("focus", &["bg", "card"]),
        ] {
            for ground in grounds {
                let found = contrast(look[text], look[ground]);
                assert!(found >= 4.5, "{text} on {ground}: {found:.2}");
            }
        }
        for ground in ["bg", "column"] {
            assert!(
                contrast(look["focus"], look[ground]) >= 3.0,
                "the focus on {ground}"
            );
        }
    }
    // The control: a pair that is too close is seen.
    assert!(contrast(bright["line"], bright["card"]) < 4.5);
    // No colour stands in the style beside the named ones, so none escapes this test.
    let named = bright.len() + dark.len();
    assert_eq!(style.matches('#').count(), named);
}
