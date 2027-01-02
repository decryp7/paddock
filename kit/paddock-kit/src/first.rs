//! A list that was cut. It can only be had together with the number of all, so nobody takes the part for the whole.

use crate::field::sentence;
use crate::number::Region;
use crate::text::t;
use crate::theme::Theme;
use gpui::{App, Div, SharedString, Styled};

/// The first of many, and how many there are.
///
/// ```text
/// let rows = First::of(found, 200);
/// list.children(rows.shown()).children(rows.below(cx)) // "The first 200 of 5,000. Type on to see fewer."
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct First<T> {
    shown: Vec<T>,
    all: usize,
}

impl<T> First<T> {
    /// At most so many of these. Put them in order before: the last ones go.
    pub fn of(mut all: Vec<T>, most: usize) -> Self {
        let count = all.len();
        all.truncate(most);
        Self { shown: all, all: count }
    }

    /// The ones that are there.
    pub fn shown(&self) -> &[T] {
        &self.shown
    }

    /// How many there are, with those that were left out.
    pub fn all(&self) -> usize {
        self.all
    }

    /// What stands below a list that the person makes shorter by typing. `None`: nothing was left out.
    pub fn below(&self, cx: &App) -> Option<Div> {
        let look = Theme::get(cx);
        self.words(cx).map(|words| {
            sentence(words)
                .px(look.space.s3)
                .pt(look.space.s1)
                .text_size(look.text.label.size)
                .line_height(look.text.label.line)
                .text_color(look.colors.text_muted)
        })
    }

    fn words(&self, cx: &App) -> Option<SharedString> {
        let number = |n: usize| Region::get(cx).number(n as f64, 0);
        let (shown, all) = (self.shown.len(), self.all);
        (shown < all).then(|| {
            t("first-of-all")
                .replace("{shown}", &number(shown))
                .replace("{count}", &number(all))
                .into()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::First;

    #[test]
    fn a_cut_list_knows_how_many_there_are() {
        for (many, shown) in [(0, 0), (1, 1), (2, 2), (3, 2), (5_000, 2)] {
            let first = First::of((0..many).collect(), 2);
            assert_eq!((first.shown().len(), first.all()), (shown, many), "{many}");
        }
    }
}
