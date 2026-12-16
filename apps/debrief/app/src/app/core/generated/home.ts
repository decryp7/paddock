// Generated from the Rust wire types by `cargo test -p debrief-app --lib generated_types` (ts-rs; ADR 0016).
// Do not edit: change the Rust type and run the test with DEBRIEF_WRITE_TYPES=1.

export type HomeMarkerRole = "fatal" | "error" | "exception" | "warning" | "other" | "stop" | "start";

/** Severity of each role, 0 to 6: higher is more severe. */
export const HOME_MARKER_SEVERITY: Record<HomeMarkerRole, number> = {
  fatal: 6,
  error: 5,
  exception: 4,
  warning: 3,
  other: 2,
  stop: 1,
  start: 0,
};

/** The role of each built-in marker kind. */
export const HOME_MARKER_BUILT_IN: Record<string, HomeMarkerRole> = {
  fatal: "fatal",
  error: "error",
  exception: "exception",
  warning: "warning",
  stop: "stop",
  start: "start",
};
