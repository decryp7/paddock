# Charts, round 9: independent review of be2b6616c

The independent reviewer's hand-back for `feat/charts` at be2b6616c (user decision 318, ER-23), kept as the record round 10
answered (`feat/charts-round-10`). Text as handed back below this line; the reviewer's scratch paths are shortened to `<reviewer scratch>` (no machine paths in the
repository, ER-62).

---

## Review of the shared chart change (decisions 318, 319, 320), integrated at be2b6616c

Tree I read: local branch `test/chart-mark-surfaces` at be2b6616c, compared with its base 92545a8a2, using `git show` and `git diff`. I did not use Serena: it reads the main checkout, not this commit. I made no checkout or build in any worktree. For the hand mutations I extracted three source paths with `git archive` into my scratchpad (<reviewer scratch>/tree). Pictures and zooms are under <reviewer scratch>/.

### What this change does
- **New checks.** `chart-checks.ts` replaces the pixel-guessing drawn check. It runs layout checks read from ECharts' own layout: bar count, MIN_BAR_PX, joins, top against value, equal sides, edges on whole device pixels. It also compares `toHaveScreenshot` goldens at device pixel ratio 1 and 2, light and dark.
- **Pictures.** It adds 208 goldens, all named `-darwin`.
- **Stack drawing.** `crispStacks` now also puts each stack's sides on whole device pixels. Short Cancelled segments draw as a hollow outline with a matching legend key (decision 320). The ECharts theme now carries look only.
- **Apps.** Dyno, Pitwall, Pitcrew, Debrief and Spotter adopt pd-chart and get chart specs.

Earlier findings:
- **Fixed:** P2-2 (Debrief Home ticks 0/1000/2000/3000 in the goldens), P2-3 (the gallery spec names and reads its two bar charts), P2-4 (PNG export at `max(2, dpr)` through `layOutAndCrisp`).
- **Partly fixed:** P1-2. The sides are snapped and a fixture covers it, but no live control exists (finding 4).
- **Back in another file:** P1-1. Pixel heuristics are gone from `chart-checks.ts` but reappear in a new file (finding 5).

### Correctness: pictures (P1)

**1. Status cues fall back to shade only in short segments, and Cancelled's legend key matches neither its tall bars nor anything but shade.** Pixels below are sampled from the goldens.
- **Wed and Thu, both ratios:** in `pitcrew--activity-light-dpr2-jobs-per-day-by-outcome`, the short Outcome-unknown cap on 21 Wed is solid #7a8391. That is exactly the Succeeded fill (#7a8391); dark is #6b7482 against #6b7482. A user reads Unknown jobs as Succeeded. Cause: `stackLayoutPatch` (stack.ts:270-284) draws a short edged segment solid in its edge colour, and Unknown's edge is `neutralBar`. 22 Thu's top cap, at both ratios, is solid #5a6270 against Succeeded #7a8391 (about 1.6:1), shade only.
- **Fri at ratio 2:** 16 Fri's Cancelled is solid #5a6270 with no dots. At ratio 1 the same segment is hollow, because at ratio 2 it sits just above `stackMinSegmentPx(2, 2)` = 5.5 px: not "short", yet too short for any dot inside its 2 px edge. That breaks the CHANGELOG claim "Cancelled is drawn with sparse dots … so grey shade is never its only cue" and the comment in outcome.ts:43-45.
- **Legend:** the Cancelled key (2 px border #5a6270) and the Outcome-unknown key (2 px border #7a8391) are the same hollow rounded square and differ only by shade. I measured about 1.6:1 light and 1.5:1 dark. The short Cancelled drawn in the bars has a 1 px outline, so the key matches neither the tall solid Cancelled nor the short one. Decision 320 asked for "a shape, not a shade".
- **Gallery and Insights:** the gallery's "Outcome per day" draws Failed solid on Mon, Thu and Sun and hatched on Wed and Fri. Every Pitcrew Insights sparkline (8 pictures) draws Failed solid red with no hatch. So the CHANGELOG line "Failed was told by colour alone there" is still true for short segments.
- **Why it matters:** it is misleading (Unknown read as Succeeded) and fails WCAG 1.4.1 (colour only).
- **Fix:**
  - A short status segment keeps a non-shade cue. For example, Unknown short becomes a hollow outline (as Cancelled does), or both get a distinct mark such as a tick or notch.
  - Set "short" from where the pattern fits (edge + one pattern period), not from `stackMinSegmentPx`.
  - Give Cancelled's key something besides shade, such as its dots or a dashed outline.
  - Add a token test that the edge colour of every short status segment differs from Succeeded's fill.
- **If we skip it:** Pitcrew's main chart misreports unknown outcomes as successes on every Retina screen, and the decision-320 promise stays false.

**2. Goldens promised that do not exist (spec comments and rule text).**
- `apps/dyno/app/e2e/chart-marks.spec.ts:8-9` says the history, counters, recorder and top-apps charts are "goldens only". There is no view for them; Dyno has only issues and boot, 8 pictures.
- `apps/pitwall/app/e2e/chart-marks.e2e.ts:9-10` says the same of the benchmark chart, which has no view.
- Debrief's timeline histogram (decision 319), monitor charts and field-stats charts have neither a golden nor a layout read. EXEMPTIONS 319 is declared (chart-checks.ts:77) but never emitted, so nothing lists the histogram as left out.
- Rule NEW-pixel-promise-from-pixels says "every chart has a screenshot golden".
- **Fix:** add views for those pages, or say plainly in the comment and in the rule that they are unchecked. Emit 319 where the histogram is skipped.
- **If we skip it:** a regression in Dyno's history or Pitwall's benchmark chart passes everything while the spec claims it is covered.

### Correctness: checks

**3. P1. The golden half never runs in any automated step, yet it reports as passed** (chart-checks.ts:450-457, 537-538).
- Goldens are skipped when `CI` is set or the platform is not darwin. The test then passes with only an annotation. No push gate, member gate or nightly runs Playwright on the Mac outside CI.
- **Failure scenario:** a change makes the gap border the fill colour, or changes a hatch or legend key. CI and every gate stay green. It is caught only if someone happens to run the spec by hand on the Mac.
- This breaks ER-33 (a skip must never count as a pass) and ER-41 (a check runs on every change that could bring in its class).
- **Common practice (ER-37):** Playwright's own guidance is to take and compare screenshots in one pinned environment, usually the official Playwright Docker image in CI on Linux, with `-linux` goldens.
- **Fix (cheapest):** switch to Linux goldens compared in CI's existing Linux browser job. At minimum, mark the golden step `test.skip`/`fixme` so it shows as skipped, not passed, and add a Mac-local gate row.
- **If we skip it:** what the goldens alone guard (contrast, gap colour, patterns, legends) is unguarded in practice.

**4. P1. The rule promises a live control for every layout check; only three exist.**
- Rule NEW-check-tests-promises says "each has a fixture and a live control that goes red". `LAYOUT_CONTROLS` covers only no gap, 3 px bars and inflated tops.
- Equal sides, edges on whole device pixels and bar count have fixtures but no live control. Nothing shows that removing `crispStacks`' snapping from pd-chart turns any app spec red. This is exactly the P1-2 bug.
- **Fix:** add live controls: one that offsets each stacked element's shape x by half a device pixel through `setShape`, one that narrows one segment, and one that hides one bar.
- **If we skip it:** a reader change can blind the whole-pixel check on live charts, and it passes.

**5. P1. A new pixel heuristic with a share tolerance and no positive control:** `apps/debrief/app/e2e/histogram-hierarchy.e2e.ts` (new, 153 lines).
- It samples screenshot pixels: a mean colour per level, and a check that "≥ 90% of bar tops" are painted at the colour (`MIN_FULL_COLOUR_SHARE = 0.9`, line 99).
- This contradicts rule NEW-drawn-check-uses-layout ("judges every laid-out mark alone, never a median") and NEW-pixel-promise-from-pixels ("the pixel heuristics … are gone").
- Its history shows a76b9a5b3 took it out because it failed in the contrast theme at ratio 1. 79d30e51b then put it back with the 90% share.
- **Failure scenario:** 4 of 40 bar tops antialiased across two rows pass. The first test computes `scale` and throws it away (`void scale`, line 70), so its boxes are wrong at any ratio but 1. No control hides the outline to show the test going red.
- **Fix:** judge every top, or move the histogram to a golden plus the layout check with exemption 319. Add a control that sets the outline at a fractional y.

**6. P2. Bars clipped wholly outside the plot leave `expected`** (chart-checks.ts:241-243).
- **Failure scenario:** a time-axis bug moves half the days out of the plot, so those bars are dropped silently and the layout check stays green. In CI nothing else looks (finding 3).
- **Fix:** count bars outside the plot as a problem unless the data's own x lies outside the axis range the app set.

**7. P2. The golden count check is a floor:** `shown.length >= max(1, view.charts.length)` (chart-checks.ts:541).
- **Failure scenario:** Pitcrew Home has 6 charts and names 1. If the CPU chart stops rendering (no size), its golden is never compared, and the orphan PNG is not noticed.
- **Fix:** assert the set of golden names equals the PNGs on disk for that prefix.

**8. P2. Machine state in the goldens, and the rule's "bundled fonts" claim is false.**
- `--pd-font-sans` is the system font (`-apple-system`, SF). Debrief's axis labels use `--font-mono`: 'JetBrains Mono' (calm, contrast), 'Geist Mono' (console) or 'IBM Plex Mono' (precision). None of these is in the repo and none is installed in this user's font folders, so this Mac falls back to `ui-monospace`.
- `chartFontReady` (chart.ts:77-83) awaits only `--pd-font-sans`, never the mono font Debrief measures its labels in.
- **Failure scenario:** on a Mac with JetBrains Mono installed, or after a macOS point release that changes SF, all 80 Debrief goldens (or about 128 family ones) fail at `maxDiffPixels: 0`.
- **Fix:** bundle the chart fonts as @font-face assets (common practice), load every family the chart's option names, and correct the rule text.

**9. P2. Running the app specs on the Mac also runs WebKit.**
- Debrief, Dyno and Spotter have `webkit` projects. `defineChartChecks` does not restrict the browser, and there are no `-webkit-darwin` goldens.
- **Failure scenario:** `npx playwright test e2e/chart-marks.spec.ts` on the Mac fails every WebKit golden with "snapshot doesn't exist".
- **Fix:** `test.skip(browserName !== 'chromium')` on the golden step, or pin the chart specs to the chromium project.

### Correctness: pictures (P2)

**10. A marker halo washes out data bars.** Debrief's event markLine has `shadowColor: surface, shadowBlur: 4` (`apps/debrief/app/src/app/metrics/chart-option.ts:91`). In all 8 `levels-*-dpr2` goldens, the 10:40 bar's Error and Warning fade to the surface across their right 3 CSS px. The same happens in `threads-*-thin` around both marker lines. A halo hiding bars is the very lesson cited in rule NEW-check-tests-promises. **Fix:** no blur on markers over bars (draw the marker under the bars), or limit the halo to line charts.

**11. Bar width and join width change inside one series.**
- In `debrief--home-calm-light-dpr2-events-over-time`, the 10:40 bar (a mixed edged and gapped stack) is 10 device px wide; its neighbours are 14. The cause is the `side` inset in `crispStacks`, stack.ts:161.
- Its Warning-to-Error join is 4 device px, while the Information-to-Warning join is 2. The busiest bar reads as thinner.
- **Fix:** take the 1 px side inset from the gapped segments' rings and keep the stack's outer width equal to its neighbours'.

**12. Debrief's hourly bars are centred on the bucket start.** In `threads-*-wide` the 09:00 bucket spans about 08:35 to 09:25 on the axis, and the chart looks empty after about 11:25 although data runs to 11:59. Kibana and Grafana draw a bucket from its start. Golden-only, so it is now the approved look. **Fix:** align bars to the bucket start, using an offset or a category axis.

**13. Smaller items.**
- In the gallery "Findings by state" donut, the same category takes different colours by scheme (Open is chart-4 in light, chart-2 in dark) because `ringOrder` runs per palette. This is not new in this change.
- In Spotter "Downloads", the Completed and Downloaded legend keys are both grey squares told apart by shade, and one of them is a line series.
- In the gallery "Test time per run", the end labels sit flush with the surface edge.

### Tests: mutation evidence (hand mutants on chart-checks.ts against chart-checks.test.ts, 20/20 green before)
- **Killed:** removing the off-grid, count, sides, MIN_BAR, no-bars-read or touch checks; top tolerance raised to 3 px; ignoring dpr in `gapFits`; exempting every join as 276; dropping the ring from drawnTop; ignoring the clip; onGrid EPS raised to 0.5.
- **Survived:** M9, `onGrid(v, 1)`, which ignores dpr. M10, `onGrid(v, 2*dpr)`, which accepts half-device-pixel edges, the exact soft-edge bug of P1-2. The fixture's off-grid case is 5.3 px, off every grid. **Fix:** add a case at `x + 0.5/dpr` at ratio 2 (must fail) and at `x + 0.5` at ratio 2 (must pass).
- No red-before-fix run was given for the bug-fix parts (P1-2 sides, P2-4 export). ER-11: ask the author for them.

### Rules and docs
**14. P2.** The CHANGELOG still lists `drawnChartProblems`, `chartPixels` and "each bar's top edge reaches 3:1" as added (the last bullet of the new block), after the first bullet says they are removed. The Cancelled "never only shade" claim is false (finding 1). The rule text says "bundled fonts" (finding 8). **Fix:** remove the stale bullet and correct both claims.

### Cost
The load I assumed: 208 goldens today, re-approved by hand on any token, font or layout change, 80 of them for Debrief's four themes. At zero tolerance with system fonts, each macOS update can redo them all. Finding 3's Linux-in-CI option also cuts this to one reproducible environment.

Verdict: not yet.
- **Blocking P1s:** 1 (short status segments read by shade, and Unknown drawn as Succeeded), 2 (promised goldens missing), 3 (goldens never run, reported as passed), 4 (no live control for sides, grid and count), 5 (new pixel heuristic with a 90% share and no control).
- **Top P2s:** 10 (marker halo over bars), 8 (font and machine-dependent goldens), the M10 surviving mutant, 6 (clipped bars dropped from the count), 11 (uneven bar width).

Recurring: (a) a status shape cue (hatch, dots, hollow) is dropped when a segment is short, leaving shade or colour only: Failed in the gallery and Insights, Cancelled at Fri ratio 2, Unknown on Wed. This is the third instance, so under ER-21 it needs a design rule (a short status segment always keeps a non-shade cue) and a token or layout check. (b) A surface-coloured halo hides data marks: the Dyno reference-line halo per the rule's own history, and now Debrief's marker halo. Seen twice, so it goes to the user.

Not checked:
- I did not run any Playwright spec. Load was 7.7, and it needs app builds. So the live controls, golden determinism across repeated runs and the WebKit behaviour (finding 9) are judged from code, not run.
- Pictures: I opened about 45 PNGs directly (every app, every view and both schemes, with dpr1 and dpr2 samples), zoomed and pixel-sampled the Pitcrew, gallery and Debrief stacks, and saw the rest only through the review sheet. I did not open every one of the 208 at full size, so a defect in an unopened tile is possible.
- I did not run cargo-mutants (no Rust behaviour changed beyond debrief-core chart.rs, which I did not review), the unit specs of the app adoptions (dyno, pitwall, pitcrew, spotter, debrief option builders), tokens.spec.ts, or the 1170-line messages.xlf change.
