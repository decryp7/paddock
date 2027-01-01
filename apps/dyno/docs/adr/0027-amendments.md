# ADR 0027 amendments

The ADR file `0027-helper-for-1-1-0.md` is not on this branch; these amendments apply to it and are merged into it when it lands.

## 2026-11-03: the interactive users' rights on the helper's pipe (security review of WP-1a/1b)

Section 1's endpoint row listed `GRGW` for interactive users (`IU`). `GRGW` is `GENERIC_READ | GENERIC_WRITE`, and `GENERIC_WRITE`
on a pipe includes `FILE_APPEND_DATA`, which is `FILE_CREATE_PIPE_INSTANCE`. Any interactive user could therefore create another
instance of the helper's pipe. The client's owner check does not see that (a pipe's owner is its creator, and the instance a
client reaches is chosen by the OS), so a user could serve forged answers to another user.

The row now reads: SYSTEM and Administrators `GA`; interactive users `0x12019b`
(`FILE_GENERIC_READ | FILE_WRITE_DATA | FILE_WRITE_ATTRIBUTES | FILE_WRITE_EA`, no append, so no create-instance right); network logons
denied. `paddock-ipc` applies the same change to `Access::service_for_interactive_users` (Pitcrew's service pipe). Tests:
`interactive_users_are_never_granted_the_right_to_create_pipe_instances` (any OS) and, on Windows, a second `CreateNamedPipeW`
on a running pipe with only those rights is denied.

## 2026-11-04: SMART is read through the helper first, with an unelevated fallback (amends O2; user)

Decision O2 (section 7) said the Windows SMART path always goes through the helper. Dyno 1.1.0 testing found that nothing ever read
SMART through the helper (`HelperLink::smart` had no caller), the helper's `Info` listed no tools (so Settings showed "Not
installed" after a successful install) and the agent looked for `smartctl` only in places the helper never installs to. The user then
decided, amending O2 (**amended 2026-11-04 (user): helper first, unelevated fallback**):

- With the helper on, every disk is read through it (`HelperFirstWear`, `dyno-agent/src/helper_wear.rs`).
- With the helper off, or when it reads nothing, the agent reads on this computer with any smartmontools it finds: Dyno's own copy,
  then `%ProgramFiles%` (and the x86 folder), the helper's folder, the `InstallLocation` of the installer's registry key (both
  registry views, because the upstream installer writes its uninstall key without choosing one), and the `PATH`
  (`dyno_platform::smartctl_search`). It reads the disks Windows allows an ordinary account (NVMe, per WP-0) and names the others
  as needing Administrator readings.
- The seam: `READ_LOCALLY_WHEN_HELPER_OFF` (`helper_wear.rs`). `false` restores "only through the helper".
- The helper's `Info` lists the tools found in `tools\smartmontools-<pin>\bin\smartctl.exe`; the Settings card says which copy
  Dyno uses (the helper's, Dyno's own, or the person's own install). The install folder is defined once
  (`dyno_platform::tool_install::install_folder`/`smartctl_path`) and used by the installer, the tools list and the helper's reader.
- The installer empties its destination folder first, so a file left by an earlier install cannot pass the post-install check.
- The helper's `Smart` reply carries what the agent's own reader makes, so turning the helper on loses nothing and the history
  continues: `SmartDisk` gained `wear_id` (`DiskWear::id`, model and serial; the one place a serial travels, still no WWN),
  `bytes_written` and `rated_bytes`, filled by the same parser (`parse_smartctl_ssd`, rule 55); `SmartDisk::to_wear()` makes the
  `DiskWear`. `HELPER_API` is 4. Test: `the_helper_path_and_the_agents_own_path_make_the_same_wear_reading_with_the_same_id`.

## 2026-11-04 (helper wiring, WP-0): the fallback policy is one seam for every reading

The user's decision D1 (helper first, then this computer, for every reading) is implemented once, in `dyno-agent/src/helper_first.rs`
(rule 55), and Smart is its first instance:

- `HelperFirst<R: HelperReading>`: helper ready, then the helper's answer; else (or when the helper errors, or its answer holds
  nothing useful) the agent's own reader; else an honest needs-admin reason with the next step. It returns `Sourced { value, via }`.
- `ReadyGate`: `HelperCentre::status()` costs two IPC calls (`Info`, `Audit`), so readiness is kept for 5 s and dropped at once when
  a call finds the helper unreachable or a job changes the helper (`HelperCentre::ready`, `forget_ready`).
- `via: ReadVia` (`dyno-core/src/read_via.rs`) on the reply types of the readings; the UI shows it with `dy-reading-source`.
  App-agent protocol 4 is unreleased, so the fields were appended without a bump.
- `Shared.helper` is over `Box<dyn HelperTransport>`, so tests serve a real helper `Dispatcher` (`tests/common/helper_rig.rs`).
- `SmartLink`, `SharedSmart` and `HelperFirstWear::new` are gone: `helper_first_wear(port, local)` builds the Smart instance.
  `READ_LOCALLY_WHEN_HELPER_OFF` is unchanged. The memory modules (Linux) are the second instance.
- D6 (helper `Traffic` scoped to the caller, administrators see all) is WP-TRF's: the seam only carries the helper's answer.

## 2026-11-04 (security review of the helper install): where the elevated install takes its folders and its program from

Accepted risk until code signing, equivalent to faking the OS prompt: an attacker who can already replace the helper (the
user-owned macOS bundle, or a Windows per-user install) before the user approves the prompt gets the user's approval for their
program. Nothing in the install can tell the two apart without a signature the OS recognises; this is closed by code signing.

What the install does about what it can control (rule 55: one implementation, `paddock-service`):

- F1: elevated code never takes a system folder from the environment (a UAC-elevated process may inherit the user-writable
  `HKCU\Environment`). `icacls`, `reg` and `sc` run from `GetSystemDirectoryW`, Program Files and ProgramData come from
  `SHGetKnownFolderPath` (`privileged::known_folders`). The Windows install also runs the trust rule on Program Files, on the
  helper's folder after the ACL and on the installed copy; Windows reports no file owner, so `verify_protected` alone proved nothing.
- F2: the program is opened once, checked through that handle and written from the bytes read (never reopened by path). Windows
  refuses a source whose chain a user can change (a per-user install: reinstall Dyno for all users). macOS verifies a minisign
  signature of the bytes with the family update key against `dyno-helper.minisig` in the bundle; missing or bad is refused.
- F3: the macOS prompt runs the helper under `env -i` with a fixed PATH.
- Measured on the Windows test VM (2026-11-05): with the environment poisoned, the pre-fix install ran a program from the
  poisoned `SystemRoot` as an elevated administrator; `ProgramFiles` could not be shown to redirect the install (Windows sets it
  itself and the install still used `C:\Program Files`). The fix takes both from the OS regardless, since only the SystemRoot
  bypass was demonstrated.
- The macOS helper signature is made under the file name `paddock-dyno-helper-<version>-<target triple>`, and the helper requires its own
  version and architecture in the signed trusted comment, so no older family-signed helper passes. The source and signature check
  runs before the helper prepares any folder or writes its configuration.

## Accepted (user, 28 December 2026), written 2026-12-26 (roadmap 1806): an update leaves the switch of the helper as it is

Until now every install ended with the helper switched on, also an update of one that the person had switched off in the system's settings.

- `dyno-helper install --for <owner>` needs `--turn-on` or `--leave`; without one of them it is refused. "Turn on" sends `--turn-on`, "Repair" and
  "Update" send `--leave`. `refresh`, which Dyno's installer starts, always leaves the switch.
- With `--leave` a helper that is off gets the new program and stays off. Where no helper is registered nothing is installed, and the message
  says "turn it on". That is also so after an update that was cut off between the delete and the new registration: whether the helper was on
  before isn't known then.
- When the helper doesn't answer, Dyno asks the system whether its service is registered and switched on. If not, the card shows "Off" with
  "Turn on". Without an answer it stays "Not running" with "Repair".
- The source and signature check still runs before the helper prepares a folder or writes its configuration. Now the look at the service does
  too, so an update where nothing is installed leaves nothing behind.
- "Turn off" also removes a helper that is switched off in the system while its service is still registered. The card in Settings doesn't offer
  that button for "Off" yet.
- Every failure of `install`, `uninstall` and `refresh`, a wrong command line included, goes to the system's log of the service, because Windows
  shows nobody what a program with raised rights prints. Each is one line with a longest length, it never repeats what was typed as `--for`, and
  the names of accounts in paths are left out. On Linux standard error is that log. Dyno names that log only for the exit codes 1 to 3, which the
  helper sets itself.
- Windows: an update that is refused before it touched the service also reads who may change the service itself. Rights that somebody changed are
  a proof, and the service is removed. Rights that can't be read are none; the message says so.
- Two limits were not put to the user on their own. Another version that writes its registration between this install's write and its look right afterwards
  counts as "not what was written", so its registration goes. And on macOS, when the folder of the program is missing, only the nearest folder
  that is there is judged, not the ones above it.

Checks: `dyno-helper-service` `turning_on_and_off_asks_once_through_the_os_prompt`, `dyno-helper` `cli::tests`, `dyno-agent`
`the_helper_is_turned_on_only_when_its_service_is_registered_and_switched_on` and
`a_helper_that_is_switched_off_can_be_removed`, `paddock-service` `an_update_that_is_cut_off_never_switches_a_service_on`.

## Proposed, 31 December 2026 (roadmap 937, 1695): the helper is known by its hash, not by a signature

It takes the place of two points above: "macOS verifies a minisign signature" in F2, and the one about the file name that the signature is made under.

- **Why.** The signature was made in the job that built Dyno, so the update key had to be beside foreign build code. That key now lies only in one
  step that builds and starts nothing. The helper is there before Dyno's own programs are built, so Dyno can simply know which one is its own.
- **How.** On macOS the bundler builds the helper first, seals it and gives its SHA-256 to every other program as `PADDOCK_HELPER_SHA256`. The agent
  holds that number. It compares the helper in the app before the password question, and gives the number to the helper as `--sha256`. The helper, with
  administrator rights then, compares the bytes that it copies.
- **A build without the number** installs no helper on macOS and says so. Windows and Linux ask for none: there the package puts the helper into a folder
  that only an administrator can change, and that folder is checked as before.
- **What it doesn't do.** Whoever can change the agent in the app can change the number too. The signature didn't stop that either: the changed agent could
  have started something else. The seal of the app and the signature of the update protect the agent.
- An older helper that is installed is replaced by the one of this build ("Update" and "Repair"); a number never makes an older one acceptable.

Checks: `dyno-helper-service` `a_helper_changed_after_the_build_is_not_installed`, `a_build_without_the_number_installs_no_helper` and
`an_older_installed_helper_is_replaced`; `paddock-service` `only_the_expected_program_is_copied_and_for_another_one_nothing_is_written`; `paddock-bundle`
`a_release_without_a_checkable_helper_is_red`.

## Proposed: the helper has its earlier name again (2027-01-01, roadmap 1694)

After decision 1694 of 1 January 2027 the program is `dyno-helper` and its service on Windows `DynoHelper`, as in Dyno 1.1.0. Where a text above says
`paddock-dyno-helper`, read `dyno-helper`. Nothing else of the helper's design changes.
