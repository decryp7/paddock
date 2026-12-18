# 0129. Dev kit settings: one typed reader in `devkit-settings`, and a `.devkit/` folder

- Status: **Accepted** (user, 2026-12-18, decisions 689, 726, 739, 741, 746, 748, 749, 751 and 760 (c), as far as they concern
  settings; written for decision 760 (a)). The plan behind it is `review/toml-inventory-2026-12-18.md` revision 2, approved by its
  independent reviewer the same day.
- Enforcing checks (ER-6):
  - related, on main; extended by CB4 and ID1: C116 generator registry (JS; Rust port held on `feat/conformance-wp16-b2`), C173 tooling
    files, C186 server and repository literals, `check/baseline.rs` (shrink-only lists against the merge base). None of them enforces
    this decision yet;
  - not built yet: an old reader meets a raised `min_devkit` plus an unknown key and prints the version line, not "unknown key" (package SR1);
  - not built yet: `gen check` fails on a renamed field whose schema and reference page were not regenerated (SR2);
  - not built yet: a planted hand-written `x.json` is red and a generated one green (CB4, C116's other half or C173);
  - not built yet: a source test bans the old `PADDOCK_*` kit names outside a short Paddock-only list (R1);
  - not built yet: C186 extended to workflow paths, server, repository and ref literals; a scratch repository with another `origin` plans
    with no `paddock` string reached (ID1).
- Upkeep: the Decision is not edited after acceptance; the status, pointer lines and Enforcing checks list are updated in place. A change
  of the decision comes as an amendment in [amendments/](amendments/) or a superseding ADR, in the same change (C198 checks it).
- Related: ADR [0022](0022-rust-developer-and-ci-tool.md) (the Rust tool), [0059](0059-installer-glue-as-declarations.md) (per-machine.json, which the plan moves to TOML),
  [0128](0128-ci-is-a-dynamic-workflow-the-planner-decides-units-order-shards-and-stages.md) (`plan.toml`), ER-22, ER-33, ER-40, ER-62.
- Evidence heads (ADR 0091), read 2026-12-18: `origin/main` = `3e847a782d86ec645d66bb1ac291f512bbb5b94a`. The plan read
  `ci/fair-share` `a6ad0ff6c1`, `ci/installers-release-prep-only` `c7407a3d94`, `feat/devkit-binary` `fd58a3e65c` and
  `feat/devkit-release` `c1ab3a727d` (file lists only). No claim here is about released code.

## Context

The inventory on `3e847a782d` found 36 hand-written JSON files that people edit, 25 hand parsers of our own TOML registers, 144 declared
`PADDOCK_*` variables, seven places that say where a check runs, and server, repository and API strings written into code. A parse error is
often turned into "nothing declared" (`.ok()?`). A new key in `docs/ci-rule54.toml` made older tool binaries refuse the file with
"unknown key" (trigger of 739). The dev kit is meant to serve other repositories too (725), so names and paths must not be Paddock's.

## Decision

1. **Format** (689): TOML for lists people write; JSON for what programs produce or exchange, and what outside tools require. New lists
   are TOML. 36 files convert, 7 are deleted (746).
2. **One library crate, `crates/devkit-settings`** (748, 751): it takes over `paddock-ci-config/src/settings/` and owns the file layer
   (typed structs, unknown keys fail, `file:line:column` errors with a next step), the variable layer and one resolver. A library, so other
   crates (throttle, approvals) read the same way.
3. **Generated docs** (748): every struct derives a JSON schema; one generator writes `.devkit/schema/*.schema.json`, one reference page
   and one root `.taplo.toml` mapping globs to schemas. `gen check` catches drift.
4. **`devkit settings json <file.toml> [--rev <commit>]`** (749, 751 N2): a permanent, generic command. A file of a known kind is fully
   checked, then printed. Any other TOML is converted as it stands. The output is
   `{"$devkit": {"checked": true|false, ...}, "value": {...}}`, so "unchecked" cannot be missed. `--rev` reads a past commit's file.
   CI uses it to turn `plan.toml` into job outputs (ADR 0128). No `yq` or `taplo` dependency.
5. **One `min_devkit` per repository** (748 C, replaces per-file 739) in `.devkit/repo.toml`, read in a lenient first pass before any
   strict read. An older kit stops with one line: "this repository needs devkit 0.4 or newer; run devkit setup". Unknown keys still fail.
   The kit is versioned with SemVer and a changelog from its first release (760 (c)).
6. **Where files live** (748 B): files whose form the kit owns go in `.devkit/`; registers only this repository has stay beside their
   code. Where each check runs is one table, `.devkit/checks.toml`, with a closed set of places (741).
7. **Machine settings** (726): one TOML file per machine (for example `~/.config/devkit/settings.toml`). Precedence: flag, then
   environment variable, then the machine file, then repository defaults. Secrets live in a separate 0600 file or the OS keychain and are
   never logged.
8. **Identity from `origin`** (748 D, 751 P2s): host and `owner/name` come from the git `origin` remote. Only the CI provider is declared;
   workflow folders derive from it. In CI the default branch comes from the provider's event or API; locally from `origin/HEAD`. One CI
   adapter behind the CI client.
9. **The name is devkit** (748 E): `.devkit/`, `DEVKIT_*` (no alias for the old names), `devkit.toml` for a project's contract. The contract
   gets its new name in the same commit as its TOML conversion (751 N1). Identity branches run before the conformance port's check groups
   (751 N3).
10. **Also decided** (689, 741, 746, 748):
   - the conversion is complete, with the JavaScript readers ported to Rust; a guard blocks new hand-written JSON (689); the
     contract's JavaScript readers convert only after their port (737, 748);
   - `mise.toml` owns program versions, and the prerequisites register has one entry "programs from mise" (689);
   - 121 fixed tool numbers become measured values (746; the clocks among them are ADR 0131's);
   - job time limits stay in YAML, Tauri capability files stay JSON, product crates are out of scope, retention ages stay code as one
     shared constant per kind, and the nine `nextest.toml` files are generated from one source after 3b (746);
   - string constants (server, repository, refs, workflow paths, CI API) are inventoried and derived or declared once (748);
   - the visibility work adds per-check numbers per place (time, catches, flakiness), so moving a check is decided from data (741).

## Alternatives

| Option | Cost | Why not |
|---|---|---|
| A `settings/` folder (746) | same work | says nothing about which tool reads it; can collide in another repository; replaced by 748 B |
| `min_devkit` in each file (739) | a test that every file carries it | many owners of one value; replaced by 748 C |
| `plan.json` instead of `plan.toml` (review's recommendation A) | less: no converter | the user prefers TOML (748 A); with `devkit settings json` it is one TOML file, one converter, nothing written twice (749) |
| Keep the 25 hand parsers | none now | silent "nothing declared", no `file:line`, no schema |
| Chosen | about 17.75 agent-days of new work outside 3b and the conformance port (plan §7, estimate) | |

## Common practice

From the reviewed plan, not re-checked unless a date is given:
- mise `min_version`: "Older mise releases stop with an error and print upgrade instructions"
  ([docs](https://mise.jdx.dev/configuration.html), read 2026-12-18). Also Terraform `required_version`, pre-commit
  `minimum_pre_commit_version`, Cargo `rust-version` (from knowledge).
- Tools keep their settings in a folder named after the tool: `.cargo/`, `.github/`, `.moon/` (from knowledge).
- Cargo and serde reject unknown fields with `deny_unknown_fields` and report spans (from knowledge).
- Flag over environment over config file is git's and mise's order (from knowledge; mise's page gives the file order).

## Consequences

- One reader, one message form, one place to add a key. Editors check settings as people type.
- About 85 variables are renamed at once on machines and runners, with no alias; the runner changes land in the same landing.
- A shrink-only list read at the merge base is parsed in the base's format, so a conversion shows zero growth (plan §3.4).
- Old commits older than a file's conversion are refused with one line naming the conversion commit.

## Planned branches

In the plan's order (packages of about a day each): SR1 (the crate, `min_devkit`, `devkit settings json`), SR2 (schemas), B4b
(`plan.toml`), R1 (kit names), P1 (`.devkit/checks.toml`), ID1 and ID2 (identity, CI adapter), CB1 to CB5 (registers onto the crate, moves,
contracts as `devkit.toml` after the conformance port, lists as TOML, one copy of each shared setting), DK1 (machine file), DK3 (disk
budgets). Branch names are given when each starts.
