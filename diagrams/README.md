# Diagram kit

The shared way to draw Debrief, Pitcrew, Pitwall, Dyno and Spotter diagrams. The rules are in [STYLE.md](STYLE.md).

| Path | What |
|---|---|
| `STYLE.md` | the spec: roles, colours per app, type, grid, connectors, sizes, export |
| `paddock.xml` | draw.io shape library: person, own container, core, UI, plugin, process, external, planned, groups, note, legend, title block, sequence parts, state, class box, edges |
| `templates/` | one starting `.drawio` per kind: `c4-context`, `c4-containers`, `sequence`, `state`, `class`, `deployment`, `flow` |
| `scripts/export-diagrams.sh` | canonical export to theme-aware SVG and 2x PNG; apps copy it unchanged |

## Start a new diagram

1. Copy the template of the kind you need into the app's `docs/diagrams/`.
2. Open it in draw.io, set the app's colours ([STYLE.md](STYLE.md), "Per-app roles") and edit. Keep the 8 px grid on, the labels beside the lines and the canvas inside the size limit.
3. Export: `scripts/export-diagrams.sh` (copy it from `diagrams/scripts/` once into the app's `scripts/`).
4. Look at the PNG and a dark render before you commit.
5. Never edit an exported SVG by hand (ER-40). CI re-exports every `.drawio` with the pinned draw.io (`ci-image/Dockerfile`,
   `DRAWIO_VERSION`) and fails on a difference: `./dev svg-drift` runs the same check where draw.io is installed
   (`DRAWIO=<path>` to point at it). It ignores what depends on the host's fonts (the fallback text's wrapping, up to 12 px of root size and a sideways
   shift of the whole drawing) and nothing else; `tools/paddock-dev/src/svg_drift.rs` lists exactly what it normalises. A SVG is expected at `<dir>/svg/<name>.svg`, or where `EXPORT_DIRS` in that file says (Sighter's);
   a source whose SVG is nowhere fails as "not measured".

## Load the shape library

In draw.io: File ▸ Open Library from ▸ URL, then paste
`https://dev.decryptology.net/decryp7/paddock/raw/branch/main/diagrams/paddock.xml`
(or File ▸ Open Library from ▸ Device and pick the downloaded file). The shapes use the kit's teal placeholder accent; change it
to the app's colours.

## Change the kit

Edit `paddock.xml` and `templates/*.drawio` in draw.io, export the templates and look at every one. The programs that once made them, the
overviews and the apps' diagrams (`diagrams/tools/`, `apps/*/docs/diagrams/src/`) went with the web apps (roadmap 1706). They are at commit
`d4a3f7b985`; a diagram looked at in draw.io shows everything they knew but the check that a name in a diagram exists in the code.
