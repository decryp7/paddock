//! The board: what stands in which column, that no text of an entry becomes part of the page, and how a real browser shows it.

use crate::common::{MONDAY, at, decision, entry, map, now, with_branch};
use devkit_roadmap::{BOARD_MARK, Blind, Entry, Filter, Kind, Roadmap, Settings, State, board};
use paddock_chromium::{Chromium, LaunchOptions, Profile, Window, discover, launch};

/// Not a test: the orphan guardian of this binary, so that a killed run ends its browser.
#[test]
fn guardian_entry() {
    paddock_proc::guardian::serve_if_guardian();
}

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
    assert_eq!(ids("next"), ["2", "11", "16"]);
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

/// What the browser is asked about the page it shows: `[what it loaded, scripts and pictures, texts with too little contrast, whether the
/// page itself scrolls sideways, cards one can see, the title]`. Contrast is WCAG's formula on the colours the browser computed.
const LOOK: &str = r"(() => {
  const rgb = c => c.match(/[\d.]+/g).map(Number);
  const light = c => { const [r, g, b] = rgb(c).slice(0, 3).map(v => (v /= 255) <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
    return 0.2126 * r + 0.7152 * g + 0.0722 * b; };
  const solid = c => { const p = rgb(c); return p.length < 4 || p[3] > 0; };
  const behind = e => { while (e && !solid(getComputedStyle(e).backgroundColor)) e = e.parentElement; return getComputedStyle(e || document.body).backgroundColor; };
  const weak = [];
  let texts = 0;
  const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  while (walk.nextNode()) {
    const e = walk.currentNode.parentElement;
    if (!walk.currentNode.data.trim()) continue;
    texts++;
    const [a, b] = [light(getComputedStyle(e).color), light(behind(e))].sort((x, y) => y - x);
    if ((a + 0.05) / (b + 0.05) < 4.5) weak.push(e.className + ': ' + walk.currentNode.data.slice(0, 30));
  }
  const seen = [...document.querySelectorAll('li')].filter(l => l.checkVisibility({ contentVisibilityAuto: true })).length;
  const next = document.querySelector('section[aria-label=next]');
  return JSON.stringify({ loaded: performance.getEntriesByType('resource').length, active: document.scripts.length + document.images.length,
    weak, texts, sideways: document.documentElement.scrollWidth > innerWidth, seen, title: document.title,
    scrolls: next ? next.scrollHeight > next.clientHeight : null, page: getComputedStyle(document.body).backgroundColor });
})()";

/// The pinned test browser of the machine, headless: no window, no network, no profile of a person.
#[test]
fn a_browser_shows_it_readable_in_light_and_dark_and_loads_nothing() {
    let Some(exe) = discover::find_for_tests() else {
        assert!(
            !discover::required_for_tests(),
            "the pinned test browser is not there"
        );
        paddock_testkit::not_measured!(
            "CHROMIUM_TEST_PATH names no pinned Chrome for Testing",
            "set it to the browser of the test cache"
        );
    };
    launch::warm_up(&exe).unwrap();
    paddock_proc::guardian::enable_in_test_binary("board::guardian_entry");
    let dir = paddock_testkit::tempdir();
    let mut many: Vec<Entry> = busy().open().to_vec();
    many.extend((100..=511).map(|id| entry(id, State::Next)));
    let (bad, names) = hostile();
    let files = [
        (
            "board.html",
            page(
                &Roadmap::new(many, busy().finished().to_vec()),
                &ann(),
                None,
            ),
        ),
        ("bad.html", page(&bad, &names, None)),
    ];
    for (name, html) in &files {
        std::fs::write(dir.path().join(name), html).unwrap();
    }
    let mut backgrounds = Vec::new();
    // Chrome's own setting: 0 is dark, 1 is light.
    for scheme in ["1", "0"] {
        let mut o = LaunchOptions::new(Profile::Throwaway(dir.path().to_path_buf()));
        o.window = Window::Headless;
        o.extra_args = discover::TEST_ISOLATION_FLAGS
            .iter()
            .map(|f| f.to_string())
            .collect();
        o.extra_args
            .push(format!("--blink-settings=preferredColorScheme={scheme}"));
        o.extra_args.push("--window-size=1600,900".into());
        let mut browser = Chromium::launch(&exe, &o).expect("the test browser starts");
        let tab = browser.new_page().unwrap();
        for (name, _) in &files {
            let url = address(&dir.path().join(name));
            tab.navigate(&url, paddock_testkit::HANG_GUARD).unwrap();
            let said = tab.evaluate(LOOK).unwrap();
            let look: serde_json::Value = serde_json::from_str(said.as_str().unwrap()).unwrap();
            assert_eq!(
                (&look["loaded"], &look["active"]),
                (&0.into(), &0.into()),
                "{look}"
            );
            assert_eq!(
                look["weak"],
                serde_json::json!([]),
                "scheme {scheme}: {look}"
            );
            assert_eq!(look["title"], "Roadmap board", "no text ran: {look}");
            assert_eq!(look["sideways"], false, "{look}");
            if *name == "board.html" {
                assert!(
                    look["texts"].as_u64().unwrap() > 100,
                    "it was looked at: {look}"
                );
                assert_eq!(
                    look["scrolls"], true,
                    "the long column scrolls by itself: {look}"
                );
                assert_eq!(look["seen"], 2 + 1 + 25 + 4 + 1 + 1 + 1, "{look}");
                backgrounds.push(look["page"].as_str().unwrap().to_string());
            }
        }
        // How it ends is the driver's own test; what does not end is ended when it is dropped.
        browser.close_gracefully(paddock_testkit::HANG_GUARD);
    }
    let red = |rgb: &str| -> u32 {
        let first = rgb.split(['(', ',']).nth(1).unwrap();
        first.trim().parse().unwrap()
    };
    assert!(
        red(&backgrounds[0]) > 200 && red(&backgrounds[1]) < 50,
        "light, then dark: {backgrounds:?}"
    );
}

/// The address of a file on this machine.
fn address(path: &std::path::Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    format!("file:///{}", path.trim_start_matches('/')).replace(' ', "%20")
}
