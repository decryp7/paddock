# Paddock design guide (Debrief, Pitcrew, Pitwall, Dyno, Spotter)

Status: proposal 2026-10-22, written by the design lead. Tokens are starting values: validate contrast and CVD in the
app's own token tests before freezing. Research note: web fetch worked for WCAG, Microsoft materials and the Linear
redesign; Apple HIG pages are JS-rendered and returned no text, so Apple, GNOME, Tufte, Okabe-Ito, ECharts and
product-reference points come from established knowledge (marked "[k]" in Sources), not fresh fetches.


> **paddock 0.1.0 changes to the proposal values** (measured by `ui/test/tokens`, see `ui/README.md`): the neutral-text, status,
> chart-palette and Pitwall-fill values below are the validated ones; the original proposals failed WCAG or colour-vision checks.
> A `border-control` token was added because the proposed input border (border-strong) is far below 3:1 (WCAG 1.4.11).
> `paddock-ui` is the source of truth; if this table and `ui/projects/paddock-ui/scss/_tokens.scss` disagree, the SCSS wins.

## 1. Principles

1. **One hero per card.** Each card/tile has exactly one number or chart that is the point (28 px semibold tabular);
   everything else is label (12 px muted) or detail (12-13 px). If two things compete, split the card.
2. **Calm by default, loud on exception.** Normal state is neutral: grey text, hairline borders, neutral bars. Colour
   (status or accent fill) appears only when something needs attention. A screen with nothing wrong has at most one
   saturated element: the primary action.
3. **Three density levels** (user setting, orthogonal to theme): Comfortable (row 36 px), Standard (row 32 px, default),
   Compact (row 24 px, Debrief grids/Pitcrew logs). Controls follow the
   density through two tokens that are not equal: `--pd-control-height` (a field or select without a label, a segmented control,
   a chip) is 32 px Comfortable, 28 px Standard (default), 24 px Compact; `--pd-button-height` (buttons, the dialog footer) is
   32 px Comfortable, 32 px Standard, 28 px Compact; a labelled field is `--pd-field-height` (below). A row that mixes them centres
   its items (`.pd-field-row`). Controls never go below 24 px high; hit targets 24 px minimum (WCAG 2.2 SC 2.5.8). A primary button is as high as the other controls.
4. **Data-ink first** (Tufte): remove chart chrome that carries no information (box borders, heavy grids, 3D, legends
   that repeat a title). Direct-label rather than legend where possible.
5. **Every state is designed**: loading (skeleton), empty (what + next step button), error (what failed, why, Retry),
   partial, stale, offline.
6. **Status is never colour alone**: word + icon + colour. Markers differ by shape.
7. **Accent is for action and selection, not for meaning.** Accent never means "warning" or "error".
8. **Honest motion**: motion explains change (appear, move, resolve), never decorates; 100-250 ms; reduced-motion safe.

## 2. Layout, spacing, radii

- 4 px base grid. Spacing scale: 2, 4, 8, 12, 16, 24, 32, 48. Card padding 16 (Standard) / 12 (Compact) / 20 (Comfortable).
  Gap between cards 16 (12 compact). Page gutter 24, max content width 1440 for dashboards, 880 for forms/settings; a page whose content is one table uses the whole page area and the table fills the height left (`pd-table` `height="fill"`, one scroller). Dyno's single-table pages are Network (Connections and Listening), Processes, Alarms (Active and History), and Firewall (one table per source). Extras is not one of them: Inventory is one tab of a page with four tabs, and the page keeps the 1440 width on every tab so switching tabs does not make the content jump. A page of several sections (Issues: score card, two summary tables, the list; Dashboard; Reports; Health) keeps the 1440 width, and its main list takes the height left but keeps at least about six rows, below which the page scrolls once.
- Dashboard grid: 12 columns, tiles span 3/4/6/12; row heights snap to 8 px. Align baselines of hero numbers across a row.
  A movable, resizable widget grid (`pd-widget-grid`, ADR 0044) counts rows in `--pd-widget-row` (24 px) units: a widget `h` rows high
  is `h × 24 + (h − 1) × gap` px, so a row pitch is 40 px (36 Compact) and every height is on the 8 px snap.
- Sidebar 216 px (collapsed 56), toolbar 44 px (Debrief 40), status bar 24 px, page-footer safe area 56 px, dialog widths 400/560/720.
- Title bar 40 px, its own height (not a toolbar): app name and, on Windows, Linux and in the browser, the in-app menu
  bar; on macOS the menus are in the native menu bar only and the title bar keeps 78 px clear for the window buttons.
- A sidebar shown over the page (narrow windows) is modal: it and its scrim cover everything below the title bar,
  including the status bar, which is inert meanwhile; Escape, the scrim or choosing a page closes it.
- Selected navigation item: 14 % accent tint, accent icon, 600 label and a 2 px accent bar, the same in every sidebar mode.
- **Radii** (shared, matches Fluent 4/8 and macOS inset controls): control 6, input 6, chip/badge 999 (pill) or 4 for
  tags, card 10, popover/menu 10, dialog 14, window content (macOS) 0 (OS draws). Nested radius = outer minus padding.
  Windows 11 native windows round themselves; do not fake a window radius.
- Borders: 1 px hairline only. Cards get **either** a border **or** a shadow, never both, never a border inside a
  bordered card (use a 1 px divider or 8 px background step instead).

## 3. Typography

- **One bundled family on every OS** (user decision 354): **Inter** for the interface and charts, **JetBrains Mono** for code, ids
  and numbers in columns, both `@fontsource` Latin faces (OFL-1.1) that @decryp7/paddock-ui ships as local `@font-face` assets
  (`css/fonts.css` and `css/fonts/`, written by `ui/scripts/build-css.mjs`; Inter 400, 500, 600, 700 and JetBrains Mono 400, 500,
  about 140 KB of woff2 per app). Every app loads `fonts.css` first in its `angular.json` styles and reads `--pd-font-sans`
  (`Inter, system-ui`) and `--pd-font-mono` (`'JetBrains Mono', monospace`); an app's own names (`--font-sans`, `--font-mono`,
  `--font-display`) only alias them, and no app or theme sets a font of its own. `system-ui` and `monospace` are fallbacks, for a
  glyph the Latin faces lack. Nothing is fetched (the CSP allows no remote font).
- `font-variant-numeric: tabular-nums` on every number that changes or aligns (tiles, tables, axes, status bar).
- Scale (px / line-height / weight): Caption 11/16/500 (min, uppercase labels only with +0.04em tracking);
  Label 12/16/500 muted; Body 13/20/400 (dense apps) or 14/20 (Pitcrew/Pitwall/Spotter comfortable); Body strong 13/20/600;
  Subtitle 15/22/600; Title 18/26/600 (page title); Display 28/32/600 tabular (tile hero); Hero 40/44/600 (tray/health
  score only). Weights used: 400, 500, 600. No 700, no italics for emphasis.
- Max line length 80 characters in prose; truncate with ellipsis plus tooltip, never wrap table cells to 3 lines.
- A truncation is a decision that says so: `text-overflow: ellipsis` and the full text in a tooltip, title or aria-label (the app's
  `dyFullText` sets `data-full-text`). Controls, tabs, links and numbers are never truncated: they wrap, or the layout gives them room.
- Tab nav bars: a link is as wide as its label (`--pd-space-3` side padding, no 160 px minimum), so eight tabs fit a 900 px window; a
  narrower page paginates. `mat-tab-group` (content tabs, a few of them) keeps Material's own sizing: it paginates by itself and no app
  has a row of tabs that needs the rule.
- Sentence case everywhere. Units are a smaller sibling of the number (`17.1` 28 px + `GB` 13 px muted).

## 4. Colour

All colour comes from CSS custom properties; components never use literals. Dark-first, light is a full peer (tested with
the same screenshot matrix). Hexes are starting values.

### Neutrals (cool grey, slight blue; 7 steps)
| Role | Dark | Light |
|---|---|---|
| bg (window) | #0E0F12 | #F4F5F7 |
| surface-1 (cards) | #15171B | #FFFFFF |
| surface-2 (inset, table header, hover) | #1B1E23 | #F0F2F5 |
| surface-3 (raised, menus, popovers) | #22262C | #FFFFFF + shadow |
| hairline | rgba(255,255,255,.08) | rgba(15,20,30,.10) |
| border-strong (dividers, secondary buttons) | rgba(255,255,255,.16) | rgba(15,20,30,.22) |
| border-control (inputs, checkable controls; new, 3:1) | #838B98 | #6B7380 |
| meter-neutral (a meter's neutral fill: disk space, quotas; 3:1 on surface-1, -2, -3 and on the bar track) | #7C8593 | #6B7381 |
| skeleton-raised / shine (a skeleton on a surface-2 fill, where `--pd-skeleton` vanishes) | #2C3037 / #363B44 | #DADDE2 / #E6E8EC |
| text | #ECEEF1 | #14171C |
| text-muted | #A0A7B2 (7.4:1 on surface-1) | #4F5764 (6.5:1 on surface-2, 7.3:1 on white) |
| text-subtle (non-essential only) | #8B93A0 (4.9:1 on surface-3) | #5F6775 (5.2:1 on bg) |

### Status (paddock-wide, same hue in every app)
| Role | Dark (text/fill) | Light | Tint bg (dark / light) |
|---|---|---|---|
| success | #3DD68C | #187A46 | rgba(61,214,140,.14) / #E3F5EB |
| warning | #F2B84B | #8F5F00 | rgba(242,184,75,.14) / #FBF0D6 |
| danger | #FF6B6B | #C42B2B | rgba(255,107,107,.14) / #FCE6E6 |
| info | #7DB2E8 | #1F5FA8 | rgba(125,178,232,.14) / #E4EEF9 |
| neutral/paused | #A0A7B2 | #4F5764 | surface-2 |

Warning hue (amber ~42 deg) must stay at least 20 deg away from any app accent: that is why Pitcrew's accent is a
red-orange (hue 18) and not amber, and why it is never used as a status.

### Accents (one per app; 500 = fill for buttons/selection, text-on-dark and text-on-light variants for links)
| App | Mood | Dark accent | Light accent | Fill (button bg, white text, >=4.5:1) |
|---|---|---|---|---|
| Debrief | focused, forensic, calm blue | #5B9BFF | #1D5FD1 | #2F6FE0 |
| Pitcrew | energetic, mechanical, pit-lane orange | #FF7A45 | #BF3A0C | #D2420F |
| Pitwall | technical, control-room violet | #A58BFA | #6D3FD6 | #7546E0 |
| Dyno | lively, vital, magenta | #F063A8 | #B01E6E | #C2287C |
| Spotter | watchful, fresh teal | #2CC4B0 | #0B7A6E | #0E8577 |
| Pacenotes | route-map olive, steady | #8DA74E | #576D07 | #657C1F |
| Sighter | optical plum, precise | #C488CF | #884F92 | #975EA2 |
| Shell Demo (`graphite`, neutral; demo and harness apps only) | neutral, never an app's colour | #A6A8AD | #4F5764 | light #4F5764 (white text); dark #A6A8AD (text #16181C) |

Pacenotes and Sighter (chosen 2026-10-24; replaces the earlier Sighter lime proposal). With seven accents and four status
colours the hue wheel is full: under colour-vision deficiency (Machado 2009, severity 1) only two colour dimensions are
left and no vivid hue stays clearly apart from everything. The two were chosen by CIEDE2000 (smaller of the dark- and
light-scheme text colours), first by distance from the status colours in normal vision (an accent must never read as a
status), then from the other accents, with the deficiency values as a tie-break:

| Pair | Normal | Protan | Deutan | Tritan |
|---|---|---|---|---|
| Pacenotes olive vs success | 16.1 | 9.4 | 10.9 | 16.7 |
| Pacenotes olive vs warning | 23.0 | 1.4 | 4.0 | 32.5 |
| Pacenotes olive vs danger | 51.7 | 11.5 | 3.6 | 39.3 |
| Pacenotes olive vs nearest accent (Spotter) | 25.1 | 21.1 | 26.9 | 17.3 |
| Sighter plum vs info | 25.5 | 4.0 | 4.7 | 46.6 |
| Sighter plum vs Pitwall | 12.3 | 7.1 | 9.3 | 24.2 |
| Sighter plum vs Dyno | 13.9 | 8.0 | 13.6 | 15.9 |

The alternatives measured worse: the earlier lime (#A8D94A / #4D7300) is 0.7 from warning amber for deuteranopes and
4.4 from a green Pacenotes; an orchid Sighter (#CC8CF2 / #A224CC) is 8.6 from Pitwall in normal vision; a brighter green
Pacenotes (#7FC85A / #3B7114) is 10.6 from success. Every yellow-green merges with warning amber under red-green
deficiency, so for Pacenotes (and every app) warning is never colour alone: always the warning icon and its word, and
accent-coloured text is never placed directly beside a warning. Existing pairs with the same limit: Debrief and info
5.4 (normal), Debrief and Pitwall 0.8 (deuteranopia), Pitcrew and danger 8.9 (normal), Spotter and success 2.6
(tritanopia). Accents never meet in one window, and status always carries its icon and word (rule 8 below). The token
tests in `paddock-ui` check both new accents: CIEDE2000 >= 15 from every status colour and >= 12 from every other
accent (normal vision), with the usual contrast targets. `graphite` (2026-10-24) is not an app's: the demo apps
(Paddock Shell Demo) use it so they never look like the app they demonstrate; the same tests hold for it. A neutral
mid-grey fill reads as disabled, so its primary is the dark graphite with white text in light (7.3:1) and inverted in
dark (#A6A8AD fill, #16181C text, 7.5:1), as neutral prominent buttons are; it is the only accent with its own text on
the fill (`fill-dark`, `on-fill-dark` in the token map). Measured by the token tests (CIEDE2000, normal vision):

| Graphite text vs | success | warning | danger | info | nearest accent |
|---|---|---|---|---|---|
| light #4F5764 | 29.4 | 32.5 | 33.5 | 15.2 | Debrief 17.7 |
| dark #A6A8AD | 28.7 | 29.7 | 28.3 | 17.3 | Sighter 21.2 |

The focus ring (2 px graphite, 2 px offset) is 6.7:1 on the light page and 7.3:1 on white surfaces, 8.1:1 on the dark
page and 7.5:1 on dark surface 1. Against the control border it is only 1.4-1.5:1 (both are neutrals), which is why
the ring keeps its 2 px offset: the page colour always sits between the ring and the border.

App icon tiles are their own palette (Spotter: amber tile, teal accent). The tile closest to each new accent that keeps
the family's smallest OKLab distance (`icons/tools/cvd.mjs`: 17.7 normal, 11.6 protan, 13.6 deutan, 10.7 tritan) was
chosen (2026-10-24): Sighter on a lavender tile #A686D6 with a dark glyph (#2D1D43, 5.1:1; white reaches only 3.0:1),
Pacenotes on a bronze-olive tile #6D590F with a white glyph (6.8:1). A plum tile (#975EA2) would have dropped the
family to 10.2 normal and 5.1 deuteranopia against Dyno, an olive tile (#657C1F) to 1.6 protanopia against Pitcrew.
The Paddock mark itself (the umbrella, not an app) uses an asphalt-graphite tile #2B3038 with white ink and carries the seven
app hues as a stripe in its roof; it keeps every family minimum and never stands in for an app (icons/README.md).

Accent rules: primary button, selected nav item (tinted bg 14% + 2 px left or full tint, accent icon), focus ring (2 px
accent, 2 px offset), links, the single highlighted chart series, progress of the app's own primary metric. Not
for badges meaning attention, not for toggles' off state, not for body text. Info (sky) and Debrief blue are near
neighbours: never place an info badge inside accent-selected context without its icon, and Debrief uses the info icon
shape (circle-i) always.

### Contrast targets
Text >= 4.5:1 (AA), large (>=18.66 px bold or 24 px) >= 3:1, aim >= 7:1 for body text in the dense data views (AAA
where it is free). UI components, focus rings, chart marks and meaningful graphics >= 3:1 against adjacent colour
(SC 1.4.11). Focus appearance: 2 px, 3:1 (SC 2.4.11/13). Non-essential decoration is exempt. Provide a High contrast
mode that maps hairline to border-strong and removes translucency (also on Windows "contrast themes" / macOS
Increase Contrast / Reduce Transparency).

### Categorical chart palette (CVD-safe; Okabe-Ito derived, tuned per scheme; 8 max, 5 recommended)
Order matters: adjacent series differ in hue AND lightness. Assign by series identity (stable), not by index.
| # | Name | Dark | Light |
|---|---|---|---|
| 1 | sky blue | #60AEEB | #0C6DBE |
| 2 | orange | #F3AA25 | #C47600 |
| 3 | bluish green | #3DD39D | #087D51 |
| 4 | reddish purple | #D68CC2 | #B04C95 |
| 5 | vermilion | #F07D3A | #BE3108 |
| 6 | periwinkle | #7A70FF | #494FDB |
| 7 | yellow | #E8DC5A | #816A1D |
| 8 | grey | #A2ACB1 | #6F737D |

Sequential ramp (one hue, 6 steps, for heatmaps): from surface-2 to accent-500 in OKLCH lightness steps (dark: light
increases; light: dark increases). Count ramp (`--pd-count-1` to `-5`, fewest to most): five steps an app draws as
area fills where neighbouring areas are often neighbouring steps (Dyno's connections map, 2026-11-04). Use the sequential
ramp for a continuous value read along a legend gradient (a heatmap); use the count ramp when a few named bands must be told
apart area by area. An accent defines it only with measured values (`count-dark`/`count-light` in `$accents`; Dyno has
one). One hue family; lightness carries the order: L* >= 10 per step, lighter with the count in dark and darker in light,
the darkest step at L* >= 12. In normal vision and under protanopia, deuteranopia and tritanopia, neighbours are CIEDE2000 >= 10
and 1.3:1 in luminance apart (the last pair 1.4:1), and every step is CIEDE2000 >= 7 from the warning colour. Step 1 is
3:1 on the page in normal vision only (under the simulations it is 2.6 to 3.5). Markers drawn on the fills use the text
colour with a page-colour halo: CIEDE2000 >= 15 from every step in normal vision; fill or halo 3:1 on every step in every
vision. Never the accent, which sits inside the ramp.
Five fills are still keyed by a second channel: the legend draws each step's marker size on its fill, and the tooltip
names the step. A shade-mix of the accent into the land (Dyno 1.1.0's first map) measured only CIEDE2000 1.1 to 4.5
between neighbours. Diverging: series 1 - neutral - series 2 (never red/green). Event/level colours in
Debrief (fatal/error/warn/info/debug) use the status set + shape, not this palette. Validate with the dataviz skill's
palette validator and a Machado CVD simulation before freezing; adjacent pairs delta-E >= 20 under deuteranopia/protanopia.
Scope of the rule (no 8-colour categorical palette passes all 28 pairs, so the rule says where it must hold). It supersedes the one-line
requirement above for deuteranopia/protanopia: delta-E >= 20
under protanopia, deuteranopia and tritanopia for every **order-adjacent** pair and every **ring-adjacent** pair (a donut closes on
itself: `ringOrder` picks the slot order), and slot 6 is >= 20 from every other slot under protanopia and deuteranopia (slots 1/4 and 2/5 stay weak in any 8-colour palette). A chart with **4 or
more** coloured series must also be keyed without colour (direct labels, or hover isolation with the name in the tooltip), and
series beyond 6 fold into one neutral "Other". Known weak pair: light slot 1 and slot 6 under tritanopia is 11.7 (both blues; rare, and outside the slot 6 rule, which is protan/deutan). `ui/test/tokens/tokens.spec.ts` and `ring.spec.ts` enforce it.

## 5. Elevation and materials (per OS)

- **Layers (4)**: window bg, surface-1 card (no shadow in dark; hairline), surface-3 popover/menu (shadow-2), dialog
  (shadow-3 + scrim). Shadows dark: `0 1px 2px rgba(0,0,0,.4)`, `0 8px 24px rgba(0,0,0,.45)`; light: `0 1px 2px
  rgba(15,20,30,.06), 0 1px 1px rgba(15,20,30,.04)` and `0 8px 24px rgba(15,20,30,.14)`; top inner highlight
  `inset 0 1px 0 rgba(255,255,255,.04)` on dark surface-3.
- **macOS**: vibrancy/NSVisualEffect `sidebar` material behind the sidebar and `popover`/`menu` for tray popups,
  inset traffic lights, `.hudWindow` not used. Content area is opaque. Honour Reduce Transparency. Sidebar items 28 px, selection
  = rounded 6 px tint. Menu-bar extras: a popover 360 px wide max 520 tall, with arrow anchoring; template (monochrome)
  tray icon, never full colour; no more than 5 rows visible without scroll.
- **Windows 11**: Mica for the window (Tauri `windowEffects: mica`), Acrylic only for transient surfaces (flyouts, tray
  popup, context menus); smoke scrim under dialogs; 8 px window corner and 4 px controls are drawn by the OS/Fluent
  conventions: our controls 6 px sit well beside them. Tray flyout 360 wide, anchored above the taskbar, closes on
  light-dismiss; fall back to solid surface-3 when transparency is off (Windows 10).
- **Linux (GNOME-first, also KDE)**: solid surfaces, no compositor effects assumed; follow libadwaita: header bar
  (we use our toolbar) with 12 px card radius is acceptable, but keep paddock 10. Honour dark/light preference and
  accent from `prefers-color-scheme`/portal where available. Tray via StatusNotifier; provide a window fallback because
  GNOME hides tray icons by default.
- All three: if the effect is unavailable, the solid fallback token is identical to the designed solid colour (no
  visual jump).

## 6. Borders and icons

- 1 px hairline; dividers inside cards are hairline not full-contrast; table rows separated by hairline OR zebra, not
  both. Inputs use the control border (3:1), 1 px; focus = accent border plus the family focus ring (a solid 2 px accent outline, 2 px offset, 3:1 or better on every surface: the same ring as every other control, SC 2.4.13). Hover on an input or select moves the border to muted text; hover on a secondary button mixes 7% text colour into its fill, so it changes on every surface. Icons are never smaller than 14 px (a 1.5 px stroke at 12 px merges the "!" and "i" with their frames); the lint in `ui/test/tokens/icon-size.spec.ts` enforces it. Pitwall and the other app accents in dark use a lighter violet (`--pd-accent-control`) for switches and checks beside the deeper primary fill: two tones of one hue is accepted, not a second accent.
  A translucent halo (accent at 35% alpha) measured 1.7 to 2.0:1 and does not count as the focus indicator; use it only as decoration beside the solid ring.
  A selected segmented-control segment is an accent tint with a 1 px accent ring and a 600 label, in both schemes (a raised surface inverts in dark). The fill of an on toggle, checked box or radio is `--pd-accent-control` (3:1 on every surface; in dark it is the accent colour with dark ink, in light the accent fill with white ink).
- Icons: Paddock's own SVG set, 16 px default (20 for nav, 14 inline with 12 px text), 1.5 px stroke on the screen at every size (`vector-effect: non-scaling-stroke`, the same through `<pd-glyph>` and `<mat-icon svgIcon>`), round caps and
  joins, 24 px design grid scaled, dots drawn as filled circles never as strokes, `currentColor` only, optical alignment to cap height. Same metaphor = same icon across
  apps (settings, logs, update, runner, model, process). Filled variant only for the active nav item. Every icon-only
  button has `aria-label` and tooltip (500 ms delay). App icon: rounded square 22% radius with a single-hue gradient
  (accent 400 to 600) and a white glyph; in tray, template mono.

## 7. Charts (ECharts)

- Theme object generated from tokens (one function, shared in `paddock-ui`): font = `--pd-font-sans` (Inter), 11 px axis labels
  tabular, axis text text-subtle, **no axis lines** except baseline, grid lines hairline dashed 2-4, only horizontal.
- **Sparkline**: 24-32 px high, no axes, 1.5 px line, accent or series colour, end-point dot 4 px with value
  label, area optional at 10-14% alpha. Same y-scale across sparklines in one row when comparing, otherwise state
  "peak N" in the caption (Pitcrew does this well).
- **Area gradient**: top 28% alpha to 0 at baseline, linear, one series only. Stacked areas use solid 85% fills with 1 px
  surface-colour separators; no gradients there.
- Line width 1.5 (2 for the hero series), no symbols except on hover and for single points; `connectNulls: false`
  (gaps are honest); `sampling: lttb`; animation 300 ms ease-out on first draw only, none on live updates.
- **Thresholds and annotations**: dashed 1 px line with a right-aligned label ("limit 90%"); event markers on a
  dedicated 14 px lane under the plot, shape-coded (circle, triangle, diamond, square) + legend that is also a toggle;
  tooltips are crosshair-synced, show time first, then series with colour chip, tabular values, max 8 rows.
- **Bars** start at zero, 4 px top radius, gap 25%; **heatmaps** use the sequential ramp with a legend gradient.
  In a **stack**, only the top segment of each bar is rounded (`stackTops` and `stackCorners` in `@decryp7/paddock-ui/chart`,
  the one rule for every app): a corner on every segment notches the joins, one on the last series alone leaves a square top
  where that series is empty. **Touching segments never touch** (user decisions 267 and 269): every stacked segment gets a 1 px
  border in the chart's background colour, ECharts' own `itemStyle` border, as Highcharts draws its stacks (`withStackGap` in
  `@decryp7/paddock-ui/chart`; no custom series). Drawn at a device pixel ratio of 1, palette neighbours a colour-vision deficiency cannot
  tell apart, and antialiased thin segments, merged where they touched. A stack too dense for the border drops it, as Highcharts does:
  pd-chart reads ECharts' layout after each draw and sets, as ECharts options (`stackLayoutPatch`, user decision 278; no pixel
  snapping, no post-draw pass): a whole-pixel `barWidth` from the slot ECharts laid the bars in (the grid's plot, never the host's
  width), at least 1 px under the slot so two categories never touch; the border only where that width keeps 3 device pixels of fill
  inside it (`STACK_GAP_MIN_FILL_DEVICE_PX`), those thin bars keeping their segments apart by colour, measured in every vision. A bar
  centred on a fractional x keeps soft edges at a device pixel ratio of 2 (accepted, decision 278). **Vertical crisping** (user
  decision 279, which partly reverses 278; the sides since the review of ea05e5867): after each draw pd-chart puts every edge of every
  stack segment on a whole device pixel (`crispStacks`, as Highcharts' `crisp`), moving it at most half a device pixel; a 1 px outline
  at a fractional x had split across two columns at ratio 1. With options alone two segments that
  each draw their own edge (Failed on Cancelled, Debrief's Debug on Information) touched, since ECharts gives a segment one border,
  and a 1 px gap or edge laid out between two rows blended into both at half its colour (Debrief's quiet edges read 2.6 to 2.8:1).
  Widths stay ECharts options; a spec against the real library pins the two facts the pass relies on (the drawn rectangle is the
  layout less `min(border, |width|, |height|) / 2`, and `setShape` draws it), so an ECharts upgrade that changes them goes red.
  The drawing surface is its own pixel grid: the browser puts a canvas or an SVG on whole CSS pixels wherever it sits (measured on
  Pitcrew's activity card at a page offset of 658.5: drawn from 659, its 1 px gap one white row at ratio 1, two at ratio 2). Of two edged segments the upper one ends 1 px above
  their boundary. The top segment of a gapped stack draws its surface border above its value, so its fill starts at the value; in a
  stack where some segment has the surface border, a segment without it (edged, or short with its border dropped) is drawn 1 px in on
  each side, so it lines up with the gapped fills (no cap wider than the bar). Screen and export run the same pass (`layOutAndCrisp`). **True heights** (rule
  NEW-stack-top-true, user decision 276): ECharts draws every segment at its true height, so a stack's top is never more than 1 device
  pixel from its value; a segment below the minimum (3 device pixels of fill inside its border at its top and bottom) is drawn without
  that gap border (a series' own edge kept, no wider than half the segment), and read from the tooltip, as Grafana and Kibana draw small values. A series that draws its own edge
  (Failed, Cancelled, Unknown) keeps it; ECharts draws a bar's border inside the bar, so two plain segments are 2 px apart (1 px of
  each), a plain and an edged one 1 px.
- **Patterns have edges** (rule NEW-pattern-has-edge): a mark with a decal is edged in its own colour, 2 px (`withPatternEdge`,
  applied by `outcomeItemStyle` and `withStackGap`); a pattern in the surface colour would otherwise break its outline.
- **Time buckets** (user decision 272): a time bar chart chooses its buckets so every bar is at least 4 px wide at its actual width
  (`maxBucketsForWidth`, `MIN_BAR_PX`), as Kibana's auto interval does: a bar's share of its slot is `BUCKET_BAR_PX` (6 px), so it is
  drawn at least 5 px wide after a whole-pixel width, room for the gap (3 px of fill inside 1 px on each side); a chart with a
  patterned series (Failed, Other) uses `PATTERN_BAR_PX` (9 px: a 2 px edge on each side and 4 px of pattern). The bucket count comes
  from the plot's width (pd-chart's `plotWidth`, ECharts' grid). The title, the accessible name and the tooltip's header name the
  bucket drawn ("per 40 min", "per 3 days"; the tooltip shows the bucket's range). A fixed bucket a user chose
  widens to the next multiple that fits, and the title names the bucket drawn. Exception: Debrief's timeline histogram (SVG paths
  under the timeline, not a pd-chart) keeps 2 px a bucket: it is a density strip read as a shape, with no gap and no stack to
  read bar by bar; its quiet levels' outline is its cue. It also keeps its minimum heights for Warning, Error and Fatal
  (`MIN_SEGMENT` in Debrief's `timeline/histogram.ts`, the one make-small-visible mechanism left outside rule NEW-stack-top-true): the strip
  has no value axis to read a height against, and its point is to show that a single problem happened among thousands of events.
  Approved by the user as an exception: user decision 319.
- **Outcomes** (`outcomeItemStyle`): Succeeded the neutral bar; Failed the danger colour hatched with surface-coloured diagonal stripes
  and edged in the danger colour (without the edge the stripes broke its top edge to 1.1 to 2.8:1 at a device pixel ratio of 2);
  Cancelled a second neutral (1.3:1 from Succeeded) with surface-coloured dots 2 px square, 2 in 6 (`CANCELLED_DECAL`), so grey shade is never the
  only cue (decision 269); Unknown hollow inside a 2 px outline. The legend and the tooltip name each one; each legend key is its
  status's tall look, with its short row (16 by 2 px) between the key and the name (user decision 351), Succeeded's solid; a legend
  that wraps onto a second line moves the plot down (`legendClearancePatch`, at least `LEGEND_CLEARANCE_PX` 4 px clear). **At any
  size** (user decision 328, rule NEW-status-cue-any-size): a segment too short or narrow for its pattern (its edge and one period) is
  its status's short shape, its tall look collapsed to one row at least 2 px tall (`SHORT_ROW_MIN_PX`; at 1 px a row averaged 1.4 to
  2.0:1 at a ratio of 1), never a plain fill: Failed wide cuts (3 px on, 2 off), Cancelled sparse cuts (2 on, 4 off), Unknown a 1 px
  outline, or fine cuts (1 on, 1 off) where even that does not fit; Succeeded stays solid (`OUTCOME_SHORT_CUE`, `shortCueStyle`). The
  names are the rhythm along the row: the row is as tall as its segment, so the same cuts read as dashes, blocks or ticks by height. This replaces decision 320's hollow short Cancelled, which matched
  Unknown's key in all but shade. A short Unknown had been drawn solid in exactly Succeeded's grey. **Checked in the drawing** (user
  decision 344): a short row is one image the bar's own width, starting and ending in ink at the bar's sides (`crispStacks`), never a
  pattern from the canvas origin; a status too short for any cue is raised to the minimum height that shows it; and the layout check
  reads each segment's pixels (`pixelCue`), the surface row between two statuses, and their difference (a shape, or 3:1 in grey).
- **Reference lines**: a target or threshold a reader judges a series against is a dashed 1 px line with its label at the right end
  ("90", "limit 90%"), in a colour at 3:1 on the card, drawn under the bars (a z below the series), as Highcharts' plot lines and
  Grafana's thresholds are: a bar is never covered by it (user decision 277). Dyno's stability score has one at 90. **Every mark line
  and mark area is beneath the data, with no halo** (user decision 329, rule NEW-marks-beneath-data): pd-chart sets them to `MARK_Z`
  and strips any shadow (`marksBeneath`); a mark is told from a bar of its own hue by its dash and its tooltip. Debrief's lifecycle
  lines had a surface-coloured halo that washed out the bars they crossed.
- **Fonts** (user decisions 326 and 330, rule NEW-canvas-after-fonts): every chart canvas waits for the fonts it draws with through
  `chartFontReady` before its first draw; ECharts keeps the layout of its first measure. Charts draw in the family's bundled fonts
  (user decision 354): the shared theme reads `--pd-font-sans` and `--pd-font-mono` through `readPaddockTokens` (`fontFamily`,
  `fontMono`), and an app's chart options name no font of their own. A stack goes through `chartFontStack` (user decision 345), which
  keeps only bundled families up to the first generic one. The font check of every chart view (user decision 350) reads what the
  browser drew: `ctx.font` at each canvas text call and the font of each SVG text, against `document.fonts`, in every app's chart
  views, the flame graph included; since decision 354 every drawn font must start with Inter or JetBrains Mono, both bundled, and the
  page's own text is read too, by the fonts Chromium rendered it with (`CSS.getPlatformFontsForNode`): another font only for glyphs
  the Latin faces lack. Text renders the same face on every OS; the goldens still keep one set per OS for the rasteriser.
- **How charts are checked** (user decision 318, rules NEW-check-tests-promises and NEW-pixel-promise-from-pixels), the common practice
  of charting libraries: **what the layout says exactly is asserted from it**, and **what a chart looks like is a reviewed golden**.
  `chartLayoutProblems` in `@decryp7/paddock-e2e` reads every bar from ECharts' layout and the elements it drew (through the instance
  on `.pd-surface`, per series and grid) and asserts: every bar the data holds is laid out; every bar at least `MIN_BAR_PX` wide;
  every join separated (a gapped segment's surface ring, or 1 px between two edged segments); every stack's top within a device pixel
  of its value (`convertToPixel` of the stack's sum); every segment of a stack showing the same sides; every stack edge on a whole
  device pixel. It fails closed: what it cannot read fails, unless it carries a typed exemption naming the decision that approved it
  (267, 269, 276, 280, 319), listed in the test's annotations. It also reads each status segment's drawn cue and each chart's marks.
  One live control per check must turn it red (no gap, 3 px bars, inflated tops, sides off the grid, one segment narrower, one bar
  hidden; marks above and status cues lost where a view draws them).
  Everything else a chart shows (contrast, the gap's colour, patterns, edges, legends, labels) is its golden: Playwright's
  `toHaveScreenshot` of each chart's drawing surface at device pixel ratios 1 and 2, light and dark (and each theme of an app), with
  no tolerance, beside the spec. A changed picture fails until a reviewer accepts it (ER-23). Goldens hold no machine values (mock
  data, the pinned clock and zone, bundled fonts, animation off). One reviewed set per OS (user decision 327): the gallery's Linux set is
  compared in CI's `ui` job, the macOS sets on the development Mac; elsewhere the golden test is skipped with its reason. Every golden
  step runs through `golden-run.ts` (user decisions 346 and 350), which forces comparison on, refuses `--update-snapshots` and
  `--ignore-snapshots`, counts the comparisons Playwright reports, and is NOT MEASURED, never green, when it compared no picture. Colours are the token tests' (contrast pairs and colour-vision separation). `defineChartChecks` writes an
  app's chart tests from its views. A canvas measures and draws text in the font loaded at that moment: pd-chart loads its chart font
  before ECharts first measures (`chartFontReady`), and a chart drawn on its own canvas redraws when the fonts finish loading.
- **Grids**: the theme sets no layout. A one-grid chart may use `containLabel: true`. A chart with **several grids** states
  each grid's insets and sets `containLabel: false`: each grid's labels would otherwise move its own plot, so panels that
  share a time axis stop lining up and a narrow grid can lose its plot (three times: Debrief's monitor plot, Dyno's
  recorder panels 12 px apart, Pitwall's benchmark plot 0 px wide). The insets hold the widest label: ECharts 6 keeps a
  label that would leave the chart inside it by moving that plot, which breaks the line-up the same way. Grids whose x axes are drawn as one (a shared
  `dataZoom` or a linked axis pointer) have equal left and right edges. `gridLayoutProblems` in
  `@decryp7/paddock-ui/testing` lays an option out with the real ECharts and checks both; every app's spec runs it on each
  of its multi-grid options.
  Donuts/gauges only for a bounded single value (health score); prefer a bar.
- **Other and the quiet levels** (Debrief, 2026-12-03). The folded remainder "Other" is the quietest mark in its chart: a neutral 3:1 on
  the chart surfaces (4.5:1 in a high contrast theme), never louder than a named series, with a cue that is not colour. Bars and flame
  frames carry a diagonal hatch of surface-coloured stripes (2 px in every 5 px), so the stripes differ from the fill by the fill's own
  contrast and about two fifths of Other is the surface; the legend key repeats the hatch. Other's lines are 1 px under the named 2 px
  lines, and where they are drawn each named line gets a halo in the surface colour (a 4 px canvas shadow), so it is never lost in the grey.
  The quiet levels (Verbose, Debug, Information) are pale fills with a 1 px outline in their own neutral (3:1 on the surface it borders,
  never louder than Warning), as Grafana's bars with a fill opacity and a line width; the problem levels are solid. Other and the quiet
  outline are separate tokens. Common practice is a grey Other ordered last (Kibana Lens colours the grouped remainder grey) without a
  pattern; the hatch costs one ECharts decal. A waiver that rests on a cue measures the cue against what it borders (`ui/test/tokens/tokens.spec.ts`, held on `test/chart-mark-surfaces` until it lands).
- Legends: top-left, 12 px, interactive (click toggles), omitted when one series. Titles state the finding or the
  metric + unit + window ("CPU, last 24 h").
- **Empty chart**: keep axes ghosted at 40% opacity, centred message "No data for this period" + next step ("Widen to
  7 days"). **Loading**: skeleton block at final height (no layout shift). **Error**: inline message + Retry.
- **Sunburst** (`pd-sunburst`): hierarchies only; four rings; colour by branch with `ring.ts` (five largest children, the rest neutral); hidden space is
  hatched and not-yet-counted space is dashed, never colour alone; the consumer pairs it with a list or table that carries every value.
- Pass tokens in; re-theme on scheme change without reloading data. Do not use `dataZoom` slider chrome by default:
  use brush on the plot and a "Reset zoom" chip.

## 8. Components

- **Cards/tiles**: surface-1, hairline border, radius 10, padding 16, header = 16 px icon (muted) + 13 px/600 title +
  right-aligned status/controls; hero below; footer detail row. Whole tile is a button if it navigates (chevron on
  hover, focus ring). No nested bordered cards.
- **Tables**: row 32 (Standard), header 28 sticky, 11/12 px uppercase-free muted labels sentence case, numbers
  right-aligned tabular with units in header, first column strong, hover surface-2, selected = accent 12% tint plus
  2 px left bar, truncation with tooltip (a path is cut at segment boundaries and keeps the trailing segments, `…/Debrief/plugins/viewer/plugin-1.bin`, because the shared head is the part rows have in common), row actions appear on hover/focus but remain keyboard reachable (the "..."
  button stays visible in `--pd-row-action-rest`, subtle text at 75% (65% measured 2.75:1 in light), 3:1 or better; 100% text colour on hover, focus and open). Sort affordance visible. Never clip the last column: use sticky action column.
  - **Tree grid** (`pd-table` with `order="source"` and `tree`): for a list the app orders itself as a tree (processes under their parent, connections under their program). The app lists the visible rows in display order and owns the fold state; each row has `aria-level`, `aria-expanded` (null for a leaf) and its place among siblings, and the first cell is indented `--pd-tree-indent` per level. Right unfolds a folded row and on an unfolded one moves to its first child; Left folds an unfolded row, and on a leaf or a folded row goes to its parent. A tree has no filter field (the rows are the app's list). One row action cluster per row shares one tooltip, to the left of the cluster (`PdActionTip`).
- **Toolbars**: 44 px, ghost buttons by default (no border until hover), one primary (filled accent) at the far right,
  groups separated by a 1 px divider, segmented controls for 2-4 mutually exclusive options (time range).
- **Buttons**: primary (accent fill), secondary (surface-2 + border-strong), ghost, danger (danger fill only in
  confirmation dialogs). Disabled: a primary drops its fill and keeps a faint `border-strong` outline with its label in subtle text at 75 % (3:1 or
  better on surface-1 and surface-2), so it never reads as an enabled secondary; other buttons fade to half opacity; the cursor is `not-allowed`. Height is `--pd-button-height`: 32 px in Standard and Comfortable, 28 px Compact (taller than an unlabelled field, `--pd-control-height` 28/32/24; `.pd-field-row` centres a row that mixes them). Max one primary per view region.
- **Popovers/menus**: surface-3, radius 10, shadow-2, 4 px padding, items 28 px radius 6, shortcut right-aligned
  muted, CDK menu for focus management, 120 ms fade+4 px translate.
- **Tray popups**: 360 px wide; header (icon, name, one status pill), the widget area (the user's layout of widgets, below),
  and a footer with one primary "Open <App>" and one "⋯" icon button whose `mat-menu` holds "Customize widgets…",
  "Settings…" and "Quit <App>". A needs-attention notice (the agent stopped, say) is drawn once above the widgets, which keep
  their last values marked stale; the content scrolls past 520 px. 12 px minimum text.
- **Widget area and frame** (`@decryp7/paddock-ui/widgets`, ADR 0035): the area is a grid of the surface's columns (the popup:
  2 equal columns of 159 px, 8 px gap, the popover's 16 px inset); a widget spans 1 (half) or 2 (full). A frame has no border
  inside the bordered popover, one token step instead (`--pd-surface-2` on `--pd-surface-3`), radius 10, padding 8 / 12. In high
  contrast it is outlined in `--pd-border-strong`. The head is a 14 px icon, a 12/500 muted title and an optional right-aligned
  meta ("3 volumes"); a stale reading shows a clock and "Updated 4 min ago" ("As of 14:28" only for a live kind; at half
  width the clock and the short time, with the full wording in the tooltip and the accessible name). The body, by state:
  - **Loading**: the ready template with no value; its parts marked `pdSkeleton` are `--pd-skeleton-raised` blocks with the
    `--pd-skeleton-raised-shine` shimmer (static in reduced motion), so the loading height is the ready height.
  - **Empty**: a 16 px muted `info` icon (never the head's icon again), a 13/600 title that starts with what the person gains, one
    muted line and the next step as a text button. A calm empty that means "all good" (no active alarms) is one real `button` row:
    success icon, text, chevron, named "No active alarms, checked 2 min ago. Open alarms".
  - **Error**: a danger icon, the title in plain words, the cause muted, Retry as a text button; never raw exception text.
  - **Working**: a refresh icon, the title, "phase · progress" (a growing count when the total is unknown), a 4 px bar
    (indeterminate for a count), the last value under it; no timeout.
  - **Stale**: ready, with the clock meta above. A busy source is working or stale, never an error, and an error is never a
    problem of the whole surface (that is the notice).
  A frame or row that opens a page is one real `button` with a chevron; widgets are sections labelled by their titles, in layout
  order.
- **Widget grid** (`pd-widget-grid`, `@decryp7/paddock-ui/widgets`, ADR 0044): the movable, resizable dashboard. It draws the
  arrangement the engine returns for the container's width (12 columns from 840 px, 6 from 560, 1 below) with widgets placed by
  CSS grid lines in `--pd-widget-row` units, each widget a `pd-widget-frame` `card` (fills its cell, head and body clipped to it).
  Outside edit mode it is just the dashboard plus one outlined **Edit layout** button; below 840 px the button is disabled and
  the reason sits under it ("Arranging needs a wider dashboard. Make the window wider or collapse the sidebar.").
  - **Edit mode** (explicit, never always on): a sticky bar "Editing layout" with one muted hint line, **Undo**, **Redo**,
    **Add widget** (outlined) and **Done** (the one primary). Widget bodies are inert and read as inactive: a filled or accent button inside one loses its fill
    and accent (`pd-widget-frame[inert]`), and a card's bottom padding (`--pd-widget-grip-clear`) keeps the corner grip off its last line. Each widget is one tab stop
    (`role="group"`, `aria-roledescription="widget"`, named by its title, described by "6 by 4, position 1 of 15" and the hint);
    its "⋯" button (24 × 24, the next tab stop) lists Move left, right, up, down, to first, to last, Wider, Narrower, Taller,
    Shorter, then Remove, each enabled only when the engine's `moves` says it would change the layout.
  - **Pointer**: press anywhere on a widget and move 4 px to lift it (`--pd-shadow-3`, scale 1.02, `grabbing`); the corner grip
    (two diagonal strokes, 24 × 24) and the right and bottom edge grips (two 1.5 px strokes, 16 px long, 5 px apart, shown on
    hover and focus) resize. The **placeholder** is the snapped target (`--pd-accent-tint` fill, 1.5 px dashed `--pd-accent`
    outline, radius 10; solid 2 px in high contrast); the **snapping guides** are 1 px dashed lines in `--pd-snap-guide` behind the
    widgets along the placeholder's left and right edges; other widgets glide to their previewed places (160 ms,
    `--pd-ease-move`; they jump in reduced motion, and the dragged widget gets no lift scale). A **size chip** ("8 × 6", or
    "Largest size" / "Smallest size") sits in the placeholder while resizing. Escape or a lost pointer cancels; the page
    scrolls within 48 px of its top or bottom edge, at most 16 px a frame.
  - **Keyboard**: arrow keys move one cell (past a blocking neighbour), Shift with arrow keys resizes, Home and End go first
    and last, Delete and Backspace remove, Ctrl or Command Z undoes (with Shift redoes), Escape leaves edit mode. A key the engine
    says would change nothing is not sent; it is said in words ("Alpha can't move left.") under the bar and in a polite live
    region, as is every result ("Alpha moved right, after Bravo. Position 2 of 6."). Focus returns to the moved widget after the
    DOM follows the new reading order.
  - **States**: loading is a skeleton of tiles (`aria-busy`), error says what failed with **Retry**, empty says "Nothing on the
    dashboard yet" with **Add widget**; a refused gesture is always words, never colour alone. The grid shows what the engine
    returns; it holds no layout rules.
- **Chooser** (`pd-widget-chooser`, in the app's Settings): two lists, "Shown in the popup" (n of max) and "Add a widget".
  Each shown row has a drag handle (a 24 × 32 button that is also the keyboard control: Alt or Option with Up, Down, Home and End
  moves the row, focus stays on it and the live region says "Disk space moved to position 1 of 4"), the kind's icon, title and
  summary, its option (a `mat-select` for a volume), Half / Full `mat-button-toggle`s for a kind with two spans and a "⋯" `mat-menu`
  (Move up, down, to top, to bottom with their keys, then Remove). The drop placeholder is the full row (accent tint, dashed accent
  outline); the menu keeps clear of the button's focus ring. Add: "Add" (outlined), the app's "Add volume" for a kind that can be
  placed again, "Added" (check and muted text, not a button) at its count; at the limit the counter says "8 of 8", an info line says
  "The popup holds 8 widgets. Remove one to add another." and every Add is disabled. Reset to defaults is a text button; remove and
  reset show the undo snack bar through the toast area while the engine says `can_undo`. At 880 px and more the real popup is
  previewed beside the lists, with the same area and values. A newer layout is read-only, and a note says why.
- **Dialog windows size to their content** (ADR 0043, WPF's `SizeToContent`): a decision or a form has its contract's width and
  the height of its content, shrinking and growing with it (late content, fonts, density, display scale); a viewer opens at
  least 680 x 560 and only grows; a tool keeps the size it was given and remembers it. A window the user resizes is theirs
  for that opening. Content never sets a height that follows the window (no `vh`, no `100%`, no `flex: 1` on the block axis).
  A decision is one continuous surface: its footer has no divider, and gets one (a hairline shadow, never a border) only while the
  body overflows and scrolls, together with the scroll-edge shadow on the body, so cut-off text never runs into the buttons.
- **Dialogs**: modal for decisions only; title 18, one sentence, primary on the right, cancel left of it; destructive
  dialog names the thing and the consequence ("Delete 3 runners and their folders"); Esc closes, focus returns to the
  trigger. Prefer inline panels or popovers over dialogs.
- **Toasts**: bottom-right, kept clear of the status bar and of the page footer (`--pd-page-footer-safe`, 56 px: a footer up to 56 px
  tall, such as a wizard's Next, is not covered), 360 max, auto-dismiss 5 s (errors persist until dismissed), at most 3 stacked, with Undo
  where the action is reversible; `role=status` (errors `role=alert`).
  **One toast area**: the notification host and the undo toast (a Material snack bar, rule 47) share it. Both are 360 px, bottom right,
  on the same baseline with the same look (surface-3, hairline, shadow); the undo toast is the lowest and the host lifts itself by its
  height (`ToastArea`), so they stack and never overlap at any width. The snack bar is announced by its own polite live region
  (`aria-live="polite"`, the equivalent of `role=status`) and never takes focus; a snack bar shows one at a time, so another one
  replaces the undo toast (the edit stays undoable). Known Material limit: for about 150 ms after it opens, the snack bar's content
  is `aria-hidden` while its buttons are focusable (it moves the content into the live region after that delay); axe's
  `aria-hidden-focus` can flag that window, so tests wait for the live region before running axe.
- **Badges**: 20 px high, 12/500, pill, tint bg + status colour text + 12 px icon + word. Counts in nav: neutral
  surface-3 pill; use status tint only if the count means a problem. Never more than 2 badges in one table cell.
- **Skeletons**: 1.6 s shimmer on surface-2 (static in reduced motion), same geometry as content. On a surface-2 fill (a widget in
  a popover) the raised pair `--pd-skeleton-raised` and `--pd-skeleton-raised-shine` is used, because `--pd-skeleton` is the surface-2
  colour itself.
- **Empty states**: 32 px muted icon, 15/600 title (what is missing), one muted sentence (why / what happens next), one
  button (the next step). **Error states**: icon in danger, what failed in plain words, likely cause, Retry + secondary
  ("Open logs"). Never raw exception text as the headline.
- **Forms**: every field is a Material outline field (`mat-form-field appearance="outline"` with `floatLabel="always"`, rule 47
  and decision D1, 2026-10-28): the label 12/500 sits in the outline's notch and stays there, empty or not. A labelled field is
  `--pd-field-height`, the control height plus 8 px above and below its text row (44 px at the standard density; 40 compact, 48 comfortable), so the
  label never touches the text and the text keeps 8 px from the outline; a textarea has the same padding and grows; a field
  without a label (a toolbar filter) is the control height. Do not mix a labelled field with a field without a label, or a
  labelled field with a 32 px button, in one row unless the row centres its items: use `.pd-field-row` (controls.css; items share
  one vertical centre), and keep fields with a hint or error line in a top-aligned column instead. Helper 12 muted
  under the field, replaced by the error in danger with its icon; validate on blur. Selects are `mat-select`, times
  `mat-timepicker`, a few exclusive choices `mat-button-toggle-group`. Toggles are for immediate effects, checkboxes for form
  submit; group settings by consequence, not by data model. (UI rule 11, "label above the input", is superseded: the label is in the notch.)

### Material controls (rule 47)

The family's control geometry and type are one named section of `scss/_material.scss` (`family-controls:begin` to `:end`), on `body`:
never on `:root` and never copied into a component. A host app's Material theme sits on `html`/`:root` and loses to a descendant's
custom property, and the cdk overlays inherit from `body`. Add a Material control's size, shape or type token there (a spec fails if
one is declared elsewhere in the file); colour tokens stay in the `:root` block (ER-21). A family-section `--mat-*` token set on an app's `:root` or `html` is dead (the `body` block wins): an app tunes sizes through the `--pd-*` tokens (`--pd-button-height`, `--pd-control-height`), which the section reads.
- **One theme.** `@decryp7/paddock-ui/css/material.css` is the whole Material look: Material 3 with density -3, every system and
  component token resolved to `--pd-*`, so theme, accent, contrast and density follow our tokens. An app loads it and carries no
  Material theme of its own. The accent comes from `data-accent` on `<html>`; a `data-accent` on a subtree does not reach Material
  parts (their tokens resolve on `:root`).
- **Behaviour defaults.** `providePaddockMaterial()` (`@decryp7/paddock-ui/material`): every `mat-form-field` is
  `appearance="outline"` with `floatLabel="always"`, the slide toggle has no icon in its handle (`hideIcon`), button toggles show no check mark, and ripples are off. It MUST be provided in every bootstrap: the main window and each dialog window (a window without it shows the minus and check icons). Feedback is the
  state layer (hover, pressed) and the keyboard ring, the same calm response as the rest of the family and nothing to switch
  off for Reduce Motion.
- **State layers.** The bridge itself sets Material's hover, focus and pressed state-layer opacities from `--pd-hover-alpha` (hover and
  keyboard focus) and `--pd-pressed-alpha`, so it never depends on `mat.theme` defining them; without them the opacity is undefined,
  computes to 1 and Material draws an opaque disc. Both are public tokens (0.05 and 0.09, in every theme) and `--pd-hover` and
  `--pd-pressed` are built from them, so a Material control and a family control show the same fill.
- **Buttons are `matButton`:** `filled` = primary (accent fill), `outlined` = secondary (surface-2 + border-strong), `text` =
  ghost, and the class `pd-button-danger` on any of them = danger. `tonal` and `elevated` are bridged only so they never fall back
  to Material's blue; the family does not use them (an app review rejects them).
- **Keyboard focus** is Material's strong indicator in `--pd-focus-ring`: a 2 px solid ring 2 px outside the control, 3:1 on every
  surface (`--pd-focus-width`, 2 px). `e2e/material.spec.ts` tabs through every kind of control and asserts it. **Exception, form
  fields:** the floated label sits on the border, so a ring around the box would cross it; the field's own outline is the ring
  instead, in `--pd-focus-ring` at 3 px (the resting 1 px border is part of it, so 2 px of new pixels change, SC 2.4.13).
- **Measured:** `npm run test:tokens` checks the contrast of every bridged component in both schemes and all accents; the gallery
  page "Material controls" and its e2e check the rendered sizes (28 px rows, 4 px panel padding, 12 px floated label, labelled
  fields 44 px with the label clear of the text and 8 px from text to outline).

## 9. Motion

Durations: micro (hover, press) 100 ms; standard (popover, tab, expand) 160-200 ms; large (page, dialog) 240-280 ms;
exit = 70% of enter. Easing: enter `cubic-bezier(0.2, 0, 0, 1)` (decelerate), exit `cubic-bezier(0.4, 0, 1, 1)`, move
`cubic-bezier(0.3, 0, 0.2, 1)`. Animate only `transform` and `opacity`. Number changes: no count-up on live data;
cross-fade values only on user actions. Respect `prefers-reduced-motion: reduce`: remove translation, scaling and
shimmer, keep opacity fades <= 100 ms and state changes instant; never convey information by motion alone; no
flashing >3/s. Live charts do not animate between ticks.

## 10. Microcopy

Plain, specific, calm, second person only when instructing. Sentence case. Verb + object on buttons ("Register
runner", "Clean now"); never "OK/Submit/Yes". Errors: what happened, why if known, what to do ("Can't reach the Gitea
server. Check the URL in Settings, then Retry."). No exclamation marks, no jokes in errors, no "Oops". Numbers with
units and thousands separators; relative time under 24 h with absolute on hover; "3 min ago" not "3m". Empty states
start with the benefit, not the lack. Pitwall may be slightly technical, Dyno slightly warmer, Debrief terse, Pitcrew
operational, Spotter concise.

"Label: value" pairs (a status chip's "Log store: stopped", a fact list's "Version: 1.2") use a lower-case value unless it is a
proper noun or a name; the label starts the sentence, the value continues it.

## 11. Native-feel rules (Debrief ADR 0028 for the whole Paddock family)

App shell is `user-select: none`, default cursor on non-links, no browser context menu/keys/zoom/drag, selectable
content opts in (`.selectable`: logs, values, errors); OS-native window controls and title bar behaviour; platform
shortcuts (Cmd on macOS, Ctrl elsewhere) with menu-bar accelerators; double-click titlebar zoom; system accent for focus
only if the user opts in (we keep the app accent); scrollbars overlay/thin (8 px, hover 12) matching the OS; honour OS
text scaling, Reduce Motion, Reduce Transparency, High Contrast; dragging files in opens them; drop targets are visibly
highlighted; no hover-only functionality (keyboard and touch parity).

## 12. Per-app identity

Shared: neutrals, status, radii, type, icons, components. Distinct: accent, app icon gradient, one signature
element, mood.
- **Debrief** (cobalt): forensic precision; highest density; mono for data; signature = the timeline (shape-coded markers,
  crash band). Calm: tinted surfaces, no brand colour fill except Run/Search.
- **Pitcrew** (pit orange): operational control; medium density; signature = runner cards with live job timer and
  state-bordered tiles (only the failing card gets a danger border).
- **Pitwall** (violet): control room; signature = the approval banner with pairing code and the VRAM stacked bar; chat in the
  Playground is the only comfortable-density screen.
- **Dyno** (magenta): vital signs; most visual; signature = health ring and sparkline tiles; neutral bars, accent only for the
  hero metric; threshold colours (success/warning/danger) on bars only when crossed.
- **Spotter** (teal): watchful, quiet; signature = a "pulse" row per watched item (last checked, changed dot) and a
  change-diff view; mostly lists and timelines, so lowest chart density, highest typographic quality. Direction: a
  feed-style home (Today: what changed), grouped by watcher; change items show a before/after diff chip, severity
  (breaking / notable / info) via status colours; tray popup lists 5 latest changes with "Mark all seen"; empty state
  "Nothing changed since 09:12. Next check in 14 min".

## 13. Polish checklist (apply per screen, in both schemes, at 1280x800 and 1920x1080)

Hierarchy
1. One hero per card; hero 28/600 tabular, label 12 muted. Page title 18/600 + one muted subtitle line.
2. At most one filled accent button per region; others secondary/ghost.
3. No saturated colour unless it means something; normal state is neutral.
Layout
4. 4 px grid; gaps 16; baseline-aligned numbers; no card with big dead space (> 24 px empty): stretch content or shrink card.
5. No nested borders; border XOR shadow; radius scale only (6/10/14).
6. Tables: right-aligned tabular numbers, units in headers, no clipped last column, no 3-line wraps, sticky header.
Colour
7. Tokens only; text >= 4.5:1 (check muted/subtle text and disabled), UI parts >= 3:1; light theme has its own tuned tints (not inverted dark).
8. Status = icon + word + colour; accent never used as status.
9. Charts use the Paddock palette in stable order; no red/green pairs.
Charts
10. Titles name metric, unit, window; legends interactive; direct labels for <=3 series, from 4 series a non-colour key too (hover isolation with the name in the tooltip, `pd-chart` does it); axes tabular 11 px; gridlines hairline.
11. Empty, loading, error states present for every chart.
12. Event markers shape-coded; thresholds dashed + labelled.
Components
13. Every data view: skeleton, empty (with next step), error (with Retry).
14. Icon-only buttons have aria-label + tooltip; icons from the set, 16 px, 1.5 stroke.
15. Dialogs only for decisions; destructive names consequence; Esc/focus return.
16. Badges <= 2 per cell; nav counts neutral unless problem.
Interaction
17. Focus ring visible on every control (2 px accent, 2 offset); full keyboard path; hit targets >= 24 px.
18. Hover/pressed/disabled/selected states defined; hover actions also reachable by keyboard.
19. Motion: 100/200/260 ms, transform+opacity only, reduced-motion path.
Content
20. Sentence case, verb+object buttons, errors = what/why/next; units and tabular numbers; no truncation without tooltip.
Platform
21. Native-feel (ADR 0028) behaviours hold; materials fall back solid; tray popup 360 wide with template icon.
22. Screenshots in light and dark reviewed at 100% zoom before commit; axe clean.

## Sources
- WCAG 2.2 Understanding 1.4.11 Non-text contrast (fetched): https://www.w3.org/WAI/WCAG22/Understanding/non-text-contrast.html
- WCAG 2.2 Target Size (Minimum) 2.5.8, Focus Appearance 2.4.13 [k]: https://www.w3.org/TR/WCAG22/
- Microsoft, Materials used in Windows apps (fetched; Mica for base, Acrylic only transient, Smoke for modals): https://learn.microsoft.com/en-us/windows/apps/design/signature-experiences/materials
- Fluent 2 Material / Geometry (radius 4/8 convention, secondary): https://fluent2.microsoft.design/material
- Linear, "How we redesigned the Linear UI" (fetched; LCH theme generation from base/accent/contrast, reduced noise, Inter): https://linear.app/now/how-we-redesigned-the-linear-ui
- Apple HIG Materials and Typography [k; page text not retrievable]: https://developer.apple.com/design/human-interface-guidelines/materials , https://developer.apple.com/design/human-interface-guidelines/typography , menu bar extras / popovers pages
- GNOME HIG [k; fetch 404]: https://developer.gnome.org/hig/
- Okabe and Ito, Color Universal Design [k]: https://jfly.uni-koeln.de/color/
- Tufte, The Visual Display of Quantitative Information (data-ink, small multiples, sparklines) [k]
- Datawrapper Academy / Observable Plot guidance on colour and annotation [k]: https://blog.datawrapper.de/ , https://observablehq.com/plot/
- Apache ECharts handbook (themes, dataset, sampling, accessibility `aria`) [k]: https://echarts.apache.org/handbook/
- Material Design motion (duration/easing ranges) [k]: https://m3.material.io/styles/motion
- Product references studied from knowledge, not fetched: Linear, Raycast, Arc, 1Password 8, Things 3, iStat Menus, Stats, CleanMyMac, Grafana, Datadog.
