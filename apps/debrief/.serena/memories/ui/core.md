# Angular UI (app/src/app)

- Presentation only; domain rules belong in the engine (e.g. highlight rules, profile TOML edits, regex validity are moving to Rust).
- Backend access: `core/backend.ts` (`DebriefBackend` DI token; Tauri impl vs lazy mocks from `core/mock-registry`); feature backends similar (ai, jobs, browser, share, diagnostics, settings).
- Dock: `dock/` (dockview-based); panels are created via `angular-panel.ts` `PanelOutlet` attached to ApplicationRef; hidden panels are detached (their effects pause) — tests/specs must not assume hidden panels render (e.g. wait for the grid, not the timeline).
- Perf rules (docs/development.md "UI responsiveness"): FrameThrottle for pointer-driven signals, ConsumerGate for root stores, idle-debounced fetches, no per-row method calls in templates.
- Stores: `core/workspace.store.ts` is being split (R5) into query/data/timeline/prefs/theme; grid paging moving to a PagedRowsStore.
- Tests: the page has none since roadmap 1706; real-app wdio specs are in `app/e2e-tauri/`.