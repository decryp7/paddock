# The app's services (app/src-tauri)

- `start.rs` starts and ends Debrief: `start`, `stops` (arms `lifecycle::arm_exit_watchdog`), `stopped` (runs the bounded `lifecycle::exit_teardown`). `app.rs` holds one named field per service; `desk.rs` is what Debrief asks of whoever shows its windows.
- Per-window state: `windows.rs` (`WindowState`, `CurrentWindow` extractor, `read`/`write` helpers that run store work in spawn_blocking). The window-level store RwLock goes away with ADR 0014.
- Paths: `paths.rs` `PathGrants`/`GrantedPath` — webview paths must be granted by Rust-side sources (dialogs via `pick_paths`, drag-drop, CLI, recent files, project); one validator module.
- Teardown: `lifecycle::teardown_step` bounds each step (3 s) and logs it; tray is skipped without a taskbar (session 0).
- Long work = Jobs (ADR 0012, `jobs/`): commands return a job id at once; notices through `notification_centre`.
- Activity logging: `activity/` (IPC classification tables; being replaced by a command table in R4).
- Debug-only test overrides: `dev_overrides.rs` (DEBRIEF_DATA_DIR relocates folders and gives the run its own app identifier; DEBRIEF_OPEN_PATHS).