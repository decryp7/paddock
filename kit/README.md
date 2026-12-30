# Paddock's GPUI kit

Everything that Paddock's programs share on screen. Design: roadmap 1928.

| Folder | Holds |
|---|---|
| `paddock-kit` | GPUI and GPUI Kit under one name, the look (`theme`, from `src/tokens.toml`), page objects for tests (`test_support`) |
| `paddock-desktop` | windows (`windows`) and displays (`screens`) |
| `sample` | "Paddock Sample", the program that shows every part |

- **Only `paddock-kit` names GPUI and GPUI Kit.** A program lists `paddock-kit` in its `Cargo.toml` and writes
  `extern crate paddock_kit as gpui;` at the top of its `lib.rs`, `main.rs` and each test program. GPUI's macros write `::gpui::...` and find
  only a crate of that name.
- **Only `paddock_desktop::windows` opens a window.** `clippy.toml` refuses the other ways.
- **No program is named here.** A program brings its own accent colour (`theme::Accent`).
- **Tests open no window on the screen.** They run in memory: `cargo nextest run --all-features`.
- **Dependencies:** `Cargo.lock` takes each version from the GPUI trial or from a lock file on main. After you add one, compare.
