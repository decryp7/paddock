//! `use gpui::*;` in a program: GPUI's macros still find what they need. That this compiles is the proof.

use gpui::*;

actions!(glob, [Save]);

#[derive(Clone, PartialEq, Action)]
#[action(namespace = glob, no_json)]
struct Open(u32);

#[derive(IntoElement)]
struct Line;

impl RenderOnce for Line {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
    }
}

#[core::prelude::v1::test]
fn macros_work_behind_a_glob_import() {
    assert_eq!((Save.name(), Open(1).name()), ("glob::Save", "glob::Open"));
    let _: AnyElement = Line.into_any_element();
}
