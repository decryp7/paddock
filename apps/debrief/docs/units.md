# Quantities: typed in transit, formatted in one place

A size, duration, rate, count, percentage or timestamp is **a number with a unit**, never a string, until the
moment a person reads it.

## The rule

1. **Rust sends typed values.** DTOs carry the raw number (`sizeBytes`, `elapsedMs`, `bytesPerSec`) and, where
   one field can mean different things, its unit as an enum. `JobProgress` has `unit: items | bytes`, so the Jobs
   pane knows whether `done / total` are files or bytes. Do not build "12.4 MB" in Rust for the UI to display.
2. **The window formats, in one place.** Numbers and words follow the active locale. Bytes are binary (1024) with the labels KB / MB / GB, as
   Windows shows them. Unknown or invalid input shows `—`. (The web window did it in `units.ts`, at commit `d4a3f7b985`; the GPUI version
   brings its own.)
3. **Precision stays reachable.** A humanized size or count that hides digits gets the exact value in a tooltip.
4. **Speed and time left come from samples**, not from a producer's guess: smooth bytes over time (about 3 s) and show
   nothing until there are 2 s of data.
5. **Text that must be composed in Rust** (AI summaries, exports, reports, log lines, errors that are only text)
   uses `debrief_plugin_api::units` (`bytes`, `exact_bytes`, `duration_ms`, `count`, `percent`), which follows the same
   rules in the source locale. `crates/debrief-plugin-api/units-cases.json` is the table the Rust side is tested
   against (`units.rs`); add a case when you change a rule.

## Enforcement

For Rust text: the tests over `units-cases.json`. For the window: nothing today. A test of the web window failed on every quantity in a page that
was not passed through a formatter; the GPUI version needs an answer of its own.

## Still composed as text in Rust (candidates to convert to typed values)

Messages that reach the UI as finished sentences and are not yet structured: job step messages
(`ctx.message(...)`), `Notice` bodies of AI update checks (now formatted by `units`, but still English text), and
engine findings in `crates/debrief-core/src/analysis` (anomaly, trend, alert messages). They use the shared Rust rules;
moving them to `{ key, args: [{ bytes | count | durationMs | percent | ts }] }` so the UI can localize and format is
the next step.
