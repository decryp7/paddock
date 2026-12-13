# devkit

The generic developer tools of the Paddock family in one binary (ADR 0022 G.3, plan WP-D2). Its own Cargo workspace and lockfile;
the thin program over `crates/paddock-tool`, whose contract is `crates/paddock-tool/CONTRACT.md`. Today: `devkit version` and
`devkit help` (built-in commands, the project's `devkit.toml` plugins and `devkit-<name>` binaries on `PATH`, each with where it came from).
The commands arrive with WP-D3. Nothing in this tool reads a Paddock path: its inputs are flags, `devkit.toml` and the packs it names.

Input hash: `inputs.txt` (git's hash over those paths plus the compiler), as for `./dev` and `throttle`.
