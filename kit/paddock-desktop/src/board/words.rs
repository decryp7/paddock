//! What the board says about a gesture.

use gpui::SharedString;
use gpui::text::t;
use paddock_widgets::{Block, Dir, GridGesture, Moves, Outcome, PlacementId, Rect, WidgetError};

/// What a key or an entry of a widget's menu does with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    Nudge(Dir),
    Grow(Dir),
    First,
    Last,
}

/// All of them, in the order of the menu.
pub const MOVES: [Move; 10] = [
    Move::Nudge(Dir::Left),
    Move::Nudge(Dir::Right),
    Move::Nudge(Dir::Up),
    Move::Nudge(Dir::Down),
    Move::First,
    Move::Last,
    Move::Grow(Dir::Right),
    Move::Grow(Dir::Left),
    Move::Grow(Dir::Down),
    Move::Grow(Dir::Up),
];

impl Move {
    /// The one of this key.
    pub fn of_key(key: &str, shift: bool) -> Option<Self> {
        let dir = match key {
            "left" => Dir::Left,
            "right" => Dir::Right,
            "up" => Dir::Up,
            "down" => Dir::Down,
            "home" if !shift => return Some(Self::First),
            "end" if !shift => return Some(Self::Last),
            _ => return None,
        };
        Some(if shift { Self::Grow(dir) } else { Self::Nudge(dir) })
    }

    /// Its entry in the menu.
    pub fn label(self) -> SharedString {
        match self {
            Self::Nudge(Dir::Left) => t("board-move-left"),
            Self::Nudge(Dir::Right) => t("board-move-right"),
            Self::Nudge(Dir::Up) => t("board-move-up"),
            Self::Nudge(Dir::Down) => t("board-move-down"),
            Self::First => t("board-move-first"),
            Self::Last => t("board-move-last"),
            Self::Grow(Dir::Right) => t("board-wider"),
            Self::Grow(Dir::Left) => t("board-narrower"),
            Self::Grow(Dir::Down) => t("board-taller"),
            Self::Grow(Dir::Up) => t("board-shorter"),
        }
    }

    /// Whether it would change anything.
    pub fn works(self, m: &Moves) -> bool {
        match self {
            Self::Nudge(Dir::Left) => m.left,
            Self::Nudge(Dir::Right) => m.right,
            Self::Nudge(Dir::Up) => m.up,
            Self::Nudge(Dir::Down) => m.down,
            Self::First => m.first,
            Self::Last => m.last,
            Self::Grow(Dir::Right) => m.wider,
            Self::Grow(Dir::Left) => m.narrower,
            Self::Grow(Dir::Down) => m.taller,
            Self::Grow(Dir::Up) => m.shorter,
        }
    }

    pub fn gesture(self, id: PlacementId) -> GridGesture {
        match self {
            Self::Nudge(dir) => GridGesture::Nudge { id, dir },
            Self::Grow(dir) => GridGesture::Grow { id, dir },
            Self::First => GridGesture::ToFirst { id },
            Self::Last => GridGesture::ToLast { id },
        }
    }

    /// Why it changes nothing, with the crate's own reason.
    pub fn refused(self, error: &WidgetError, title: &str) -> SharedString {
        match self {
            Self::First => with(&t("board-already-first"), title),
            Self::Last => with(&t("board-already-last"), title),
            _ => refused(error, title),
        }
    }
}

/// A text with the name of a widget or a preset in it.
pub fn with(text: &str, name: &str) -> SharedString {
    text.replace("{name}", name).into()
}

fn blocked(title: &str, block: Block) -> SharedString {
    let text = match block {
        Block::Largest => t("board-largest"),
        Block::Smallest => t("board-smallest"),
        Block::Unchanged => t("board-unchanged"),
        Block::Edge(Dir::Left) => t("board-edge-left"),
        Block::Edge(Dir::Right) => t("board-edge-right"),
        Block::Edge(Dir::Up) => t("board-edge-up"),
        Block::Edge(Dir::Down) => t("board-edge-down"),
    };
    with(&text, title)
}

/// Why a change was refused or failed; `title` names the widget that it was about.
pub fn refused(error: &WidgetError, title: &str) -> SharedString {
    match error {
        WidgetError::Blocked(block) => blocked(title, *block),
        WidgetError::SizeNotAllowed { .. } => with(&t("board-size"), title),
        // It went meanwhile.
        WidgetError::UnknownPlacement(_) => t("board-gone"),
        other => other.to_string().into(),
    }
}

/// "6 by 4".
pub fn size(w: u8, h: u8) -> String {
    t("board-size-of").replace("{w}", &w.to_string()).replace("{h}", &h.to_string())
}

/// "6 by 4, position 5 of 15".
pub fn place(r: Rect, position: usize, of: usize) -> SharedString {
    t("board-place")
        .replace("{size}", &size(r.w, r.h))
        .replace("{position}", &position.to_string())
        .replace("{of}", &of.to_string())
        .into()
}

/// What a gesture did: "Memory moved, after CPU. Position 6 of 15." or "Memory is now 4 by 6." `name` gives the title of a widget, `before`
/// is what the widget had.
pub fn done(o: &Outcome, before: Option<Rect>, name: impl Fn(&PlacementId) -> SharedString) -> SharedString {
    let title = name(&o.id);
    if before.is_some_and(|b| (b.w, b.h) != (o.w, o.h)) {
        let now = with(&t("board-resized"), &title).replace("{size}", &size(o.w, o.h));
        return match o.limit {
            Some(limit) => format!("{now} {}", blocked(&title, limit)).into(),
            None => now.into(),
        };
    }
    let text = match (&o.after, &o.before) {
        (Some(other), _) => t("board-moved-after").replace("{other}", &name(other)),
        (None, Some(other)) => t("board-moved-before").replace("{other}", &name(other)),
        (None, None) => t("board-moved").to_string(),
    };
    text.replace("{name}", &title)
        .replace("{position}", &o.position.to_string())
        .replace("{of}", &o.of.to_string())
        .into()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;

    fn id(name: &str) -> PlacementId {
        PlacementId::new(name).unwrap()
    }

    #[test]
    fn a_key_stands_for_one_move() {
        assert_eq!(Move::of_key("left", false), Some(Move::Nudge(Dir::Left)));
        assert_eq!(Move::of_key("left", true), Some(Move::Grow(Dir::Left)));
        assert_eq!(Move::of_key("home", false), Some(Move::First));
        assert_eq!(Move::of_key("end", false), Some(Move::Last));
        assert_eq!(Move::of_key("end", true), None);
        assert_eq!(Move::of_key("a", false), None);
    }

    #[test]
    fn each_move_has_its_own_flag_gesture_and_words() {
        let flags: [fn(&mut Moves); 10] = [
            |m| m.left = true,
            |m| m.right = true,
            |m| m.up = true,
            |m| m.down = true,
            |m| m.first = true,
            |m| m.last = true,
            |m| m.wider = true,
            |m| m.narrower = true,
            |m| m.taller = true,
            |m| m.shorter = true,
        ];
        let mut labels = Vec::new();
        for (at, set) in flags.iter().enumerate() {
            let mut moves = Moves::default();
            set(&mut moves);
            let works: Vec<usize> = (0..MOVES.len()).filter(|n| MOVES[*n].works(&moves)).collect();
            assert_eq!(works, [at]);
            labels.push(MOVES[at].label());
        }
        labels.sort();
        labels.dedup();
        assert_eq!(labels.len(), MOVES.len());
        let grow = GridGesture::Grow { id: id("a"), dir: Dir::Up };
        assert_eq!(Move::Grow(Dir::Up).gesture(id("a")), grow);
        assert_eq!(Move::First.gesture(id("a")), GridGesture::ToFirst { id: id("a") });
    }

    #[test]
    fn a_refusal_names_the_widget_and_the_reason() {
        let (wider, same) = (Move::Grow(Dir::Right), Block::Unchanged);
        for (what, why, says) in [
            (
                Move::Nudge(Dir::Left),
                Block::Edge(Dir::Left),
                "Memory is already at the left edge.",
            ),
            (Move::Nudge(Dir::Down), Block::Edge(Dir::Down), "Memory is already at the bottom."),
            (Move::First, same, "Memory is already the first."),
            (Move::Last, same, "Memory is already the last."),
            (wider, Block::Largest, "Memory can't get any larger."),
            (wider, Block::Edge(Dir::Right), "Memory is already at the right edge."),
            (Move::Grow(Dir::Left), Block::Smallest, "Memory can't get any smaller."),
        ] {
            assert_eq!(what.refused(&WidgetError::Blocked(why), "Memory"), says);
        }
        for (error, says) in [
            (WidgetError::Blocked(Block::Unchanged), "Memory stays where it is."),
            (WidgetError::UnknownPlacement("memory".into()), "This widget isn't there any more."),
            (WidgetError::Invalid("No connection.".into()), "No connection."),
        ] {
            assert_eq!(refused(&error, "Memory"), says);
        }
    }

    #[test]
    fn a_gesture_says_what_it_did() {
        let outcome = |after: Option<&str>, before: Option<&str>, limit| Outcome {
            id: id("memory"),
            position: 2,
            of: 5,
            after: after.map(id),
            before: before.map(id),
            w: 6,
            h: 4,
            limit,
        };
        let same = Some(Rect { x: 0, y: 0, w: 6, h: 4 });
        let other = Some(Rect { x: 0, y: 0, w: 4, h: 4 });
        let name = |id: &PlacementId| SharedString::from(id.to_string());
        for (o, before, says) in [
            (
                outcome(Some("cpu"), Some("disk"), None),
                same,
                "memory moved, after cpu. Position 2 of 5.",
            ),
            (
                outcome(None, Some("disk"), None),
                same,
                "memory moved, before disk. Position 2 of 5.",
            ),
            (outcome(None, None, None), same, "memory moved. Position 2 of 5."),
            (outcome(None, None, None), other, "memory is now 6 by 4."),
            (
                outcome(None, None, Some(Block::Largest)),
                other,
                "memory is now 6 by 4. memory can't get any larger.",
            ),
        ] {
            assert_eq!(done(&o, before, name), says);
        }
    }
}
