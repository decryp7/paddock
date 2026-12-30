## Where logic lives

- **The Rust core is the single source of truth** for data and behaviour: parsing, rules, state machines, configuration,
  analysis and exports. Results are computed in Rust and returned through ports.
- **The window is the presentation layer**: layout, interaction state (selection, zoom, open panels, unsaved form edits),
  rendering and formatting of what the engine returns. It must not re-implement domain rules. If the window needs a
  computation (a preview, a validation, a count), add an engine operation for it. Small purely visual transforms are fine.
- **A stand-in for the engine** exists for tests of a window only. It mimics the contract with plausible data; it
  is never the reference for behaviour, and a feature is not "done" until it works against the real engine.
- **Wire types stay apart from the logic** that produces them.
- Validation that matters is done in Rust; the UI may validate early for convenience, but the engine re-validates.
