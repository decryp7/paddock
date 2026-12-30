# Plan: paddock-setup's Windows tests on the unelevated Windows runner

- Status: plan, 2026-12-07. Nothing in section 4 is built. User decision 312 (in chat, relayed by the coordinator) replaces decision 310:
  no runner change; the 26 tests of `crates/paddock-setup/tests/vm/windows.rs` must run on the existing Windows runner. Decision 311: `ring`
  as a dev-dependency of paddock-setup is accepted. Decision 301 is the origin (the tests ran nowhere since 6c03e7eb5, 2026-11-24).
- Heads read (ADR 0091): `origin/main` 92545a8a2 (train 2026-12-06-bb has landed in it; the train ref is gone); this branch
  `feat/setup-vm-tests-on-windows-ci` 0e5e47b5a, which adds the command `./dev ci setup-windows-tests`, the workflow
  `setup-windows-tests.yml`, the gating fix and the signing example (all kept by this plan). Code read: `crates/paddock-setup/src/{checkdir,handoff,
  guard,runvalues,args,apply}.rs`, `src/native/{facts,folders,registry,mod}.rs`, `crates/paddock-service/src/privileged/trust.rs`.
- Rules: ER-14, ER-33, ER-37, ER-44, ER-56, ER-8 (security code gets a second review round), PRINCIPLES (pure core, ports and adapters).

## 1. Why the tests need an administrator, from the evidence

Run 9884 of this branch printed the runner job's token: `BUILTIN\Administrators ... Group used for deny only` and `Medium Mandatory Level`. The
runner is a filtered administrator token, so the job can write neither under `%ProgramFiles%` nor to HKLM. Three things in the product make that
matter (read in the code, not assumed):

1. **Program Files** is read from `HKLM\...\ProgramFilesDir` (`native/facts.rs program_files_roots`), and `check-dir` accepts only a direct child of it.
2. **Trust is a fixed set of accounts**: `is_trusted_sid` (SYSTEM, Administrators, TrustedInstaller; `paddock-service/privileged/trust.rs`) judges the
   owner and every ACE of the install folder, and the protected folders and objects are *created* with `O:BA` descriptors: `UPDATES_SDDL`,
   `RUN_FOLDER_SDDL`, `STAGED_FILE_SDDL` (`checkdir.rs`), `LOCK_SDDL`, `SIGNAL_SDDL`, `NAMESPACE_SDDL`, `BOUNDARY_SID` (`handoff.rs`). A token that is not
   elevated cannot assign Administrators as the owner of a new object, so even the program's own `updates\` folder cannot be made.
3. **HKLM** is opened as `HKEY_LOCAL_MACHINE` (`native/registry.rs Root::Machine`): the Run values of `clean-run`, the Uninstall key of `guard`.

So there is no test-only way around this inside the tests: the program under test must be able to run with other roots and other trusted
accounts, in a build that is test-only. That is a product-code change in security code, which is why this plan needs your go.

## 2. The two seams (the smallest that keep behaviour)

Both are compiled in only with a cargo feature `test-seams` of paddock-setup (off in every shipped build); `self-test` prints `seams=present|absent`,
and the release gate (conformance, like the existing `stop_all=present` rule) requires `absent`. The seams change *which accounts and which roots*,
never the decisions: the pure rules (`checkdir::check`, `plan_updates_dir`, the version rules, `bind_product`, `verify_file`) are untouched.

- **S1, a machine-registry root.** At start, when the seam is on and `PADDOCK_SETUP_TEST_HKLM=<HKCU subkey>` names a key, call
  `RegOverridePredefKey(HKEY_LOCAL_MACHINE, <that key>)`. Microsoft: it "maps a predefined registry key to the specified registry key. This affects only
  the calling process", is "intended for software installation programs", and needs no privilege
  ([RegOverridePredefKey](https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regoverridepredefkey), read 2026-12-07).
  The test seeds `...\Windows\CurrentVersion\ProgramFilesDir` with a scratch folder, so the program's own "Program Files" is a folder of the test. One
  call covers Program Files, the HKLM Run values and the HKLM Uninstall key. Cost: about 1.5 agent-days (the call, the seed helper, a measurement of how the 32-bit
  view of `runvalues` behaves under the override, the release guard).
- **S2, the trusted accounts as a value.** One `Principals` (shipped: SYSTEM, Administrators, TrustedInstaller; seam: the invoking user's SID) used by
  `is_trusted_sid`, by the protection rule in `paddock-service` (`windows_acl`) and to build the six SDDL strings and `BOUNDARY_SID`. Shipped behaviour is
  byte-identical (the existing constant tests in `checkdir.rs` and `handoff.rs` stay and are extended with a test that the shipped `Principals`
  renders the same strings as today). It lands as its own refactor branch first (ER-56), then the seam. Cost: about 3 agent-days plus a second independent
  review round (ER-8: security code), about 1 more.

## 3. The 26 tests: what each proves, and how it proves the same unelevated

Class A needs nothing (no Program Files, no HKLM): it runs on the existing runner as soon as the elevation requirement is dropped. B needs S1. C needs
S1 and S2. A property that C cannot prove is named in section 5 and is not claimed.

| # | Test | Proves today | Unelevated | Class |
|---|---|---|---|---|
| 1 | self_test_names_the_baked_values | the baked identity, key fingerprint, `stop_all=present` | unchanged | A |
| 2 | the_binary_carries_the_update_description_in_its_version_resource | the PE version resource | unchanged | A |
| 3 | same_folder_ignores_case_a_trailing_backslash_and_short_names_but_not_a_junction | same-folder by handle, 8.3, a junction is not its target | already in a scratch folder: unchanged | A |
| 4 | check_dir_accepts_a_program_files_child_makes_updates_and_opens_the_log | a real Program Files child passes, `updates\` is made, the log opens | the seeded root plays Program Files; the user plays the trusted owner (S2) | C |
| 5 | check_dir_refuses_the_temp_folder_and_writes_nothing | a folder outside Program Files is refused, nothing written | unchanged | A |
| 6 | check_dir_refuses_a_nested_folder_and_a_junction_in_program_files | nested and reparse-point folders are refused | seeded root; the refusals come before the owner rule | B |
| 7 | a_hostile_updates_folder_is_renamed_aside | a wrong-owner, junction or file `updates` is renamed aside and replaced by a protected one | junction and file variants: seeded root and S2. The wrong-owner variant needs a second principal | C, owner variant gap G1 |
| 8 | clean_run_removes_machine_values_that_point_into_the_folder_only | HKLM Run values naming the folder go, others stay | the override hive holds the Run values; the folder must pass `check-dir`, which applies the owner rule: S1 and S2 (found while building S1: `clean-run` runs `checked(dir)`) | C |
| 9 | clean_staging_keeps_only_the_log | staging cleaned, the log kept | seeded root, S2 | C |
| 10 | a_validly_signed_update_of_another_family_app_is_refused_and_leaves_nothing | `bind_product`: a good signature of another product is refused | same, with the program in the seeded root; signatures made by the `sign_update` example | C |
| 11 | apply_update_refuses_a_wrong_key_a_wrong_signed_version_and_garbage_and_leaves_nothing | `verify_file` refusals, nothing left | same | C |
| 12 | apply_update_refuses_an_update_older_than_the_installed_version_and_leaves_nothing | the downgrade rule against the installed version resource | same | C |
| 13 | apply_update_refuses_hostile_file_arguments_before_opening_anything | argument validation before any file open | same | C |
| 14 | apply_update_refuses_a_hard_link_a_symlink_a_junction_and_a_file_larger_than_announced | the source file must be a plain file of the announced size | hard link and junction need no privilege: kept. A file symlink needs the symlink privilege or Developer Mode | C, symlink variant gap G4 |
| 15 | apply_update_outside_program_files_is_refused_before_anything_is_written | `apply-update` from outside Program Files is refused first | unchanged | A |
| 16 | a_hostile_programdata_paddock_folder_is_never_touched | the program never opens `%ProgramData%\Paddock`, even a hostile one | a standard user can create it; same assertions; the ACL listing compares against the seam's principals | C |
| 17 | apply_update_starts_the_signed_installer_with_fixed_arguments_and_a_protected_temp | the installer is started with fixed arguments and a protected `TEMP` | S2: the run folder's ACL holds only the seam principals (the SY and BA claim stays in the constant test) | C, exact-account claim gap G3 |
| 18 | hold_installing_logs_and_releases_when_its_parent_ends | `hold-installing` logs and releases with its parent | S2 for the mutex and namespace descriptors | C |
| 19 | clean_staging_keeps_what_is_in_use_and_removes_the_rest | an in-use staged file is kept | same | C |
| 20 | check_dir_accepts_an_8_3_short_name_and_prints_the_long_one | the long name is printed for a short one | same | C |
| 21 | check_dir_refuses_a_folder_that_users_can_change | an ACE for Users with write refuses the folder | the test grants Users write on its own folder; refused under the seam | C |
| 22 | same_folder_logs_its_answer | `same-folder` logs through a checked folder | same | C |
| 23 | stop_all_ends_a_listed_program_from_the_folder_and_leaves_a_namesake_alone | stop by image path under the folder, a namesake elsewhere stays | not measured here: the whole test returns at its SeDebugPrivilege check before it does anything, so the same-session namesake rule is not shown either. Gap G5 ("stop-all (any session): not measured without SeDebugPrivilege") | G5 |
| 24 | guard_blocks_on_the_installer_accounts_uninstall_key_only | the guard looks only at the installer account's key | the HKCU key is real; the HKLM key is in the override hive; its log assertion needs a checked folder: S1 and S2 (found while building S1) | C |
| 25 | an_installer_that_ends_before_it_holds_the_lock_is_exit_31_and_what_is_left_is_protected_and_cleaned | exit 31 and a protected, cleaned leftover | S2 | C |
| 26 | a_second_update_during_a_hand_off_is_busy_and_does_not_touch_the_first_run | the hand-off mutex makes a second update `busy` | S2 | C |

Totals after the S1 reading of the code: A 5 (1, 2, 3, 5, 15), B 1 (6), C 20. (The first count had B 3 and C 18; tests 8 and 24 go through `checked(dir)` and so need S2.)

## 4. Effort

| Step | Agent-days |
|---|---|
| A: drop the elevation requirement from the command and the workflow; run the 5 class-A tests and a trial (kept: command, workflow, gating fix, signing) | 0.5 |
| S1 and its release guard, the override-hive test helper | 1.5 |
| S2 refactor (shipped output byte-identical, constant tests), then the seam | 3 |
| Second review round of the security change (ER-8) | 1 |
| Port the 18 B and C tests onto the seams, about 0.2 each, plus the Windows trial rounds (each push to a trial costs about 25 minutes of queue) | 4 |
| Total | about 10 |

This is over the 3 agent-days ER-37 allows without a yes; you have accepted that. The cheaper common-practice option is in section 6.

## 5. What cannot be proven unelevated, and what covers it

These are named so the nightly does not claim them (ER-33): after the change the job prints `elevated properties not measured: G1 G2 G3 G4 G5 G6 G7`.

- **G1 wrong real owner**: that an `updates\` folder owned by a real untrusted account is refused. One principal cannot play both roles. Covered by the pure unit test of `check` with a fake owner (exists), not by Win32.
- **G2 real Program Files inheritance**: that a folder made under the real Program Files is protected by its inherited ACL. Not covered.
- **G3 `O:BA` acceptance and the exact SY/BA ACL**: that Windows accepts and renders the shipped descriptors. Covered only as strings by the constant tests (`checkdir.rs`, `handoff.rs`).
- **G4 file symlinks**: creating one needs the symlink privilege or Developer Mode. The junction and hard-link refusals are kept; the symlink refusal is the same `FILE_ATTRIBUTE_REPARSE_POINT` check as the junction.
- **G5 stop-all (any session): not measured without SeDebugPrivilege** (SeDebugPrivilege, Restart Manager over other users' programs). The test returns before it stops anything, so all of stop-all is unmeasured, the namesake rule included. Not covered.
- **G6 HKLM views**: real HKLM writes, and the 64/32-bit view split of `runvalues`, are measured under the override first (S1) and reported if they differ.
- **G7 mutex namespace squatting at the Administrators boundary**: it needs two principals. Not covered.
- **G9 an ACE for the elevated administrator's own SID** (found by the round 1 security review of stage 3): under the account seam an ACE that names the invoking user reads as an Administrators ACE, so a regression that grants that user's own SID where only SYSTEM and Administrators belong cannot be seen by these tests. Covered only by the pure rule tests (a fake descriptor with that SID) and by the exact-SDDL comparison of test 17 for the objects it checks; not covered elsewhere.
- **G8 the guard against a second account** (added by stage 3): with one account the installer account is also the desktop user, so that the guard ignores the *other* account's key is not shown. Not covered.

What covers G2 to G7 completely is a run on an elevated Windows machine before a per-machine tag (the command already refuses anything else): a disposable VM
or an elevated runner. That was decision 310, which you replaced; it stays the way to close the gaps whenever you want them closed. Until then the gaps are
listed, not hidden, and the plan does not call the 26 tests "gated" for them.

## 6. Common practice (ER-37)

- **Registry**: remapping a predefined key to a private key per process is the Windows API for installers
  ([RegOverridePredefKey](https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regoverridepredefkey)), and Chromium's test support does the same
  in tests with a manager that overrides hives with temporary keys, "scoped to the lifetime of the override manager"
  ([test_reg_util_win.h](https://chromium.googlesource.com/chromium/src/+/main/base/test/test_reg_util_win.h), read 2026-12-07; the header does not name the API, so I
  do not claim Chromium uses `RegOverridePredefKey`).
- **Elevated behaviour**: the common practice I could confirm is to keep the decisions pure and test them with fakes, which this repository already does
  (`DirFacts`, the ports) and which keeps G1 and G3 covered. Running the real elevated paths on an elevated machine is the other half; I did not find or verify a
  source for how particular projects do it, so I make no claim about them.
- **Cheaper option (always offered)**: an elevated runner (decision 310) is about 1 agent-day (the nightly and release jobs already written on this branch, the
  label, the register entry), proves all 26 tests including every gap, and needs the runner change you declined. Option B below is the next cheapest.

## 7. Options

- **A (this plan)**: seams S1 and S2, 18 tests ported, about 10 agent-days, gaps G1 to G7 named and uncovered.
- **B (small)**: run only class A (5 tests) on the unelevated runner now, about 0.5 agent-day; the other 21 stay registered as not run (a `[[ignored]]` entry
  with the reason "needs an administrator", so they are visibly not run) until A or the elevated runner exists. No product change.
- **C**: the elevated runner (decision 310), about 1 agent-day, all 26 tests, no product change.

Recommendation: B now (it is safe and removes 5 of the 26 from "never run"), and A only if the runner stays unelevated; it is a security-code
change whose cost buys 21 tests that still leave G1 to G7 open.

## 8. Stage log (what each stage proved)

- **Decision 313 (2026-12-07): option A, staged; decision 314: rule 117.** Stages: 1 class A; 2 S1 then class B; 3 S2 (a pure refactor first, then the seam) then class C;
  4 independent security review (ER-8) before anything lands past S2.
- **Stage 1, head 64fe6ca0f, run 9890 (green).** The command no longer asks for an administrator and every step prints `elevated properties not measured: G1 to G7`; the workflow runs the five
  class-A tests by module path (`binary(vm) and (test(=windows::<name>) ...)`); the other 21 are registered as not run in `docs/gates.toml`
  (same entry, same dates, shorter list). Proved on the unelevated Windows runner: `prepare` builds the three test programs, the fake installer and three signatures (about 80 s), five
  tests pass (`5 tests run: 5 passed, 21 skipped`), `clean` ends with nothing left. Not proved: anything in G1 to G7, and the 21 tests (they have not run since 2026-11-24). Earlier runs 9881 to 9885
  fixed: the sparse checkout lacked `docs/`, Git's `whoami` shadowed the Windows one, and the nextest filter must use the module path (`windows::`), run 9885 selected nothing.
  One open point: the register entry's `review_by` is 2026-12-13; moving it needs a `Gates-date:` trailer (a commit by the integrator or coordinator).
- **Stage 2 (S1), branch `feat/setup-tests-seam-registry` (based on stage 1).** Cargo feature `test-seams` of paddock-setup (off in shipped builds); `PADDOCK_SETUP_TEST_HKLM` maps the program's HKLM to a key
  below `HKCU\Software\PaddockSetupTest\` (`RegOverridePredefKey`); `self-test` prints `seams=present|absent`; the release gate requires `seams=absent` and refuses a program that does not say (positive control:
  `conformance/test/per-machine-installer-gate.test.mjs`); `prepare` builds the three programs with the feature. Run 9892 (head a82f649dd): 6 tests passed, the 6th being test 6 through the seam. That test passed
  with or without the seam (both refuse), so the next head adds the positive control: a direct child of the seeded root is stopped only by the owner rule, the same folder without the seam is "not directly
  inside Program Files". Found while building S1: tests 8 and 24 go through `checked(dir)` and need S2 (class C), so class B is test 6 alone. Not proved: G1 to G7 (the owner stop shows only that the user is not a trusted owner,
  not that a real wrong owner is refused).
  **Stage 2 result: head 18058078a, run 9894 (green): 6 tests run, 6 passed** (the five of stage 1 and test 6). The positive control passes on the Windows runner: with the seam a direct child of the seeded
  root is refused only by the owner rule ("owned by an account ..."), without it the same folder is "not directly inside Program Files", so the program really reads the seeded root. The release gate requires
  `seams=absent` (tested). Still not proved: G1 to G7; tests 8 and 24 and the 18 class-C tests (stage 3, S2).
  **For the train:** stage 2 changes the release gate (`seams=absent` is required of every shipped `paddock-setup.exe`) and the way `prepare` builds, so it needs rule 54 (the release workflows dispatched with gates on and the bundle built) before it lands.
- **Stage 3 (S2), branch `feat/setup-tests-seam-accounts` (based on stage 2).** Step 1 (a refactor, 6d0560b88): `principals::Mapping::Shipped` serves every SDDL string, the boundary SID and every SID read unchanged; a test keeps the shipped literals.
  Step 2 (the seam): a test user plays Administrators (`PADDOCK_SETUP_TEST_ACCOUNT=1`): objects made for that user, SIDs read back shown as Administrators, and `SeamedTrust` anchors the protection rule at the seeded
  Program Files (the real ancestors of a scratch folder are writable by others: G2); the rule itself (`verify_container`) is unchanged. Step 3: the 20 tests ported; each test process makes the ambient hive with a positive
  control (the seeded root accepts its child with the seams, the same folder without them is "not directly inside Program Files"). First full run 9895 (head ff66fa89a): 26 tests, 20 passed, 6 failed, for six different reasons:
  ACL names compared in the wrong case order (test), the 8.3 test assumed `C:\PROGRA~1` (test), the guard's log says `role=installer+desktop` when one account is both (test; G8), `hold-installing` was spawned without the seam
  variables (test), `clean-run` listed the value in both registry views of the mapped HKLM and failed deleting it twice (the 32-bit view of a mapped HKLM is now empty: G6), and `stop-all` needs SeDebugPrivilege which an
  unelevated token lacks (G5, "stop-all (any session): not measured without SeDebugPrivilege": that test records not measured and returns before it does anything).
  **Stage 3 result: head 845a7158c, run 9899 (green): 26 tests run, 26 passed, on the unelevated Windows runner.** Run 9898 (head 5e87d580c) had 25 passed and one ACL-name case order left. What the 26 mean:
  23 prove their property through the seams (each process proves the seam first, by the ambient control); `stop_all_ends_a_listed_program...` returns at its G5 check (no SeDebugPrivilege) before it stops anything, so it proves nothing, the same-session namesake rule included: it is
  counted as run, never as covered; `apply_update_refuses_a_hard_link_a_symlink...` proves the hard-link, junction, mid-path and size refusals but not the file symlink (G4, recorded); `guard_blocks_on_the_installer...` proves the
  block but not the other-account claim (G8, recorded). G1, G2, G3, G6 (the real two-view split) and G7 are not proved by any test. Next: the independent security review of S1 and S2 (two rounds, ER-8); nothing from stage 2 on lands before it.
- **Round 1 of the security review of stage 3 (APPROVE for the shipped program and the release gate, no P1).** Five P2s fixed: (1) the test step sets `PADDOCK_NOT_MEASURED_FILE` and `./dev ci setup-windows-tests report` prints
  `::warning::not measured: <n> tests (<names>)` (the three by design: G4, G5, G8); any other record or unreadable line is not measured (exit 6) (since 30 December 2026 the test step says it itself, with `ci step --may-not-look <test>=<why>`, and `report` is gone); (2) the seeded root now carries Users read and execute like the real Program Files, and test 17
  compares the run folder's and the staged copy's owner and DACL exactly against `Mapping::account(user).creation_sddl(...)`, with a control that a folder made without the descriptor differs; (3) `self_test_names_the_baked_values` asserts `seams=present`, and a
  workflow step feeds the seam build's `self-test` to `checkSelfTest` and requires a refusal; (4) docs: the release and nightly workflows and the CHANGELOG say "unelevated, with seams S1 and S2; G1 to G9 not measured"; (5) the sweep names each registry
  key that stays (the Uninstall key and the seam hive, tracked apart). New gap G9 (above).
- **Round 2 of the security review of stage 3 (APPROVE for landing as far as security goes, no P1; head ebd090376).** The independent reviewer's findings, as the coordinator passed them on (the reviewer's own report text is not in this repository; this is the record of its verdict and findings):
  (1) P2, the G5 label under-reported: without SeDebugPrivilege `stop_all_ends_a_listed_program_from_the_folder_and_leaves_a_namesake_alone` returns `not measured` before it does anything, so all of stop-all is unmeasured, the same-session namesake rule included, not only the cross-session part. G5 is now "stop-all (any session): not measured without SeDebugPrivilege" in the job's notice, this plan, the workflow comment, the test's record and the CHANGELOG.
  (2) P2, rule 117 (3) said an elevated-only property "is covered by a run on an elevated machine", but no such run exists: it now says "is listed until a run on an elevated machine covers it (none yet: plan §5)".
  (3) P2, `tag-rehearsal.yml` did not run `setup-windows-tests` although a real Dyno or Pitwall tag waits for it (`dyno-release.yml`, `pitwall-release.yml`): the rehearsal runs it once, before `rehearse-dyno`, and its verdict reads it. It passes `BUILD_INPUTS_TOKEN` as the real jobs do; `tag-rehearsal.test.mjs` allows that one secrets block. No named difference 6 was needed.
  (4) P3, a pure control for `split_sddl` (`split_sddl_drops_the_ai_flag_but_not_the_protected_flag`): dropping only the protected flag still reads as different.
  The `D:PAI` against `D:P` finding (run 9934, fixed in ebd090376): the shipped text carries `AI` (SE_DACL_AUTO_INHERITED), which only the inheritance-aware setters keep; a folder created with the descriptor reads back `D:P`. Sources, by title (read by the reviewer, not re-read here): Microsoft Learn, "Automatic Propagation of Inheritable ACEs", and the remarks of `CreatePrivateObjectSecurityEx` on SE_DACL_AUTO_INHERITED. The comparison ignores `AI` only; the protected flag and every ACE still decide.
