How tests/fixtures/check/units/*.json and recorded/frozen-real-tree.json were made (pair P3, 2026-11-19). The JavaScript modules of the 12
checks exist only in commit 984fa453b and before, so these scripts run from a checkout (or `git archive`) of that commit, with this
repository's node_modules linked in:

  1. HARVEST_OUT=out.jsonl NODE_OPTIONS="--import file://<here>/register.mjs" \
       node --test conformance/test/c39-*.test.mjs ... (the 12 test files)       register.mjs + hooks.mjs wrap the detection
                                                                                 functions and runChecks and log every input
  2. node convert.mjs <checkout> units.json                                      one-file trees, the JS answer for each
  3. node freeze.mjs <current repo> <checkout at 984fa453b> list.json out.json   the frozen real-tree copy and its JS answer
  4. node redact.mjs real-tree.json                                              token-shaped test strings out of the frozen tree
                                                                                 (freeze.mjs applies the same redaction; added 2026-11-20
                                                                                 after gitleaks flagged heavy's invented tokens in CI run 8346)

The answers in `result` can be re-recorded from the Rust host with PADDOCK_GOLDEN_BLESS=1 (refused in CI): a reviewed edit, never by hand.
These scripts are kept so the inputs can be re-harvested; they are not run by any gate.

How tests/fixtures/check/ui-scans-tree.json was made (WP-14, 2026-12-12: C33, C43, C45, C48, C50, C51, C61, C136, C137, C138, C156). From a
checkout of d08b5a8a9 (the port's base, where the JavaScript modules still exist), with node_modules linked in:

  node freeze-ui-scans.mjs <checkout> ui-scans-tree.json

It runs the JavaScript host over the root (as `paddock`) and over each app (as `apps/<app>`), keeps the files of HEAD's tree those
checks read (each file once, by repository path: every file with one of a check's tokens, and for the checks that judge each file alone
the files the real run reported or that carry the check's waiver), redacts token-shaped strings (redact.mjs) and masks host names by
class (C186), runs the host again over the frozen copy and refuses to write unless every run's answer equals the real-tree one.
tests/it/check_ui_scans_frozen.rs holds the Rust checks to it.

How tests/fixtures/check/repo-doc-tree.json was made (WP-13, 2026-12-12: C06, C114, C116, C117, C167, C172). From a checkout of
bd9b8950f (the port's base, where the JavaScript modules still exist), running the script from this folder of a newer checkout:

  node freeze-repo-doc-scans.mjs <checkout at bd9b8950f> repo-doc-tree.json

It runs the JavaScript host over the root as `paddock`, keeps the files of HEAD's tree those checks read (the workflows, the scripts a
workflow that passes a signing key names, the composite actions, the contracts, the Cargo workspaces and nextest configs, the generator registry, the generated files no entry
covers, one file per `outputs` glob, and the local gate code that names a container or VM tool; a lockfile's text is never read, so it is
kept empty), redacts token-shaped strings (redact.mjs) and masks host names by class (C186), at the same length. It then
makes the frozen copy a git checkout (C114 and C116 list the files through git), runs the host again and refuses to write unless the
answer equals the real-tree one. tests/it/check_repo_doc_scans_frozen.rs holds the Rust checks to it.
