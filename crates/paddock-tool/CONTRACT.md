# The tool contract, version 1.0

The single source for how `devkit`, `./dev`, `heavy`, `wiki` and a project's plugins talk to each other (ADR 0022 G.4). The code is
`paddock-tool`; `tests/it/contract.rs` runs a `report` and a `wrapper` plugin against it. Nothing here needs a language: a plugin is a
compiled executable (G.4: never a script run through an interpreter), and the contract is argv, environment, one JSON object and an exit code.

## Discovery

In order, the first match wins: built-in commands; `[commands]` of `devkit.toml`; an executable `devkit-<name>` on `PATH`. A built-in
cannot be shadowed. `help` lists all three kinds and where each came from. A missing plugin is an error that names the install step;
the tool never installs one and fetches nothing at run time.

## Invocation

`devkit foo <args>` runs the plugin with `<args>` unchanged and these variables set. `CI` and the runner's variables pass through (ER-47).

| Variable | Meaning |
|---|---|
| `DEVKIT_CONTRACT` | the contract the host speaks, `1.0` |
| `DEVKIT_RUN_ID` | the correlation id; a caller's value is reused |
| `DEVKIT_LOG_LEVEL` | the terminal level |
| `DEVKIT_LOG_DIR` | the log folder, when set |
| `DEVKIT_JSON` | `1` when standard output is one JSON object, else `0` |
| `DEVKIT_ROOT` | the project root |
| `DEVKIT_CONFIG` | the config file, when there is one |
| `DEVKIT_MASK` | names (comma separated) of variables whose values are never printed |

## Classes

A command is declared `report` (the default) or `wrapper`.

- **report**: with `DEVKIT_JSON=1` standard output is exactly one JSON object in `paddock-cli`'s `Report` shape (`ok`, the data; on
  failure `ok: false`, `error`, `hint`, `exit`). Notes and progress go to standard error. Anything else on standard output in JSON mode
  breaks the contract, and the host reports it.
- **wrapper** (`heavy`, `devkit run`): runs a child for the caller, streams the child's output as it comes (standard output stays the
  child's) and passes the child's exit code through unchanged. Its own JSON report goes to standard error, and only with `--json` or
  `DEVKIT_JSON=1`. Its own failures use the exit codes and the `CliError` text on standard error.

## Exit codes

`paddock-cli`'s `Exit` (0 ok, 1 failure, 2 usage, 3 not running, 4 refused, 5 findings, 6 not measured, 7 check broken, 130 interrupted).
A plugin that ends with another number is reported as a failure with the decoded code: `128 + n` is signal `n`, 126 and 127 are the
shell's "cannot run" and "not found", the rest is printed in decimal and hex.

## Versions

A configured plugin declares `contract = "1.0"`. Two sides are compatible when the majors are equal and the plugin's minor is at most
the host's (the rule of `paddock_ipc`'s protocol version). A different major is refused before the plugin runs, with a message that says
which side to update. A `PATH` plugin checks `DEVKIT_CONTRACT` itself; `paddock_tool::contract::plugin_check` does it for a plugin
written with the crate. A plugin run by hand, with no `DEVKIT_CONTRACT`, is accepted.

## In CI

Every failure prints exactly one `::error::` line, the cause then `Next step:`. Gitea Actions ignores annotations, so a finding with a
file and line is also a plain `path:line: message` line. The values of `DEVKIT_MASK` variables are hidden in every line, and `::add-mask::`
lines ask the runner to hide them too. On a failure the tail of the log (200 lines) goes in a collapsed `::group::`.
