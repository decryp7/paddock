# Amendment to Debrief ADR 0061 (2026-12-16): fixed reserved slots for every status-bar item, in the shared shell, for all apps

- Status: Accepted (user decision 444, 2026-12-16). Amends `apps/debrief/docs/adr/0061-controls-stay-put-while-a-view-loads.md` (Debrief's own ADR 0061, not family
  ADR 0061 "Jobs carry the instance that runs them"). Extends the Debrief-level amendment, which is not repeated here.
- Related: ADR 0012 (the app shell), `ui/` (`@decryp7/paddock-ui`); decision 428 and ER-33 (a check that cannot see the thing is not a check).
- Evidence (ADR 0091): the Debrief-level status-bar amendment ("Amendment: the status bar (user, 2026-11-15; built 2026-12-16)") is on the local branch
  `fix/statusbar-items-keep-place` at `d9ab082e56`, committed and **not yet pushed** (Gitea was down); it is in
  `apps/debrief/docs/adr/0061-controls-stay-put-while-a-view-loads.md` on that branch and is referenced here, not copied.

## Decision 444 (2026-12-16)

1. **Debrief keeps the new order**: Live at the far right of the status bar (the user's approval of 2026-11-15).
2. **Fixed reserved slots for every status-bar item, in the shared paddock-ui shell, for all apps.** An item that appears, goes or changes width never moves
   another item; each item owns a slot of fixed size, so the Debrief fix (items that come and go left of the stable ones) becomes a property of the shell
   and not of one app's contribution list.
3. **A check refuses a status item whose visibility depends on a store's loading state** (the class of the Problems badge, `@if (store.isLoaded())`). Per
   decision 433 it prefers a fail-closed form (a required slot declaration in the item's type) to shape matching; the form is the builder's design.
4. **An independent UI review** covers the change, including the contrast of the dimmed and dashed badge (WCAG 2.2 AA, ER-59).

Cost recorded by the user's decision: about 1 to 1.5 agent-days. Nothing of points 2 to 4 is built at the date of this amendment.
