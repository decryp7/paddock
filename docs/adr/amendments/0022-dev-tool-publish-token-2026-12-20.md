# Amendment to ADR 0022 section 3.3 (2026-12-20): the job that publishes `./dev` compiles nothing

- Status: Accepted (user, 28 December 2026). Proposed 2026-12-20.
- Amends: section 3.3, "Publishing": each runner built the tool and uploaded it in one step.

## Why

`dev-tool.yml` gave `DEV_TOOL_PUBLISH_TOKEN` to the step that ran `cargo build`. A build script of any dependency could read the token from
its own environment, and the token can write the `./dev` binary that every CI job downloads and runs. Found by reading, not by an incident.

## What changes

- `build` (Linux, Windows) and `build-macos` name the file and its hash before anything is compiled, build the tool without the write
  token, hand the file over as an artifact and its SHA-256 as a job output.
- `publish` is one Linux job in a container of the CI image, with the token in one step, the upload. It checks out the scripts, receives the files, checks each against its
  job's output (form of the line, the file name fixed for that system, SHA-256) and uploads. It builds and installs nothing, and starts
  nothing it received. One bad file or failed upload does not keep the others back; the job is red.
- It receives files with `conformance/ci/receive-artifacts.mjs`, not with a download action: the pinned action lets an archive's entry or an
  artifact's name replace any file of the job, the upload script included. The script takes named entries to paths the workflow writes.
  The job's own artifact token goes to the runner's results server and to Gitea only; one 307 from the first to the second is followed.
- The modes are `dev-tool-publish.sh --plan`, `--build` and `--upload`; the first two refuse to run when the write token is set.

## What the comparison proves, and what it does not

It proves that the uploaded file is the one the build job named. The build scripts of that job no longer see the write token.

It does not prove that the file is honest:

- A build script can change the binary it is part of, and the output line with it: hash, file and SHA-256 then agree. The file is stored
  under whatever input hash the job names, so a hostile build job can also fill a hash that belongs to other inputs. Only the file name is
  fixed. A complete entry is not replaced.
- The build reads the Actions cache of main's scope and, on Windows and macOS, the host's own toolchain. Whoever can change one of them
  changes the binary.

- The build takes compile results from the shared compile cache, the runner's folder and the S3 store. Every Linux job can write to the folder, so
  a hostile job could leave a false result there that ends up in the binary. Release and tag builds read the same folder, without the S3 store.
  This way in is open; building both without the shared cache closes it.
- `publish` is not alone on its machine. Its container separates it from what earlier jobs left in the runner's own environment, not from a job
  that controls Docker: our Linux runner mounts the Docker socket into the job container, writable, and the job is root (measured 2026-12-20, run
  11162). Such a job can read what `publish` holds or put another image under the tag we name. Pinning the image by digest closes only the second.
  The remedy is the runner's setting `container.docker_host: "-"`, which mounts no socket. Until it is set and measured, the way to the write token is
  narrower, not shut. The same holds for `publish.yml`'s publish job, which holds the registry password and a token that may push.
- The CI tier, a second store that only landing runs write (ADR 0126), still gets its file from the job that compiles it: `dev-tool-prebuild` in
  `ci.yml` builds `./dev` on the Windows machine and then holds that store's write token in a later step. A process a build script leaves behind could
  read it. An upload job of its own, as here, closes this.

What stands against that are pinned versions, the lock file and the 7-day wait for new versions, as before.

Accepted: `publish` waits for the Mac leg, so a busy Mac delays the other two files. Until then CI jobs build the tool themselves.

## Enforced by

`tools/paddock-dev/tests/it/dev_tool_workflow.rs` (one step holds the token, only the known steps are in its job, and no
other workflow or shared action names it), `dev_tool_publish.rs` (what is
refused before the upload) and `workflow_steps.rs` (no new step unpacks an artifact with a download action, and every job that may be Linux names its container) in the paddock-dev job of ci.yml;
`conformance/test/receive-artifacts.test.mjs` in its conformance job.
