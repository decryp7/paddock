# Paddock's GPUI kit

Everything that Paddock's programs share on screen. Design: roadmap 1928.

| Folder | Holds |
|---|---|
| `paddock-kit` | GPUI and GPUI Kit under one name, the look (`theme`, from `src/tokens.toml`), the bundled fonts, texts (`text`), numbers and dates by region (`number`), tables (`table`), an editor for texts in a language (`editor`), page objects and pictures for tests (`test_support`) |
| `paddock-desktop` | windows (`windows`), displays (`screens`), panels that dock (`dock`), work beside the windows (`beside`) and what is read now and then (`state`) |
| `sample` | "Paddock Sample", the program that shows every part |

- **Only `paddock-kit` names GPUI and GPUI Kit.** A program lists `paddock-kit` in its `Cargo.toml` and writes
  `extern crate paddock_kit as gpui;` at the top of its `lib.rs`, `main.rs` and each test program. GPUI's macros write `::gpui::...` and find
  only a crate of that name. In a test module with `#[gpui::test]` import GPUI's names one by one: `use gpui::*;` brings GPUI's own `test`
  too, and the compiler then says "recursion limit reached".
- **Only `paddock_desktop::windows` opens a window.** `clippy.toml` refuses the other ways.
- **No program is named here.** A program brings its own accent colour (`theme::Accent`).
- **Tests open no window on the screen.** They run in memory: `cargo nextest run --all-features`. `clippy.toml` refuses every call that starts
  the real platform; only the `main` of a program may.
- **Work on another thread** reaches a window only through `paddock_desktop::beside::beside`. What waits for a person, such as a dialog of the system, stands in
  `asks_person`. Something that is read now and then is a `state::Reading`: it draws that it waits, why there is nothing, and from when an old value is.
- **A test of a window** uses `gpui::test_support`: a `Page` clicks and looks, and `news::Gate` holds what other threads bring until the test waits for it or acts.
  Call `news::rests` before you say that something doesn't happen; `news::later` moves the clock (rule NEW-window-tests).
- **Pictures** are drawn off the screen, on macOS and Linux, and compared with those in `sample/tests/pictures/<system>`. After a wanted change
  run the tests with `UPDATE_PICTURES=1` and look at the new ones. A test names the page that it means (`Meant::Page`): the window says itself which
  one it shows.
- **Dependencies:** `Cargo.lock` takes each version from the GPUI trial or from a lock file on main, where one of them has it.
