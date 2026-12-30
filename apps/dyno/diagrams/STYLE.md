# Diagram style

Dyno's diagrams follow the suite spec in the Paddock repo: [`diagrams/STYLE.md`](https://dev.decryptology.net/decryp7/paddock/src/branch/main/diagrams/STYLE.md)
(roles, type, grid, connectors, size limits, export). Change the `.drawio` file in draw.io, then export
it from `apps/dyno` with `bash ../../diagrams/scripts/export-diagrams.sh "$PWD/diagrams" "$PWD/diagrams" [name…]`: `svg/<name>.svg` (transparent, theme-aware
`light-dark()`) plus 2x review PNGs in `png/` (git-ignored, not committed). The programs that once drew them went with the web apps (roadmap 1706; last at commit `d4a3f7b985`).
`dyno-overview.svg` is a hand-written SVG, theme-aware through `prefers-color-scheme`.

## Dyno's colours

Light / dark, stroke on fill. Dyno's accent is magenta; everything else is neutral so the accent reads as "this app".

| Role | Colours | Use here |
|---|---|---|
| Own container (accent) | #B01E6E on #F7E9F1 / #F063A8 on #382332 | the app shell, agent and its modules, adapters, states, use cases, classes |
| Pure core | #007A5E on #E5F3EF / #2EC4A0 | `dyno-core` and its modules, enumerations |
| UI | #4C5BD4 on #ECEEFB / #8FA3FF | the Angular UI |
| Plugin | #0072B2 on #E5F1F7 / #56B4E9 | plugins (the kit's #B0508A is within 30 degrees of the magenta accent, so Dyno takes the next free chart colour) |
| Process / OS / data | #565E6B on #F0F2F5 / #A0A7B2 | people, operating system, data folder, `dyno-bench` |
| External | #6B7380 dashed | release host, sister apps |

Rules that matter most here: planned work keeps its role's colour, dashed on white with a "planned" tag (the Debrief and Pitwall
links, the Explain this use case); a diagram has at most 12 edges and fits 1600 x 1200 (sequences 1800 tall), so the
large ones are split (agent in two, deployment per OS, use cases in three, domain model in three); labels are at most three words
and sit beside their line; protocols go in the node text, not on the line.

The footer reads "Dyno · updated YYYY-MM-DD". Change the date when a diagram changes.
