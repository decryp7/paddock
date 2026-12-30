## Style

- Comments only where intent isn't obvious. Rust uses `rustfmt.toml` (max_width 140). Never run `prettier --write` on TypeScript.
- UI: standalone components, signals, OnPush, CSS custom properties for theme tokens (dark and light), real buttons
  and labels, sentence-case copy, verb plus object on buttons.
- No icon fonts and no icon URLs fetched at run time.
- Status colours always come with words; keep colours readable (contrast).
