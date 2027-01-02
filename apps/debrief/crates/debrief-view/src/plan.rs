//! Which page of the window gets which room, and what gives way when there isn't enough (Debrief ADR 0056).
//! Each page says how much it wants and how much it needs. Nothing gets less than it needs: before that, the least important page becomes a tab
//! of another or goes to the edge.

use std::collections::BTreeSet;
use std::sync::Arc;

/// A width and a height, in points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Size {
    /// The width.
    pub wide: u32,
    /// The height.
    pub high: u32,
}

impl Size {
    /// A size.
    pub fn new(wide: u32, high: u32) -> Self {
        Self { wide, high }
    }
}

/// Where a page stands. The columns go from left to right in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Area {
    /// A tool at the left edge, such as the files.
    Left,
    /// A page in the middle.
    Document,
    /// A table below the pages in the middle.
    Analysis,
    /// A page that takes the whole height in a column of its own, such as Home.
    Tall,
    /// A tool at the right edge.
    Right,
    /// A tool at the lower edge. It takes no room until somebody opens it.
    Status,
}

/// An edge that a page can go to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// The left one.
    Left,
    /// The right one.
    Right,
    /// The lower one.
    Bottom,
}

/// A page that is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// Its name.
    pub id: Arc<str>,
    /// Where it stands.
    pub area: Area,
    /// It never gets less.
    pub least: Size,
    /// What it takes when there is room.
    pub wish: Size,
    /// The more, the later it gives way.
    pub rank: u32,
    /// The pages of one row say the same name. None: a row of its own.
    pub row: Option<Arc<str>>,
    /// The tabs of one group say the same name; the groups of a row stand side by side. None: a group of its own.
    pub group: Option<Arc<str>>,
    /// How lately somebody worked with it: 0 is the last one. None: not known.
    pub used: Option<u32>,
    /// How wide somebody made it. This stands before its wish.
    pub wide: Option<u32>,
    /// How high somebody made it.
    pub high: Option<u32>,
}

/// Pages that are tabs of one place, the most important one first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    /// The pages.
    pub pages: Vec<Arc<str>>,
    /// How wide it is.
    pub wide: u32,
    /// How wide it has to be.
    pub least: u32,
    /// Whether it takes what the others leave.
    pub rest: bool,
}

/// Groups side by side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The groups, the most important one at the left.
    pub groups: Vec<Group>,
    /// How high it is.
    pub high: u32,
    /// How high it has to be.
    pub least: u32,
    /// Whether it takes what the others leave.
    pub rest: bool,
}

/// What a column holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Holds {
    /// The tools at the left edge, as tabs.
    Left(Vec<Arc<str>>),
    /// The rows in the middle, from top to bottom.
    Middle(Vec<Row>),
    /// The pages that take the whole height, as tabs.
    Tall(Vec<Arc<str>>),
    /// The tools at the right edge, as tabs.
    Right(Vec<Arc<str>>),
}

/// A column of the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    /// What it holds.
    pub holds: Holds,
    /// How wide it is.
    pub wide: u32,
    /// How wide it has to be.
    pub least: u32,
    /// Whether it takes what the others leave.
    pub rest: bool,
}

impl Column {
    /// The pages that stand in it.
    pub fn pages(&self) -> Vec<Arc<str>> {
        match &self.holds {
            Holds::Left(pages) | Holds::Tall(pages) | Holds::Right(pages) => pages.clone(),
            Holds::Middle(rows) => rows
                .iter()
                .flat_map(|row| &row.groups)
                .flat_map(|group| group.pages.clone())
                .collect(),
        }
    }
}

/// Where every page goes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Plan {
    /// The columns, from left to right.
    pub columns: Vec<Column>,
    /// The pages without room of their own, and the page that each is a tab of.
    pub tabs: Vec<(Arc<str>, Arc<str>)>,
    /// The tools that went to an edge.
    pub away: Vec<(Arc<str>, Edge)>,
    /// The pages that got less than they wish.
    pub tight: Vec<Arc<str>>,
    /// The window is too small even for the most important page. Nothing more can be done.
    pub too_small: bool,
}

impl Plan {
    /// Whether a page has no room of its own.
    fn gone(&self, id: &str) -> bool {
        self.tabs.iter().any(|(tab, _)| **tab == *id) || self.away.iter().any(|(tool, _)| **tool == *id)
    }
}

/// How much more important a tool is that somebody works with right now, and how much of that each later one takes away.
const USED: (u32, u32) = (24, 8);
/// Such a tool stays below the pages in the middle.
const USED_MOST: u32 = 89;
/// So many hundredths of the window's width a column of the whole height takes, or a page beside another one, unless somebody made it wider.
const WIDE: u32 = 40;
/// So many hundredths of the height a row with two groups takes, and any other row.
const HIGH: (u32, u32) = (40, 45);
/// How high a row is at most when a table stands below it.
const ABOVE_TABLE: u32 = 210;

/// Hundredths of a length.
fn part(of: u32, hundredths: u32) -> u32 {
    (of.saturating_mul(hundredths) + 50) / 100
}

/// Something that wants room along one direction.
#[derive(Debug, Clone, Copy)]
struct Want {
    least: u32,
    wish: u32,
    rank: u32,
}

/// Who got how much.
#[derive(Debug, Default, PartialEq)]
struct Fit {
    /// None: it had to go.
    got: Vec<Option<u32>>,
    /// Which ones had to go, the first one first.
    gone: Vec<usize>,
    /// Who got less than they wish.
    tight: Vec<usize>,
    /// The most important one takes what the others leave.
    rest: Option<usize>,
    /// Even that one has too little.
    too_small: bool,
}

/// Gives out room. The least important gives way first, down to what it needs; equal ones share that. When this isn't enough, the least important
/// has to go, of two equal ones the later.
fn fit(wants: &[Want], room: u32) -> Fit {
    let best = |a: &usize, b: &usize| wants[*a].rank.cmp(&wants[*b].rank).then(b.cmp(a));
    let Some(rest) = (0..wants.len()).max_by(best) else {
        return Fit::default();
    };
    let mut live: Vec<usize> = (0..wants.len()).collect();
    let mut gone = Vec::new();
    loop {
        let mut got = vec![None; wants.len()];
        for n in &live {
            got[*n] = Some(if *n == rest {
                wants[*n].least
            } else {
                wants[*n].wish.max(wants[*n].least)
            });
        }
        let sum = |got: &[Option<u32>]| got.iter().flatten().map(|n| u64::from(*n)).sum::<u64>();
        let mut over = sum(&got).saturating_sub(u64::from(room));
        let mut tight = Vec::new();
        let ranks: BTreeSet<u32> = live.iter().map(|n| wants[*n].rank).collect();
        for rank in ranks {
            let same: Vec<usize> = live.iter().copied().filter(|n| wants[*n].rank == rank).collect();
            let free = |got: &[Option<u32>], n: usize| u64::from(got[n].unwrap_or(0) - wants[n].least);
            // What is left to take is shared among those that are left: so nothing is lost by rounding.
            let (mut left, mut all) = (over, same.iter().map(|n| free(&got, *n)).sum::<u64>());
            left = left.min(all);
            over -= left;
            for n in same {
                let own = free(&got, n);
                let cut = if all == 0 {
                    0
                } else {
                    (left * own).div_ceil(all).min(own).min(left)
                };
                (left, all) = (left - cut, all - own);
                if cut > 0 {
                    got[n] = got[n].map(|had| had - u32::try_from(cut).unwrap_or(had));
                    tight.push(n);
                }
            }
        }
        let spare = u64::from(room).saturating_sub(sum(&got));
        got[rest] = got[rest].map(|had| had + u32::try_from(spare).unwrap_or(0));
        let last = live.iter().copied().filter(|n| *n != rest).min_by(best);
        match last {
            Some(last) if over > 0 => {
                gone.push(last);
                live.retain(|n| *n != last);
            }
            _ => {
                return Fit {
                    got,
                    gone,
                    tight,
                    rest: Some(rest),
                    too_small: over > 0,
                }
            }
        }
    }
}

/// How wide a page wants to be, at most `most` unless somebody chose it.
fn wide(page: &Page, most: u32) -> u32 {
    page.wide.unwrap_or(page.wish.wide.min(most)).max(page.least.wide)
}

/// The same for its height.
fn high(page: &Page, most: u32) -> u32 {
    page.high.unwrap_or(page.wish.high.min(most)).max(page.least.high)
}

/// The greatest of some numbers.
fn most(numbers: impl Iterator<Item = u32>) -> u32 {
    numbers.max().unwrap_or(0)
}

/// Puts together what says the same name, in the order of the first one each.
fn together<'a>(pages: &[&'a Page], name: fn(&Page) -> &Arc<str>) -> Vec<Vec<&'a Page>> {
    let mut all: Vec<Vec<&Page>> = Vec::new();
    for page in pages {
        match all.iter_mut().find(|some| name(some[0]) == name(page)) {
            Some(some) => some.push(page),
            None => all.push(vec![page]),
        }
    }
    all
}

fn rows<'a>(pages: &[&'a Page]) -> Vec<Vec<&'a Page>> {
    together(pages, |page| page.row.as_ref().unwrap_or(&page.id))
}

fn groups<'a>(pages: &[&'a Page]) -> Vec<Vec<&'a Page>> {
    together(pages, |page| page.group.as_ref().unwrap_or(&page.id))
}

/// How wide the middle has to be to show so many groups of every row side by side: for the most groups first, for two last.
fn side_by_side(middle: &[&Page]) -> Vec<u32> {
    let rows: Vec<Vec<u32>> = rows(middle)
        .iter()
        .map(|row| {
            groups(row)
                .iter()
                .map(|group| most(group.iter().map(|page| page.least.wide)))
                .collect()
        })
        .collect();
    let longest = rows.iter().map(Vec::len).max().unwrap_or(0);
    let wide = |n: usize| most(rows.iter().map(|row| row.iter().take(n).sum()));
    (2..=longest).rev().map(wide).collect()
}

fn names(pages: &[&Page]) -> Vec<Arc<str>> {
    pages.iter().map(|page| page.id.clone()).collect()
}

/// Notes what has to go or is tight, and gives the names of it all to the plan.
fn note(plan: &mut Plan, parts: &[Vec<&Page>], fit: &Fit) {
    if let Some(with) = fit.rest.and_then(|rest| parts[rest].first()) {
        let gone = fit.gone.iter().flat_map(|n| &parts[*n]);
        plan.tabs.extend(gone.map(|page| (page.id.clone(), with.id.clone())));
    }
    plan.tight.extend(fit.tight.iter().flat_map(|n| names(&parts[*n])));
    plan.too_small |= fit.too_small;
}

/// The rows of the middle, in this room.
fn middle(plan: &mut Plan, pages: &[&Page], room: Size, window: Size) -> Vec<Row> {
    let all = rows(pages);
    let table = pages.iter().any(|page| page.area == Area::Analysis);
    let wants: Vec<Want> = all
        .iter()
        .map(|row| {
            let share = if groups(row).len() > 1 { HIGH.0 } else { HIGH.1 };
            let wish = most(row.iter().map(|page| high(page, part(window.high, share))));
            let low = table && row.iter().all(|page| page.area != Area::Analysis);
            Want {
                least: most(row.iter().map(|page| page.least.high)),
                wish: if low { wish.min(ABOVE_TABLE) } else { wish },
                rank: most(row.iter().map(|page| page.rank)),
            }
        })
        .collect();
    let fitted = fit(&wants, room.high);
    note(plan, &all, &fitted);
    let mut out = Vec::new();
    for (n, row) in all.iter().enumerate() {
        let Some(high) = fitted.got[n] else { continue };
        let side = groups(row);
        let widths: Vec<Want> = side
            .iter()
            .map(|group| Want {
                least: most(group.iter().map(|page| page.least.wide)),
                wish: most(group.iter().map(|page| wide(page, part(window.wide, WIDE)))),
                rank: most(group.iter().map(|page| page.rank)),
            })
            .collect();
        let cells = fit(&widths, room.wide);
        note(plan, &side, &cells);
        let placed = side.iter().enumerate().filter_map(|(g, group)| {
            Some(Group {
                pages: names(group),
                wide: cells.got[g]?,
                least: widths[g].least,
                rest: cells.rest == Some(g),
            })
        });
        out.push(Row {
            groups: placed.collect(),
            high,
            least: wants[n].least,
            rest: fitted.rest == Some(n),
        });
    }
    out
}

/// Where every open page goes in a window of this size. The order in which the pages are given doesn't matter.
pub fn plan(window: Size, open: &[Page]) -> Plan {
    let mut pages = open.to_vec();
    for page in &mut pages {
        if let (Some(used), Area::Left | Area::Right) = (page.used, page.area) {
            let more = USED.0.saturating_sub(used.saturating_mul(USED.1));
            page.rank = page.rank.max((page.rank + more).min(USED_MOST));
        }
    }
    pages.sort_by(|a, b| b.rank.cmp(&a.rank).then_with(|| a.id.cmp(&b.id)));
    let of = |areas: &[Area]| pages.iter().filter(|page| areas.contains(&page.area)).collect::<Vec<_>>();
    let areas: [&[Area]; 4] = [&[Area::Left], &[Area::Document, Area::Analysis], &[Area::Tall], &[Area::Right]];
    let columns: Vec<Vec<&Page>> = areas.iter().map(|some| of(some)).filter(|some| !some.is_empty()).collect();
    let is_middle = |pages: &[&Page]| matches!(pages[0].area, Area::Document | Area::Analysis);
    let wants: Vec<Want> = columns
        .iter()
        .map(|pages| {
            let share = if pages[0].area == Area::Tall {
                part(window.wide, WIDE)
            } else {
                u32::MAX
            };
            Want {
                least: most(pages.iter().map(|page| page.least.wide)),
                wish: most(pages.iter().map(|page| wide(page, share))),
                rank: most(pages.iter().map(|page| page.rank)),
            }
        })
        .collect();
    let mut fitted = fit(&wants, window.wide);
    // A column of the whole height gives way, down to what it needs, before a page in the middle becomes a tab. But no column goes for that.
    if let Some(n) = columns.iter().position(|pages| is_middle(pages)) {
        for least in side_by_side(&columns[n]) {
            let mut wider = wants.clone();
            wider[n].least = least;
            let other = fit(&wider, window.wide);
            if !other.too_small && other.gone.len() == fitted.gone.len() {
                fitted = other;
                break;
            }
        }
    }
    let mut out = Plan {
        away: of(&[Area::Status]).iter().map(|page| (page.id.clone(), Edge::Bottom)).collect(),
        ..Plan::default()
    };
    // Tools without room go to their edge, pages become tabs.
    let edge = |n: usize| match columns[n][0].area {
        Area::Left => Some(Edge::Left),
        Area::Right => Some(Edge::Right),
        _ => None,
    };
    let (tools, pages_gone): (Vec<usize>, Vec<usize>) = fitted.gone.iter().partition(|n| edge(**n).is_some());
    for n in tools {
        out.away.extend(
            edge(n)
                .into_iter()
                .flat_map(|edge| names(&columns[n]).into_iter().map(move |id| (id, edge))),
        );
    }
    fitted.gone = pages_gone;
    note(&mut out, &columns, &fitted);
    for (n, pages) in columns.iter().enumerate() {
        let Some(wide) = fitted.got[n] else { continue };
        let holds = match pages[0].area {
            Area::Left => Holds::Left(names(pages)),
            Area::Tall => Holds::Tall(names(pages)),
            Area::Right => Holds::Right(names(pages)),
            _ => Holds::Middle(middle(&mut out, pages, Size::new(wide, window.high), window)),
        };
        out.columns.push(Column {
            holds,
            wide,
            least: wants[n].least,
            rest: fitted.rest == Some(n),
        });
    }
    out.away.sort_by(|a, b| a.0.cmp(&b.0));
    out.tight.sort();
    out
}

/// What is wrong with a plan, in words for the log. Nothing, when it is sound: nothing has less than it needs, nothing lies over something else, no
/// page stands twice and none is missing.
pub fn check(plan: &Plan, window: Size, open: &[Page]) -> Vec<String> {
    let mut wrong = Vec::new();
    let mut fits = |what: &str, parts: Vec<(u32, u32)>, room: u32| {
        let all: u32 = parts.iter().map(|(got, _)| got).sum();
        if parts.iter().any(|(got, least)| got < least) {
            wrong.push(format!("{what} got less than it needs: {parts:?}"));
        }
        if all > room {
            wrong.push(format!("{what} take {all} points, and there are {room}"));
        }
    };
    if !plan.too_small {
        fits("the columns", plan.columns.iter().map(|c| (c.wide, c.least)).collect(), window.wide);
        for column in &plan.columns {
            if let Holds::Middle(rows) = &column.holds {
                fits("the rows", rows.iter().map(|row| (row.high, row.least)).collect(), window.high);
                for row in rows {
                    fits(
                        "the groups of a row",
                        row.groups.iter().map(|g| (g.wide, g.least)).collect(),
                        column.wide,
                    );
                }
            }
        }
    }
    let placed: Vec<Arc<str>> = plan.columns.iter().flat_map(Column::pages).collect();
    for page in open {
        let times = placed.iter().filter(|id| **id == page.id).count()
            + plan.tabs.iter().filter(|(id, _)| *id == page.id).count()
            + plan.away.iter().filter(|(id, _)| *id == page.id).count();
        if times != 1 {
            wrong.push(format!("{} stands at {times} places", page.id));
        }
    }
    for (id, with) in &plan.tabs {
        if !placed.contains(with) {
            wrong.push(format!("{id} is a tab of {with}, which has no place itself"));
        }
    }
    wrong
}

/// Which of the pages that gave way can come back. Each needs `spare` more room than it had when it went, so a window that trembles at the limit
/// doesn't throw a page out and in.
pub fn restorable(window: Size, open: &[Page], gone: &[Arc<str>], spare: Size) -> Vec<Arc<str>> {
    let less = Size::new(window.wide.saturating_sub(spare.wide), window.high.saturating_sub(spare.high));
    let tight = plan(less, open);
    let back = |id: &&Arc<str>| open.iter().any(|page| page.id == **id) && !tight.gone(id);
    gone.iter().filter(back).cloned().collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;

    /// Debrief's own pages with the numbers of ADR 0056. `events@1` was used before the last one; `ai:500x0` was made 500 wide by hand.
    fn page(word: &str) -> Page {
        let (word, made) = word.split_once(':').unwrap_or((word, "0x0"));
        let (id, used) = word.split_once('@').unwrap_or((word, ""));
        let number = |text: &str| text.parse::<u32>().ok().filter(|n| *n > 0);
        let (made_wide, made_high) = made.split_once('x').unwrap();
        let (area, least, wish, rank, row) = match id {
            "timeline" => (Area::Document, (560, 120), (560, 300), 90, None),
            "events" => (Area::Document, (560, 240), (560, 400), 100, None),
            "metrics" => (Area::Document, (420, 240), (640, 400), 55, Some("timeline")),
            "markers" => (Area::Analysis, (560, 180), (560, 280), 50, Some("analysis")),
            "home" => (Area::Tall, (420, 300), (700, 600), 60, None),
            "ai" => (Area::Right, (320, 240), (372, 400), 70, None),
            "notes" => (Area::Right, (320, 240), (372, 400), 50, None),
            "extra" => (Area::Right, (320, 240), (372, 400), 1, None),
            "explorer" => (Area::Left, (240, 240), (300, 400), 80, None),
            "jobs" => (Area::Status, (320, 180), (480, 360), 20, None),
            other => panic!("no page {other}"),
        };
        Page {
            id: id.into(),
            area,
            least: Size::new(least.0, least.1),
            wish: Size::new(wish.0, wish.1),
            rank,
            row: row.map(Arc::from),
            group: None,
            used: used.parse().ok(),
            wide: number(made_wide),
            high: number(made_high),
        }
    }

    fn pages(words: &str) -> Vec<Page> {
        words.split_whitespace().map(page).collect()
    }

    /// A plan in words: each column with its width, the rows of the middle with their heights, then the tabs and what went to an edge.
    fn told(plan: &Plan) -> String {
        let row = |row: &Row| {
            let groups: Vec<String> = row.groups.iter().map(|g| format!("{} {}", g.pages.join("+"), g.wide)).collect();
            format!("{} high {}", groups.join(" | "), row.high)
        };
        let column = |column: &Column| match &column.holds {
            Holds::Middle(rows) => format!("({})", rows.iter().map(row).collect::<Vec<_>>().join(", ")),
            _ => format!("{} {}", column.pages().join("+"), column.wide),
        };
        let mut out: Vec<String> = plan.columns.iter().map(column).collect();
        out.extend(plan.tabs.iter().map(|(id, with)| format!("{id}>{with}")));
        out.extend(plan.away.iter().map(|(id, edge)| format!("{id} at {edge:?}")));
        out.extend(plan.too_small.then(|| "too small".to_owned()));
        out.join("; ")
    }

    #[test]
    fn every_page_gets_its_room_or_gives_way() {
        let cases = [
            (
                "only the middle",
                (1440, 900),
                "timeline events",
                "(events 1440 high 600, timeline 1440 high 300)",
            ),
            (
                "the assistant beside it",
                (1440, 900),
                "timeline events ai",
                "(events 1068 high 600, timeline 1068 high 300); ai 372",
            ),
            (
                "Home gets what the events leave",
                (1440, 900),
                "timeline events ai home markers",
                "(events 560 high 410, timeline 560 high 210, markers 560 high 280); home 508; ai 372",
            ),
            (
                "in a wide window it gets all it wishes",
                (1920, 1080),
                "timeline events ai home markers",
                "(events 848 high 590, timeline 848 high 210, markers 848 high 280); home 700; ai 372",
            ),
            (
                "in a narrow one it becomes a tab",
                (1100, 800),
                "timeline events ai home",
                "(events 728 high 500, timeline 728 high 300); ai 372; home>events",
            ),
            (
                "and then the tools go to the edge",
                (800, 700),
                "timeline events ai home notes",
                "(events 800 high 400, timeline 800 high 300); home>events; ai at Right; notes at Right",
            ),
            (
                "the jobs take no room",
                (1440, 900),
                "timeline events jobs",
                "(events 1440 high 600, timeline 1440 high 300); jobs at Bottom",
            ),
            (
                "the lowest row becomes a tab before one gets less than it needs",
                (1440, 420),
                "timeline events markers",
                "(events 1440 high 240, timeline 1440 high 180); markers>events",
            ),
            (
                "Home gives way before the assistant",
                (1500, 900),
                "timeline events ai home",
                "(events 560 high 600, timeline 560 high 300); home 568; ai 372",
            ),
            (
                "what somebody made narrow stays as wide as it has to be",
                (1920, 1080),
                "timeline events ai:100x0",
                "(events 1600 high 780, timeline 1600 high 300); ai 320",
            ),
            (
                "what somebody made wide stays wide",
                (1920, 1080),
                "timeline events ai:500x0",
                "(events 1420 high 780, timeline 1420 high 300); ai 500",
            ),
            (
                "too small for the events alone",
                (400, 700),
                "timeline events ai",
                "(events 560 high 400, timeline 560 high 300); ai at Right; too small",
            ),
            ("nothing in the middle", (500, 700), "home ai", "ai 500; home>ai"),
            ("nothing at all", (1000, 700), "", ""),
            (
                "the files at the left",
                (1600, 900),
                "explorer timeline events ai",
                "explorer 300; (events 928 high 600, timeline 928 high 300); ai 372",
            ),
            (
                "the assistant gives way before the files",
                (1200, 900),
                "explorer timeline events ai",
                "explorer 300; (events 560 high 600, timeline 560 high 300); ai 340",
            ),
            (
                "both go before the events get less than they need",
                (700, 900),
                "explorer timeline events ai",
                "(events 700 high 600, timeline 700 high 300); ai at Right; explorer at Left",
            ),
            (
                "two pages side by side",
                (1300, 900),
                "timeline events metrics",
                "(events 1300 high 540, timeline 780 | metrics 520 high 360)",
            ),
            (
                "without room for both the second is a tab of the first",
                (900, 900),
                "timeline events metrics",
                "(events 900 high 540, timeline 900 high 360); metrics>timeline",
            ),
            (
                "Home takes two fifths of the width",
                (1092, 789),
                "timeline events home",
                "(events 655 high 489, timeline 655 high 300); home 437",
            ),
            (
                "Home gives way before a page beside the timeline does",
                (1572, 900),
                "timeline events home metrics",
                "(events 980 high 540, timeline 560 | metrics 420 high 360); home 592",
            ),
            (
                "but it doesn't go for that",
                (1092, 789),
                "timeline events home metrics",
                "(events 655 high 473, timeline 655 high 316); home 437; metrics>timeline",
            ),
            (
                "a page beside the timeline takes two fifths of the height",
                (1800, 789),
                "timeline events metrics",
                "(events 1800 high 473, timeline 1160 | metrics 640 high 316)",
            ),
            (
                "a table below makes the timeline lower",
                (1440, 789),
                "timeline events markers",
                "(events 1440 high 299, timeline 1440 high 210, markers 1440 high 280)",
            ),
            (
                "the notes nobody uses go",
                (1092, 789),
                "timeline events home notes",
                "(events 655 high 489, timeline 655 high 300); home 437; notes at Right",
            ),
            (
                "the notes somebody uses stay, and Home goes",
                (1092, 789),
                "timeline events home notes@0",
                "(events 720 high 489, timeline 720 high 300); notes 372; home>events",
            ),
            (
                "a tool is never more important than the middle",
                (700, 789),
                "timeline events ai@0",
                "(events 700 high 489, timeline 700 high 300); ai at Right",
            ),
            (
                "in a low window the events keep more than half",
                (704, 585),
                "timeline events",
                "(events 704 high 322, timeline 704 high 263)",
            ),
        ];
        for (name, (wide, high), open, want) in cases {
            let (window, open) = (Size::new(wide, high), pages(open));
            let got = plan(window, &open);
            assert_eq!(told(&got), want, "{name}");
            assert_eq!(check(&got, window, &open), Vec::<String>::new(), "{name}");
        }
    }

    #[test]
    fn the_plan_says_who_got_less_than_they_wish() {
        let tight = |wide, open| plan(Size::new(wide, 900), &pages(open)).tight.join(" ");
        assert_eq!(tight(1500, "timeline events ai home"), "home");
        assert_eq!(tight(1440, "timeline events ai"), "");
        // Home had to go, so the assistant has all it wishes again.
        assert_eq!(tight(1100, "timeline events ai home"), "");
    }

    #[test]
    fn a_page_comes_back_when_there_is_room_to_spare() {
        let open = pages("timeline events ai home");
        let spare = Size::new(64, 48);
        let back = |wide| restorable(Size::new(wide, 900), &open, &["home".into(), "closed".into()], spare).join(" ");
        // Home goes below 1,300 points.
        assert_eq!(plan(Size::new(1299, 900), &open).tabs.len(), 1);
        assert_eq!(plan(Size::new(1300, 900), &open).tabs.len(), 0);
        for (wide, want) in [(1100, ""), (1300, ""), (1363, ""), (1364, "home"), (2000, "home")] {
            assert_eq!(back(wide), want, "{wide}");
        }
        // Once it is back, a window that gets 64 points narrower keeps it.
        assert!((1300..=1364).all(|wide| plan(Size::new(wide, 900), &open).tabs.is_empty()));
    }

    #[test]
    fn equal_ones_give_way_in_proportion() {
        let want = |least, wish, rank| Want { least, wish, rank };
        let got = fit(&[want(100, 300, 1), want(100, 500, 1), want(100, 200, 9)], 800);
        assert_eq!(got.got, [Some(266), Some(434), Some(100)]);
        // Of two equal ones without room the later goes.
        let gone = |room| fit(&[want(100, 100, 1), want(100, 100, 1), want(100, 100, 9)], room).gone;
        assert_eq!((gone(300), gone(299), gone(199)), (vec![], vec![1], vec![1, 0]));
    }

    /// Windows and pages by chance, always the same ones.
    struct Chance(u64);

    impl Chance {
        fn below(&mut self, n: u32) -> u32 {
            self.0 = self.0 * 16_807 % 2_147_483_647;
            (self.0 % u64::from(n)) as u32
        }

        fn window(&mut self) -> (Size, Vec<Page>) {
            let mut open = pages("timeline events metrics markers home ai notes explorer jobs");
            open.retain(|_| self.below(10) < 6);
            if self.below(2) == 0 {
                for page in &mut open {
                    page.wide = Some(100 + self.below(900));
                    page.high = Some(100 + self.below(600));
                }
            }
            if self.below(2) == 0 {
                for page in &mut open {
                    page.used = Some(self.below(5));
                }
            }
            (Size::new(700 + self.below(1_900), 500 + self.below(940)), open)
        }
    }

    #[test]
    fn no_window_and_no_choice_breaks_the_rules() {
        let mut chance = Chance(11);
        for round in 0..2_000 {
            let (window, open) = chance.window();
            let got = plan(window, &open);
            assert_eq!(check(&got, window, &open), Vec::<String>::new(), "round {round}");
            assert!(!got.too_small, "round {round}: 700 points are enough for every page alone");
            // The window is full: nothing stands empty.
            if !got.columns.is_empty() {
                assert_eq!(got.columns.iter().map(|c| c.wide).sum::<u32>(), window.wide, "round {round}");
            }
            let turned: Vec<Page> = open.iter().rev().cloned().collect();
            assert_eq!(plan(window, &turned), got, "round {round}: the order doesn't matter");
        }
    }

    #[test]
    fn the_less_important_gives_way_first() {
        let mut chance = Chance(23);
        for round in 0..2_000 {
            let (window, mut open) = chance.window();
            open.iter_mut().for_each(|page| page.used = None);
            let rank = |id: &Arc<str>| open.iter().find(|page| page.id == *id).map_or(0, |page| page.rank);
            let got = plan(window, &open);
            for (id, with) in &got.tabs {
                assert!(rank(id) <= rank(with), "round {round}: {id} is a tab of {with}");
            }
            for (id, _) in got.away.iter().filter(|(_, edge)| *edge == Edge::Right) {
                let rights = got.columns.iter().filter(|c| matches!(c.holds, Holds::Right(_)));
                assert!(
                    rights.flat_map(Column::pages).all(|other| rank(&other) >= rank(id)),
                    "round {round}: {id}"
                );
            }
        }
    }

    #[test]
    fn a_page_without_importance_takes_nothing_from_the_others() {
        let mut chance = Chance(42);
        let mut compared = 0;
        for round in 0..2_000 {
            let (window, mut open) = chance.window();
            open.retain(|page| page.area != Area::Right);
            let before = plan(window, &open);
            open.push(page("extra"));
            let after = plan(window, &open);
            // It goes before another column has to go. Only a page beside another one becomes a tab for it, because no column goes for two pages
            // side by side.
            let columns = |plan: &Plan| plan.tabs.iter().filter(|(id, _)| **id != *"metrics").cloned().collect::<Vec<_>>();
            assert_eq!(columns(&before), columns(&after), "round {round}");
            compared += usize::from(after.away.iter().any(|(id, _)| **id == *"extra"));
        }
        assert!(compared > 100, "it went only {compared} times");
    }
}
