# Amendment to ADR 0022 section 3.3 (2026-12-20): the job that publishes `./dev` compiles nothing

- Status: Proposed 2026-12-20.
- Amends: section 3.3, "Publishing": each runner built the tool and uploaded it in one step.

## Why

`dev-tool.yml` gave `DEV_TOOL_PUBLISH_TOKEN` to the step that ran `cargo build`. A build script of any dependency could read the token from
its own environment, and the token can write the `./dev` binary that every CI job downloads and runs. Found by reading, not by an incident.

## What changes

- `build` (Linux, Windows) and `build-macos` name the file and its hash before anything is compiled, build the tool without the write
  token, hand the file over as an artifact and its SHA-256 as a job output.
- `publish` is one Linux job with the token in one step. It checks out the script, fetches the artifacts, checks each against its
  job's output (form of the line, one plain file, SHA-256) and uploads. It builds, installs and starts nothing.
- The modes are `dev-tool-publish.sh --plan`, `--build` and `--upload`; the first two refuse to run when the write token is set.

## What it does not do

A build script can still change the binary it is part of, and then the SHA-256 describes the changed file. Pinned versions, the lock file
and the 7-day wait for new versions are what stands against that. What it can no longer do is write another hash, another target or a later
version, or take the token away with it.

## Enforced by

`tools/paddock-dev/tests/it/dev_tool_workflow.rs` (one job holds the token, and only the known steps are in it) and `dev_tool_publish.rs` (what is
refused before the upload). Both run in the paddock-dev job of ci.yml.
