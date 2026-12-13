# Charts, round 10: independent review of b738c3d7d

The independent reviewer's hand-back for `feat/charts-round-10` at b738c3d7d (ER-23), kept as the record round 11
answered (user decisions 344-346). Text as handed back below this line; the reviewer's scratch paths are shortened to `<reviewer scratch>`
(no machine paths in the repository, ER-62).

---


## Scope and method

**Tree I read.** `origin/feat/charts-round-10` at b738c3d7d, compared with `origin/main` through `git diff origin/main...`. The round-10 commits are 6477bcaa4, d20ae74ee, 0cc3d0140 and b738c3d7d. I used `git show` and `git diff` only. I did not use Serena, because it reads the main checkout, not this branch. I made no checkout and no build in anyone's worktree.

**My scratch folder.** `<reviewer scratch>`:
- `g/`: all 272 goldens, extracted with `git archive`.
- `tree/`: chart-checks.ts and the chart sources, extracted with `git archive`.
- `z/`: zoomed crops.
- `tools/png.cjs`: a PNG pixel reader and WCAG contrast helper.
- `tools/mut.sh`: the hand mutants.

## What this change does

- **Status cues at any size (decision 328).** A Failed, Cancelled or Unknown segment too small for its pattern is drawn as a "short shape". This is a row cut by the surface colour: Failed as dashes (3 px on, 2 px off), Cancelled as dots (2 on, 4 off), Unknown as a 1 px outline, or as ticks (1 on, 1 off) when even the outline does not fit.
  - The legend keys show each status's tall look.
  - There is a new token test, a `drawnCue` layout check and a `status cues lost` control.
- **Marks beneath the data (decision 329).** `marksBeneath` and `MARK_Z` put markLine and markArea under the bars and strip their shadows. Debrief's lifecycle-line halo is gone. There is a new layout check and a `marks above` control.
- **Fonts (decisions 326 and 330).** `chartFontReady` now loads every font the option names, and pd-chart holds its draw until they are loaded. There is a new ESLint rule, `paddock/canvas-after-fonts` (report-only).
- **Goldens per OS (decision 327).**
  - The goldens are now a test of their own, in Chromium only.
  - The gallery has a Linux set, compared in the CI `ui` job (new step "Chart goldens (Linux)").
  - The apps keep `goldens: ['darwin']`, compared only on the Mac outside CI.
  - The charts shown must match the set of goldens kept.
- **Round-9 follow-ups.** New controls (sides off the grid, one segment narrower, one bar hidden). The histogram pixel test is deleted. Clipped bars are counted. Each stack has one laid width. Debrief bars span their bucket. The donut uses one slice order. The CHANGELOG is corrected. All goldens were regenerated, and 36 Linux gallery goldens were added.

## Round-9 findings: are they resolved?

| Round 9 | Status | Evidence |
|---|---|---|
| P1-1: short segments shade-only; Unknown drawn as Succeeded | **Fixed in the pictures.** | Pitcrew Wed's Unknown is now a 1 px hollow outline. Fri at ratio 2: Cancelled is a row of dots. Gallery and Insights: Failed shows dashes. See new findings 3, 5 and 6 for what is still weak. |
| P1-2: promised goldens missing | **Fixed by naming.** | Dyno dashboard and Debrief histogram goldens added. Dyno counters, Pitwall benchmark and Debrief monitor/field-stats are named as unchecked in the specs and the rule. |
| P1-3: goldens never run automatically | **Partly fixed.** | Gallery: Linux set in CI. Apps (236 pictures, including every Cancelled/Unknown picture): still no automated step. See finding 2. |
| P1-4: live controls for sides, grid and count | **Fixed.** | The controls exist. The round-9 surviving mutant `onGrid(v, 2*dpr)` is now killed (my run M1: 3 tests red). A new survivor on sides is in finding 8. |
| P1-5: pixel-share histogram test | **Fixed.** | The file is deleted. The histogram is goldens-only, with exemption 319. |
| P2-6: clipped bars | **Fixed**, with a small fail-open (finding 8). | `chart-checks.ts:336-339` |
| P2-7: golden count was a floor | **Fixed.** | Set equality, `chart-checks.ts:819-824` |
| P2-8: fonts | **Partly fixed.** | Debrief OK. Pitwall's named font is not bundled (finding 1). |
| P2-9: WebKit | **Fixed.** | `goldensSkipReason` restricts to Chromium. |
| P2-10: marker halo | **Fixed.** | Debrief levels goldens: the lines sit under the bars, no wash. |
| P2-11: uneven bar width | **Fixed** (width). | I measured the 10:35 and 10:40 bars at 24 device px each. The 4 px vs 2 px join is the documented design (a plain join vs an edged one), so it is not a finding. |
| P2-12, P2-13, P2-14 | **Fixed.** | Sheet and goldens. |

## Findings

### Correctness and decisions

**1. P1: Pitwall's chart font is named but not bundled, so decision 330 is not met.**
- **Where:**
  - `apps/pitwall/app/src/app/shared/charts/chart-options.ts:17` and `benchmark-chart.ts:8` set `const FONT = "Inter, system-ui, ..."`.
  - `@fontsource/inter` is in `apps/pitwall/app/package.json:30` and in the notices, but no style or `@use` in `apps/pitwall` imports it. I grepped the whole app folder.
  - Inter is not installed on this Mac (neither `the user font folder` nor `the system font folder`). So all 28 Pitwall goldens are drawn in the system font.
- **Why `chartFontReady` does not help:** `document.fonts.check('400 12px Inter, …')` returns true when no `@font-face` names Inter. The wait passes at once.
- **Text that is now false:** rule NEW-pixel-promise-from-pixels says "the fonts the charts name bundled as local `@font-face` assets". The design guide names only Debrief's fonts.
- **Failure scenario:** on a Mac with Inter installed (a common designer or developer install), every Pitwall chart draws its labels in Inter. All 28 Pitwall goldens fail at `maxDiffPixels: 0`, and the shipped app's chart text depends on the machine. This is the same class as round-9 P2-8.
- **Fix:** `@use '@fontsource/inter/latin-400'` and `latin-600` in Pitwall's styles, then retake its goldens. Or drop "Inter" from `FONT`.
- **Also add a check:** a unit test that every family in any chart `FONT` or `fontFamily` constant is either a generic or system name, or has a bundled `@font-face`.
- **If we skip it:** decision 330 stays unimplemented for one app, and its goldens depend on the machine.

**2. P1: the core of decision 328 has no automated picture check.**
- **The gap:**
  - The gallery's outcome chart, the only one compared in CI on Linux, has only Succeeded and Failed.
  - Cancelled's dots, Unknown's short outline and Unknown's ticks appear only in Pitcrew goldens. Those are `goldens: ['darwin']` (`apps/pitcrew/app/e2e/chart-marks.spec.ts:30`), compared by no CI job, gate row or nightly.
  - The ticks shape (Unknown under 3 px at ratio 1) appears in no golden at all, so it was never reviewed as a picture.
- **Failure scenario:** a change makes the Cancelled decal draw in the fill colour, or swaps the Unknown outline colour. The unit and token tests read option values only (finding 6), and every automated step stays green.
- **Not only a recorded limit:** the rule records the app limit ("until then `goldens: ['darwin']`"). But nothing records that three of the four statuses are outside the CI picture set.
- **Fix (cheapest):** give the gallery's "Outcome per day" chart a Cancelled and an Unknown series, with values that hit tall, short-outline and ticks at both ratios. The Linux set then covers every short shape on every `ui` change. A Mac gate row for the app sets is the follow-up.
- **If we skip it:** round-9 P1-3 returns for exactly the shapes this round was about.

**3. P2: short Failed and Cancelled segments touch at ratio 2 and merge in grey scale.**
- **Where:** `pitcrew--activity-light-dpr2-jobs-per-day-by-outcome`, 18 Sun, x 470-530.
- **What I measured:** the Cancelled dot rows (y 365-367, #5a6270) sit directly on the Failed dash rows (y 368-370, #c42b2b), with no surface row between them. At ratio 1 (y 182 and 184) a gap row is kept.
  - Failed #c42b2b against Cancelled #5a6270: 1.09:1 light.
  - Dark: #ff6b6b against #8a93a1, 1.12:1.
- **Effect:** in grey scale, or for a protan reader, the two rows read as one ragged row of dashes with bumps, so a Cancelled job on Sun is not seen. `crispStacks` cannot lift the upper segment, because it needs `b0 - t >= 2`. The check exempts the join under decision 276.
- **Fix:** when both segments are short, keep a 1 device px surface row between them by moving the lower one down. Or let the 276 exemption cover only a short segment next to a gapped one.
- **If we skip it:** a short Cancelled on a short Failed is hidden on every Retina screen.

**4. P2: the short shapes have no edge, and their pattern is anchored to the canvas, not to the bar.**
- **What happens:** `cutRow` (`stack.ts:374-376`) draws a decal with `borderWidth: 0`, and ECharts places the decal from the canvas origin. The phase of the cuts therefore differs from bar to bar.
- **Measured cases:**
  - **Gallery Fri** (Linux and Mac, light dpr2): the 8 CSS px Failed ends in a 1 device px red sliver at x 545, then 2 device px of white (546-547). Succeeded below spans to 547, so the Failed segment looks 2 device px narrower than its stack.
  - **17 Sat** (Pitcrew, dpr2): the dashes start 3 device px inside the bar's left edge (x 304 against 301).
  - **Pitcrew Insights sparklines** (e.g. `insights-light-dpr2-acme-mobile-app…`): each Failed cap draws a different fragment of two or three red blocks, with white at one or both sides.
- **The rule this breaks:** NEW-pattern-has-edge ("a patterned (decal) mark always has an edge in its own colour").
- **Worst case:** on a 4 CSS px bar (`MIN_BAR_PX`), a short Cancelled (2 on, 4 off) can fall wholly in a cut and draw nothing. The check still reads `dots` and passes (finding 6).
- **Fix:** give the short shape a 1 px border in its fill colour, so the cut row sits inside a frame. Or rule out status series narrower than one period plus 2 px, the way `PATTERN_BAR_PX` does for tall patterns.
- **If we skip it:** the short shapes look ragged and inconsistent (an amateur look in the main Pitcrew chart), and the narrowest case can still lose its cue.

**5. P2: "short" now starts at 10 CSS px, so more segments lose the look their legend key shows.**
- **Where:** `outcome.ts:80`, `fits = 2*edge + period + STACK_GAP_PX`, which gives 10 for Failed and 11 for Cancelled.
- **Effect:**
  - Gallery Fri's 8 CSS px Failed (16 device rows, room for a whole 5 px hatch period inside a 2 px edge) was hatched in round 9 and is now vertical dashes.
  - In every Pitcrew golden, all Cancelled segments are short. A reader never sees a Cancelled mark that looks like its key (a dotted square).
  - Failed's key (a diagonal hatch) never looks like its short form (vertical dashes).
- Decision 328 says "legend keys use the same cue". The branch reads this as "the key is the tall look".
- **Fix:** take the gap out of `fits`. The gap is crisped outside the segment, and d20ae74ee's own case was Unknown. Or show the short form in the key as well, for example a split swatch.
- **If we skip it:** the legend explains fewer of the marks actually drawn.

### Tests and checks (ER-33)

**6. P2: the status-cue check reads option values, not the drawing.**
- **Where:** `chartLayout` (`chart-checks.ts:325-327`) classifies the cue from `getItemVisual('style')` and the decal option. The `status cues lost` control changes the same option values, so check and control share one proxy.
- **What it cannot see:** the pattern phase (finding 4), a cut row wholly in a cut on a 4 px bar, and a decal ignored by the renderer.
- **Surviving hand mutants** (chart-checks.test.ts, 22/22 green before; mutants applied in my scratch copy):
  - **M8:** `drawnCue` returns `hollow` without requiring `lineWidth > 0`. An Unknown drawn with fill = surface and no outline, which is invisible, passes as `hollow`. `stackLayoutPatch`'s non-status short path sets `borderWidth: Math.min(border, floor(h/2))`, which is 0 for h < 2.
  - **M6:** the room check uses height only (`b.height` for `min(b.height, b.width)`). A hatch with no room across the width passes.
  - **M4:** `m.z >= m.barZ` changed to `>`. A mark at z 2, which draws over the bars because it is added after them, passes.
  - **M13:** sides EPS of 0.6 px. Half-pixel side differences pass, because the fixtures sit far from the edge of the tolerance.
  - **M14 and M15:** loosening hatch and dotted to any rotation or any `dashArrayY` passes.
- **Killed:** M1, M2, M3, M5, M7, M9, M10, M11, M12. This includes the round-9 survivor `onGrid(v, 2*dpr)`.
- **Fix:** add fixtures for an invisible hollow, a too-narrow hatch, a mark at exactly the bars' z, and sides 0.5 device px apart. For the cue itself, the gallery goldens from finding 2 are the real check.
- **If we skip it:** the check can pass a status segment that shows no cue.

**7. P2: the CI step goes green when every golden test is skipped.**
- **Where:** `.gitea/workflows/ci.yml:597-603`, which runs `npx playwright test … --grep 'matches its reviewed golden'`.
- **Why:** Playwright exits 0 when all matched tests skip. `goldensSkipReason` (`chart-checks.ts:680-694`) skips on Linux whenever `CI` is unset, `PADDOCK_CHART_GOLDENS=0` is set, or the suite's `goldens` drops `linux`.
- **Failure scenario:** a later edit adds `goldens: ['darwin']` to the gallery suite, as every app already has. The step stays green, compares nothing, and the job log shows only "36 skipped".
- **Plan narrowing:** this is not a planner gap. The step runs on `needs.plan.outputs.ui`. Gallery goldens depend only on `ui/**`, the npm lock (the npm-lock extractor) and the job image (a header change plans everything). So narrowing does not skip it silently. The all-skipped path does.
- **Fix:** set `PADDOCK_CHART_GOLDENS: '1'` in the step's `env`, so a skip cannot happen there. Or fail the step when the JSON reporter counts 0 passed.
- **If we skip it:** the only automated golden comparison can go blind without anyone noticing.

**8. P2: the ESLint rule cannot see the common tree-shaken init, and it judges per file, not per draw.**
- **Where:** `eslint/src/rules/canvas-after-fonts.cjs`.
- **Blind spot 1:** `isEchartsInit` needs `<lib>.init(...)`. `apps/debrief/app/src/app/share/visuals/visual-export.service.ts:125` and `:144` call a bare `init(…)`, imported from `echarts/core`, which the rule never reports. The tests have no such case.
- **Blind spot 2:** one `chartFontReady` call anywhere in a file clears every draw in it, even a draw made before the wait or in another function.
- **Decision 326 asked for:** "a lint check flagging a draw outside it".
- **Fix:**
  - Treat an `init` identifier imported from `echarts`, `echarts/core` or `@decryp7/...` as a draw.
  - Require the wait to be reachable before the draw in the same function: lexically earlier `await chartFontReady` in the enclosing function, or the draw inside its `.then`.
  - Add both cases to the test.
- **If we skip it:** the next app chart that imports `init` the tree-shaken way draws before its fonts, and the rule passes it.

**9. P3: `chartLayout` treats a bar outside the plot as out of range when the axis extent cannot be read** (`chart-checks.ts:337-339`, `!ext` → `outside`). This fails open. Count it as not measured instead.

**10. P3: stale module comment.** `chart-checks.ts:23-24` still says "Three layout controls … no gap, 3 px bars, inflated tops". There are now six, plus two opt-in.

**ER-11.** No red-before-fix evidence was given for the round-10 bug-fix parts: P2-6 clipped bars, P2-11 one width, the d20ae74ee short-Unknown fix, and the M1 grid fixture. Ask the author for the runs, or the commit pairs that show each new test failing without its fix.

### Pictures

**11. P2: Dyno's event lane marker is below 3:1 (WCAG 1.4.11), and this round's new golden approves it.**
- **Where:** `dyno dashboard-light-dpr2-cpu-and-memory…`, x about 1440, y about 250.
- **What I measured:** the hollow olive circle is #a09433 on the card #f0f2f5, 2.76:1. The red pin at x 2177 is #cb5651, 3.75:1.
- The marker is the only cue for an event in that lane. The lane code is older than this branch, but the golden is new.
- **Fix:** darken that event colour to 3:1 or more on surface-2, then retake the goldens.

**12. P2: Pitwall's event lane draws markers over each other.**
- **Where:** `pitwall overview-light-dpr2-ram-vram-and-pitwall-memory…`, lane row y about 503.
- **What happens:** at 13:47 two triangles overlap, at 14:05 a circle is half hidden by a red diamond, and at 14:13 a circle cuts a triangle. The shape is the cue, so an overlapped one cannot be identified.
- **Fix:** move colliding markers sideways by their width (a beeswarm), or stack them in two rows.

**13. Pictures that are fine.**
- **Contrast at 3:1 or more**, measured from the goldens:
  - Light: Failed 5.63:1, Cancelled 6.15:1, Unknown outline 3.83:1.
  - Dark: Failed 6.13:1, Cancelled 5.48:1, Unknown 3.60:1.
  - Each cut against its fill equals the fill against the surface.
  - Legend keys: Cancelled now carries dots and differs from Unknown by shape.
- **Linux and Mac gallery sets:** same layout and sizes. The text is rasterised differently, as expected.
- **Debrief:** markers now sit under the bars with no wash. Bars span their buckets. The 10:40 bar is as wide as its neighbours.

### Licences (point 5)
- Every bundled face is `@fontsource`, OFL-1.1: Inter, JetBrains Mono, Geist Sans and Mono, IBM Plex Sans and Mono. Each package's `LICENSE` reads "SIL Open Font License, Version 1.1", and `package-lock.json` records `"license": "OFL-1.1"`.
- OFL-1.1 is on the family's npm licence exception list. No finding.
- Pitwall ships Inter in its notices but does not load it (finding 1).

### Cost

**14. P2: the new CI step starts three dev servers to compare one app.** `paddockServers`' global setup starts gallery, shell-demo and workbench-demo regardless of `--project=gallery`. I found no project filter in `global-setup.ts`.
- **The load I assumed:** every `ui` change runs the step, with two extra `ng serve` compiles. I did not measure their time.
- **Fix:** pass only the gallery server when the step runs, for example through an env that `playwright.config.ts` reads.

### Common practice (ER-37)
- Highcharts' pattern-fill module, Grafana and Kibana pattern a series only where the pattern fits. Small segments are left to the legend order and the tooltip. None of them has a second "short" pattern per status.
- Decision 328's short shapes go beyond that. The user chose them, so this is not a finding.
- The cheaper common-practice option remains: keep the tall pattern down to one period, and let a smaller segment be solid with its words in the tooltip.

## Verdict

Verdict: not yet.
- **Blocking P1s:** 1 (Pitwall names Inter without bundling it; decision 330) and 2 (Cancelled/Unknown short shapes and ticks have no automated picture check; the gallery should carry all four statuses).
- **Top P2s:** 7 (CI step green when all tests skip: set `PADDOCK_CHART_GOLDENS=1`), 4 (short shapes edgeless and canvas-phased: ragged sides, possible empty dots), 3 (short Failed and Cancelled touch at ratio 2: 1.09:1 grey), 6 (surviving mutants M4, M6, M8, M13), 8 (lint misses bare `init`).

Recurring: (a) A status cue weakened when small is the fourth round of this class: Cancelled and Failed merge at Sun ratio 2, and the cut rows lose their sides. ER-21 already produced rule NEW-status-cue-any-size; its check reads option values, not the drawing, so the class can still pass. (b) A font named but not bundled is the second time after Debrief in round 9, now in Pitwall: the rule needs the unit test proposed in finding 1. (c) A golden or check that skips reads as green is the second time after round-9 P1-3: finding 7.

Not checked:
- I ran no Playwright spec, app build or vitest suite (load was 7 to 17). I did not run the live controls, golden determinism, the ESLint rule over the real tree, or `stack.spec` and `outcome.spec`.
- I ran only `chart-checks.test.ts` (node --test) and 15 hand mutants on it. I did not run cargo-mutants, since no Rust behaviour was reviewed.
- Pictures:
  - **Opened and zoomed or pixel-sampled:** Pitcrew activity and home (light/dark, dpr1/dpr2), Insights sparklines, the gallery outcome chart (Linux and Mac), gallery test-time, Debrief levels and histogram, Dyno dashboard, Pitwall memory.
  - **Seen whole:** the review sheet and the Linux-vs-Mac light dpr2 sheet.
  - **Not opened one by one:** the other approximately 240 goldens.
  - **Not studied:** the dark and dpr1 Linux-vs-Mac sheets.
  - **Source not found:** the pink glow over the Debrief histogram's peak. I could not find what draws it and did not judge it.
- I did not run `./dev plan` to confirm the `ui` reach of a package-lock or image change; I read `repo-graph.toml` instead.
- Not reviewed: messages.xlf, the Pitcrew/Spotter/Dyno option rewrites beyond the chart checks, and debrief-core `chart.rs`.
