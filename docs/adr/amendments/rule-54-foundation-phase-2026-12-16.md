# Amendment to rule 54 and the ADRs that assume a product release build per train or member (2026-12-16): the foundation phase

> State on 28 December 2026. The switch `phase` in docs/ci-rule54.toml is still on, but its list of apps is empty since 23 December, when the demos
> left CI: a landing builds no installer. The nightly runs the foundation and the active apps only (decision 892). What holds unchanged: a product
> tag needs a full run of its release workflow on that commit.
> Remark of 1 January 2027: no push check and no trial builds a waiting app any more, and decision 382 is replaced for them (roadmap 2060, [amendment](rule-54-only-the-app-in-work-2027-01-01.md)).
> Remark of 1 January 2027: 447 was never built and is dropped (decision of 1 January 2027, roadmap 1899). Of an inactive app only the declared `textAudits` run on a push; its security tests run in the weekly run. The member gate is gone (roadmap 1556).

- Status: Accepted (user decisions 431, 432, 435, 436, 438 and 447, 2026-12-16). Amends rule 54 of `docs/rules.md` ((a5) added) and ADR 0080 D13 (the amendment
  to rule 54), and names the other ADRs whose text assumes the per-train or per-member product build. No ADR's decision is changed beyond what these decisions say.
- Related: `docs/ci-rule54.toml` (the switch: `phase = "foundation"`, `phase_apps`, `phase_decision`, `phase_decided`), AGENTS.md "The foundation phase", ADR 0098
  (each member checked on the combined tree), 0117 (the plan's `release` reach), decisions 270, 306, 382, 409, 410.
- Evidence (ADR 0091): the switch is on `origin/main` `51bf1652f9` (train bq, merged `51bf1652f`, 2026-12-16). Decisions 435, 436 and 438 are decided and **not
  built** at that head unless stated.

## What the user decided (2026-12-16)

- **431:** during the foundation phase a train's and a member's rule 54 builds the **demo apps only** (`shell-demo`, `workbench-demo`). The five product apps'
  release builds run **nightly on main**; a red one stops the line (decision 410), bisecting or reverting the day's trains. A **full rule 54 runs before any product
  tag**, on the tag's exact commit. One switch, `phase = "foundation"`, in `docs/ci-rule54.toml`.
- **432:** minimum CI in the same phase: the train's `ci.yml` has no WebKit (Chromium only), no per-member trials, mutants nightly and not per landing, demos-only
  rule 54; the nightly runs everything (WebKit, the five products, mutants, every OS) and a red stops the line.
- **435:** stacked trains as a tool step: `./dev merge` supports a train based on the previous train's tip, rebases it onto main when that lands, and refuses if the
  earlier train pulled or changed a member (1 to 1.5 agent-days; decided, not built).
- **436:** at landing, a FLAKY test **outside the planner's reach** becomes a fix item (run and test, next free builder) and not a hold; one **inside the reach**
  still blocks; failing twice always blocks.
- **438:** one server-fault rule replaces the per-fault infrastructure recognisers: a failed job with no failed test or step of its own is infrastructure; one full
  rerun (planning included), never a pass, notified through runner-health; real failures stay real (decided, not built).
- **447:** an inactive app's **declared security tests** run in the push and member gates when a shared input they read changes (decision 270's text-audit
  mechanism widened). BUILT(leg), a test that blocks only an inactive app's nightly and tag, does **not** count as built.

## What this changes in the ADRs

Reading rule: "per train" or "per member" product release builds, and a rule 54 dispatch with gates on for every reached app, are suspended while the switch is set;
they are asked again when the keys are removed. Nothing is deleted and no rule 54 content applies less to a tag.

| ADR | Text that assumed it | Reading during the foundation phase |
|---|---|---|
| 0080 D13 and rule 54 (a2), (a3), (c) | a train dispatches a reached app's release gate; gates off when `ci.yml` is green on the commit | applies to the demo apps; the product apps run nightly on main; a tag needs the full rule 54 on its exact commit |
| 0098 (D1 member gate, D2 trial; amendment 0098 "real-runner member trials") | a per-member trial on the real runners and a rule 54 record per member | no per-member CI trial while the phase is set (`rule54::phase_trial_skip`); the train's full run covers the members; the member gate still runs the static and host rows |
| 0117 (reach `release`: "installers only on real release changes") | the planner marks a product app's installers per train | the planner's answer is unchanged; the train's rule 54 builds only the phase's apps and `explain` names the others as skipped by the phase |
| 0049 ("Rule 54 (release path)": a part that touches it dispatches `<app>-release.yml` with gates and the bundle) | each such merge builds the product installers | demo apps per train, product apps nightly; the tag rule is unchanged |
| 0073 WP-B ("the installer builds with gates on for every app whose release path changes") | each app's WP builds its installers | built by the nightly on main in the phase, and by the full rule 54 before the tag |
| 0072 (WP-8 and the merges list: "each builds Dyno's installers") and 0076 (WP-5: "Dyno installers built") | a per-merge Dyno installer build | the nightly build and the pre-tag rule 54 |

## Read and left unchanged

0022, 0035, 0039, 0044, 0052, 0085, 0089, 0116 and 0123 name rule 54 but do not rely on a build per train or member (history, what a tag proves, what a dispatch
writes or reads, or the release-path definition), so they are unchanged. In particular 0085's rules for a rule 54 dispatch (never reading a cache a branch run can
write) still bind each explicit dispatch, and the pre-tag full rule 54 is one. The amendments 0014, 0021, 0073-elevated-helper, 0085 and 0111 are the same.

## Since 2 January 2027 (decision 2159)

Where this record says that a red nightly "stops the line", it is now: a red job of the foundation holds every landing; one of the app in work holds only branches that change a file of that app.
