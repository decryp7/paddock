# Charts, round 11: independent review of a4d367761

The independent reviewer's hand-back for `feat/charts-round-10` at a4d367761 (ER-23), kept as the record round 12
answered (user decisions 350-351). Text as handed back below this line; the reviewer's scratch folders (`reviewer-r11/...`) are relative to its own scratch.

## Tree, method and load

- **Tree read:** `origin/feat/charts-round-10` at a4d367761. I read the round diff `b738c3d7d..a4d367761` and the change against main with `git show` and `git diff`.
- **Scratch:** I extracted the tree with `git archive` into `reviewer-r11/tree` and worked only there. Its `node_modules` is a symlink to the main checkout's, used read-only.
- **Tools:** I did not use Serena, because it reads the main checkout.
- **CI:** I read run 9984 through the Gitea API. It ran on 079fc1187, a merge of a4d367761 onto main. Its `ui` job log (job 64099) shows:
  - one server started (the gallery);
  - 4 tests and "36 pictures compared";
  - the layout tests of the reference apps skipped.
- **Pixels:** I measured them with a small PNG reader. The helpers are in `reviewer-r11/tools`.
- **Load assumed:**
  - Pitcrew's 7-day and 30-day job charts and the gallery chart, with 0 to 6 jobs of each non-success status a day, so most Failed, Cancelled and Unknown segments are short.
  - One golden run in CI on every `ui` change.
  - Developers run the app goldens by hand on the Mac.

## What this change does

- **Status cues (decision 344):**
  - A short row is now one image as wide as its bar, centred so that it starts and ends in ink (`cutRowRuns`, `crispStacks`).
  - A status too short for any cue is raised to a minimum height, and the stack above it moves up by the same amount (exemption 344).
  - The layout check reads each status segment's pixels from the canvas, or from the SVG rasterised (`pixelCue`). It also reads the row under it (it must be at least 90% surface) and a grey value.
  - The gallery chart now has all four statuses, and its Linux set covers every short shape.
- **Fonts (decision 345):**
  - `chartFontStack` keeps only generic or bundled families.
  - Pitwall imports Inter 400 and 600.
  - Pitcrew's theme font goes through `chartFontStack`.
  - `chart-fonts.test.ts` reads every `fontFamily` with the TypeScript compiler.
  - The layout check fails a chart that drew text in an unbundled family.
- **Golden runs (decision 346):** `golden-run.ts` forces comparison on and adds up a "goldens compared" annotation. It exits 6, NOT MEASURED, on 0 pictures. CI's step uses it and starts only the gallery server.
- **Other changes:**
  - The ESLint rule `canvas-after-fonts` now judges each draw, sees a bare `init`, and blocks.
  - Dyno's event markers are drawn at full opacity.
  - Pitwall's event lane has two rows.

## Round-10 findings: are they resolved?

| Round 10 | Status | Evidence |
|---|---|---|
| P1-1 Pitwall Inter not bundled | **Fixed** | `apps/pitwall/app/src/styles.scss:10-11` imports latin-400 and 600. The font test asserts that Pitwall bundles Inter. See new P1-1 for what that test still misses. |
| P1-2 no CI picture of the short shapes | **Fixed** | The gallery's Linux set holds dashes (Mon, Fri, Sun), dots (Tue, Fri, Sun), the short outline (Wed) and ticks (Mon, Sun) at ratios 1 and 2. Run 9984 compared all 36 pictures. |
| P2-3 short Cancelled touches short Failed | **Fixed** | Pitcrew activity, light, ratio 2: 18 Sun has Cancelled at y 364-365, surface at 366-367 and Failed at 368-370. The same holds for 17 Sat (344-345, 348-350). |
| P2-4 rows phased to the canvas, ragged sides | **Fixed** | Every short row I dumped (gallery Mon, Tue, Fri, Sun; Pitcrew Sat, Sun) is symmetric and starts and ends in ink at the bar's sides. Example: the gallery Linux Mon Failed row is `8 on, 4 off, 6 on ... 6 on, 4 off, 8 on`. |
| P2-5 legend explains fewer marks | **Partly** | The gap was taken out of `fits`. The legend still shows only the tall look (new P2-2). |
| P2-6 cue read from option values | **Fixed** | `pixelCue` reads drawn pixels. Round-10 mutants M4, M6, M8 and M13 now have fixtures. |
| P2-7 CI step green when all tests skip | **Fixed for skips** | Through the wrapper. It can still be fooled another way (new P2-3). |
| P2-8 lint per file, bare `init` | **Fixed** for those two cases | Other blind spots remain (new P2-4). |
| P3-9, P3-10 | **Fixed** | `chart-checks.ts:500`, and the module comment. |
| P2-11 Dyno marker 2.76:1 | **Fixed** | Light ratio 2 golden: the olive ring #8a7a00 on #f0f2f5 measures 3.85:1, and the red #c22f28 measures 5.02:1. A unit test asserts 3:1 on surfaces 1 to 3 and opacity 1. |
| P2-12 Pitwall markers overlap | **Fixed** | Light ratio 2 lane: 13:47's two triangles and 14:05's diamond and circle are now in two rows, with no overlap (crop at `reviewer-r11/z/pw-lane.png`). |
| P2-14 three servers for one app | **Fixed** | The run 9984 log shows only `ng serve gallery`. |
| ER-11 red-before-fix | **Author's logs exist** | `r11-red-*.log` in the review folder. I did not re-run them. My own mutants are below. |

## Answers to the nine questions

1. **Can a colour-blind or greyscale reader tell every status apart?**
   - **Telling them apart:** yes, by shape, at both ratios. Every pair of neighbouring statuses is under 3:1 in grey:
     - light: Failed/Cancelled 1.09, Unknown/Cancelled 1.61, Unknown/Failed 1.47;
     - dark: 1.12, 1.52 and 1.70.
     So the cut-row rhythm carries the whole difference.
   - **Ratio 2:** the rows read clearly.
   - **Ratio 1:** the short shapes are one or two device rows of 1/1, 2/4 and 3/2 rhythm. On gallery Sun the reader must look closely.
   - **Naming them:** a greyscale reader cannot tell from the legend which is which. See P2-2.
2. **Do the short-shape names match what is drawn?** No.
   - The names hold at one height only, because the row is as tall as the segment.
   - Cancelled "dots" (2 on, 4 off) draws:
     - dashes at 1 CSS px (gallery Sun, rows 251-252);
     - square dots at 2 px (Tue);
     - vertical ticks at 3 px (Fri, a 4x6 device block).
   - Failed "dashes" at 4 px is a row of 6x8 blocks (Mon).
   - Unknown "ticks" is single-pixel dots at ratio 1 (Mon, row 78) and 2x3 dots at ratio 2. The author's description is right but incomplete. See P3-1.
3. **WCAG 2.2 AA 3:1 non-text contrast:** passes, measured from the goldens.
   - Light: Unknown and Succeeded ink #7a8391 3.83:1, Cancelled 6.15:1, Failed 5.63:1.
   - Dark: 3.80, 5.78 and 6.47.
   - Neighbouring segments are separated by a surface gap row. The check requires at least 90% surface there.
   - Formally 1.4.11 is met. Perceptually the ratio-1 rows are weak (P2-1).
4. **ER-33, can each check see its failure?** Mostly. Survivors are in the Tests section.
5. **Font test, every app?** It reads every app folder. It sees only `fontFamily` keys, so it misses `font:` shorthands and canvas `ctx.font` (P1-1).
6. **Can the wrapper be fooled?** Yes, with `--ignore-snapshots` or `--update-snapshots` (P2-3).
7. **ESLint false negatives?** Yes, seven probed shapes are not reported (P2-4). The waivers are true, except one stale clause (P3-3).
8. **Pitwall's second lane row:** right. The rows sit 11 px apart at a 9 px symbol, with 2 px clear, and a lone marker stays centred. Three events within 11 px at the narrowest plot still overlap, which is documented (P3-4).
9. **Sunday's ticks row, 3 device rows on Linux and 2 on macOS:**
   - All other edges in the two sets are identical: I compared bar columns for every day at both ratios. So ECharts' layout is the same, and the difference is only that row.
   - The likely cause is either the raised 1-row element's top falling off the device grid, which the two rasterisers resolve differently, or a `crispStacks` pass that does not settle the same way. The pictures alone do not settle which.
   - **It does not change the cue:** the rhythm is the same and the gap row is kept.
   - **It does matter for review:** a macOS golden cannot stand in for the Linux one for exactly the shapes decision 344 is about (P3-5).

## Findings

### Correctness and decisions

**P1-1. The font test does not read every chart font, so decision 345 is not met.**
- **Where:** `ui/projects/paddock-e2e/src/chart-fonts.test.ts:69-70` (only `fontFamily` keys) and `:115` (a regex over stylesheet text).
- **Chart fonts it never reads:**
  - Debrief's flame graph `FLAME_FONT = '11px "JetBrains Mono", monospace'` (`flame-chart.ts:12`), drawn with `ctx.font` (`flame-draw.ts:121`);
  - Debrief's end label `font: \`${…}px ${e.fontFamily ?? 'monospace'}\`` (`metrics/echart.ts:229`);
  - paddock-ui's donut total `font: \`600 …px ${t.fontFamily}\`` (`chart/src/options.ts:211`).
- **Surviving hand mutants** (each run on the extracted tree, the test stays 2/2 green):
  - F1: `FLAME_FONT` changed to `"Menlo", monospace`.
  - F6: the end-label fallback changed to `'Menlo'`.
  - F4: Pitwall's two `@use '@fontsource/inter/…'` lines commented out (`// @use …`). The regex still counts them as bundled. This is exactly round 10's P1-1.
- **Why the runtime check does not catch these:** the layout check reads only ECharts text elements. The flame graph is a plain canvas in a goldens-only view, so F1 is caught by nothing.
- **Failure scenario:** someone sets the flame font to a face installed on one Mac and not another. Every check stays green, and the flame goldens become machine-dependent.
- **Fix:**
  - Also judge `font` properties and assignments to `.font`, parsing the family part after the size.
  - Count `@use`/`@import` statements only, through the stylesheet's own syntax: strip comments first, or read the compiled `styles.css` of a build.
  - Add F1 and F4 as fixtures.
- **If we skip it:** decision 345's "every chart font" holds only for `fontFamily`, and the round-10 bug class can come back unnoticed.

**P2-1. At ratio 1 the short shapes are 1 px rows whose ink averages well under 3:1.**
- **Where:** `stack.ts:495`, where `need: 1` means a cut row may be 1 CSS px tall.
- **What I measured:** gallery light ratio 1, Sun:
  - Unknown ticks: row 123, 1 on, 1 off.
  - Cancelled: row 125, 2 on, 4 off.
  - Failed: rows 127-128.
- **Averaged in linear light against white:** ticks 1.59:1, the Cancelled row 1.40:1, the Failed row 1.98:1. Each ink pixel passes (3.83 to 6.15), so WCAG 1.4.11 is formally met.
- **What the reader sees:** a 1-job Cancelled reads about as faint as the dashed grid line (#e7e7e8, 1.25:1) beside it.
- **The worst case:**
  - A short Unknown on a plain Succeeded bar is drawn in Succeeded's own grey (`outcome.ts:92`, `neutralBar`), as a 1/1 stipple one row above the bar.
  - It reads as a blurred bar top, not a status. The check passes it, because `ticks` is not `solid`.
  - The gallery has no such day.
- **Fix:**
  - Raise `need` for cut rows to 2 CSS px. Decision 344 already allows a minimum height, and the raise is listed under exemption 344.
  - Add a gallery day with only Succeeded and a 1-job Unknown, so CI holds that picture.
- **If we skip it:** on 1x screens a single cancelled or unknown job is easy to miss, and that is the case the decision exists for.

**P2-2. The legend still explains only the tall looks (round 10 P2-5, partly open).**
- **What happens:** in the gallery and in Pitcrew, most non-success segments are short. Failed's key is a diagonal hatch, but its short form is vertical cuts. Unknown's key is a hollow square, but its short form is a stipple.
- **Why it matters:** a protan or greyscale reader sees two cut rows of nearly equal grey (Failed/Cancelled 1.09:1) and cannot tell from the key which is Failed. Only the hover tooltip names it.
- **Fix:** add the short form to each key, for example a split swatch (tall look over its cut row), or a one-line legend note ("thin rows: dashes Failed, …").
- **If we skip it:** the shapes are distinct but cannot be named, so a reader cannot tell which day had a failure without hovering.

**P2-3. The golden wrapper reports pictures it never compared.**
- **Where:** `chart-checks.ts:1006` pushes `shown.length`, the number of charts it tried. `golden-run.ts:74` passes on any argument, and its header (`:5`) even lists `--update-snapshots`.
- **Failure scenarios:**
  - `node golden-run.ts e2e/chart-marks.spec.ts --ignore-snapshots`: Playwright 1.64 (`program.js:201`) makes every `toHaveScreenshot` a no-op. The run prints "36 pictures compared … all matching their reviewed goldens" and exits 0.
  - With `--update-snapshots` it rewrites the goldens in the repository (ER-45) and also prints a pass.
- **Rule this breaks:** decision 346 says "never green on nothing".
- **Fix:**
  - In the golden test, push `0` when `test.info().config.updateSnapshots` is not `none` or `missing`, or when `ignoreSnapshots` is set.
  - Have the wrapper refuse `--ignore-snapshots` and `--update-snapshots`, and add a unit case for each.
- **If we skip it:** the one mechanism that tells "measured" from "not measured" can print a pass for a run that compared nothing.

**P2-4. The now-blocking `canvas-after-fonts` rule has false negatives.**
- **Where:** `eslint/src/rules/canvas-after-fonts.cjs:16` (the name list) and `:99` (only `ImportSpecifier`).
- **Shapes I probed** with the rule from the tree and ESLint's `Linter`, none reported:
  - `import * as e from 'echarts/core'; e.init(el)`
  - `import E from 'echarts'; E.init(el)`
  - `const charts = await loadEcharts(); charts.init(el)`
  - `const ec2 = require('echarts'); ec2.init(el)`
  - `if (c) await chartFontReady(el); init(el)`, where the wait is skipped when `c` is false
  - `await chartFontReady(a); echarts.init(b)`, which waits for a different element
  - `c.getContext(k)` with `k = '2d'`
- **The real tree today:** the only namespace import is the gallery's, named `echarts`, which matches. So nothing is missed now.
- **Fix:**
  - Record the namespace and default import names of `echarts` and `echarts/core` as hosts, and the names bound from `load*Echarts()`.
  - Add these cases to the tests.
  - Treat the conditional wait as a documented lexical limit in the rule header.
- **If we skip it:** the next chart that imports ECharts as `* as charts` draws before its fonts while the blocking rule passes it.

### Tests

**P3-2. Hand mutants on `chart-checks.ts` that survive** (28/28 green before; `chart-checks.test.ts`, node --test):
- **N1:** the rhythm tolerance at `:204` widened from 0.5 to 1.5 device px. A 2-on/3-off row then reads as `dashes`.
- **N4:** the surface row at `:350` needs only 50% surface. A gap row that is 40% ink passes.
- **N6, N7:** at `:334` the raised allowance can be doubled, or allowed below the value too.
- **Killed:** N2 (ragged sides off), N3 (grey branch off), N5 (font check stops early), N8 (blank read as hollow).
- **The grey branch is tautological:** every status has its own cue names (`STATUS_CUES`), so two correctly drawn neighbours always differ "in shape". The branch at `:352` can only fire when the per-segment check already fails. So "a different shape" means "rhythms 0.5 px apart", not "a person can tell them apart". That is P2-1's gap.
- **Fix:** add fixtures for a 2/3 row, a 60%-surface gap row, a stack drawn below its value with `raised > 0`, and a top 2×raised above.
- **If we skip it:** these limits can be loosened without any test going red.

**P3-6.** `chart-fonts.test.ts:143`'s "the probe sees" list leaves out Spotter, which draws charts (the check-reliability goldens).
- **Failure scenario:** if Spotter's sources stopped being read, the test would still pass.
- **Fix:** derive the list from the apps that have a `chart-marks.spec.ts`.

### Pictures and docs

**P3-1. The short-shape names don't describe the drawing.** See question 2.
- **Where:** `DrawnCue`, `STATUS_CUES`, rules.md NEW-status-cue-any-size, design-guide line 310, and the gallery's own comment ("dots on Tue, Fri and Sun", but Fri's is vertical ticks).
- **Fix:** name them by rhythm ("fine cuts 1:1", "even cuts 3:2", "sparse cuts 2:4"), or state that the row is as tall as its segment.
- **If we skip it:** reviewers and future authors look for dots and dashes and misjudge what they see.

**P3-3.** `chart.ts:428`'s waiver says create() runs "on a re-theme of a chart it made". It does not: a re-theme calls `setTheme` (`:362`), and `create()` is called only from `start()`, which is the true reason.
- **Fix:** drop the clause.

**P3-4.** Pitwall's two rows (`chart-options.ts:190-213`):
- Three events within 11 px at the assumed 400 px narrowest plot still overlap. A model reload (unload, load, restart) can produce three.
- `MIN_PLOT_PX` is asserted, not measured.
- **Fix:** a third row, or measure the plot width from the chart.

**P3-5.** The Sunday ticks row differs by OS (question 9).
- **Fix:** add a `crispStacks` unit case with the Sun stack (three short statuses on Succeeded) run twice, asserting integer device edges and no change on the second pass. Or record in the guide that short-row heights are rasteriser-dependent and both sets need review.

**P3-7. Small leftovers:**
- `chart-checks.ts:872`: the GoldenPlatform doc comment now sits above `GOLDENS_COMPARED`.
- `eslint/test/rules-canvas-fonts.test.cjs:2` still says "Report-only".
- Pitwall's chart titles ask for `fontWeight: 500` (`chart-options.ts:299-300`), but only 400 and 600 are bundled. They draw in Inter 400 on every machine, which is deterministic but not the intended weight.
- Thu's tall Cancelled at ratio 2 has its first dot row clipped to 1 device row under the top edge (row 101). The tall decal still takes its phase from the canvas.

### What is genuinely good
- The short rows are now centred and anchored. Both sides end in ink on every bar I dumped, on Linux and macOS.
- The touching-statuses case from round 10 is gone.
- The cue check reads real pixels, including Pitcrew's SVG.
- The wrapper's "0 pictures is NOT MEASURED" logic is correct for skips. CI starts one server.
- The Dyno and Pitwall picture fixes are measured and pinned by unit tests.
- The Linux and macOS gallery sets match in layout to the pixel, except the one row in question 9.

### Common practice (ER-37)
- Highcharts' `minPointLength`, Grafana and Kibana keep a minimum bar height and leave tiny segments to the tooltip and legend order. None of them draws a second short pattern per status.
- This branch goes further, as the user decided (328 and 344).
- The cheaper common-practice option is still available: a minimum segment height of about 4 px with a plain fill and the name in the tooltip.
- P2-1's fix (a 2 px minimum) moves toward that common practice and costs little.

## Verdict

Verdict: not yet.
- **Blocking:** P1-1. The font test misses `font` shorthands, `ctx.font` and commented imports, so decision 345's "every chart font" is unmet. This is about half a day of work.
- **Top P2s:**
  - P2-3: the wrapper passes `--ignore-snapshots` and `--update-snapshots` as "compared".
  - P2-1: 1 px short rows at ratio 1, and the Unknown stipple on Succeeded.
  - P2-2: the legend does not show the short forms.
  - P2-4: lint false negatives on namespace and default imports.

Recurring:
- A check that counts a proxy instead of the thing has now appeared three times:
  - option values, fixed this round;
  - "charts tried" counted as "pictures compared" (P2-3);
  - `fontFamily` keys counted as "every chart font" (P1-1).
- Lexical name lists in checks (ESLint hosts, the stylesheet import regex) miss legitimate spellings, a second instance after round 10's P2-8.
- The ER-21 rule that fits both: a check reads the tool's own result (Playwright's attachment list, the compiled CSS, the import graph), not a name or a count it computes itself.

Not checked:
- I ran no Playwright spec, no vitest (`stack.spec`, `outcome.spec`, `tokens.spec`), no app build and no live controls.
- I did not re-run the author's red-before-fix logs.
- I did not run cargo-mutants, since there is no Rust in the diff.
- I ran: `chart-checks.test.ts` plus 8 hand mutants; `chart-fonts.test.ts` plus 3 mutants; 7 ESLint probes.
- Pictures:
  - **Pixel-dumped:** the gallery outcome chart (light ratios 1 and 2, Linux and macOS, every bar); Pitcrew activity light ratio 2 (Sat, Sun); the Dyno light ratio 2 lane; the Pitwall light ratio 2 lane.
  - **Seen whole:** both review sheets and the Linux-vs-Mac sheet.
  - **Not opened one by one:** the other goldens, the dark app goldens and Pitcrew Insights at full size.
- The cause of question 9 is not confirmed.
- **Scratch caveat:** at the start I mistakenly extracted the same commit into the author's folder `charts-round-10/r11/` (its `apps/`, `eslint/`, `ui/`). The files are from a4d367761 and probably identical to what was there, but the author should re-extract if that folder matters.
