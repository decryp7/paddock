# Amendment to ADR 0057 (2026-12-31): GPUI brings a keychain file that nobody uses

- Status: Proposed. It writes down what was decided on 31 December 2026 for roadmap 1981.
- Amends: ADR [0057](../0057-no-blocking-keychain-on-macos.md) §3, check C99. Rule 72 stays as it is: no shipped process uses the Keychain.
- Enforcing check: C99 (`tools/paddock-dev/src/check/c99.rs` and `util/keychain_graph.rs`), with its tests in `tests/it/check_c99.rs`.
- Evidence head (ADR 0091), read 2026-12-31: `origin/main` = `5aefd30d340df7c2282d07ac1037e0a49597ee55`, and the join of Dyno's pages `155f78dbde`.
  The sources of GPUI 0.3.0 were read as crates.io ships them. No claim here is about released code.

## Why

Every app built with GPUI contains `src/keychain.rs` of the crate `gpui_platform_apple`. It holds functions for passwords in the Keychain. Neither
Dyno nor the kit calls them, and GPUI has no switch that leaves them out. So C99 refused every GPUI app: on `155f78dbde` with six findings, all about
this file and the binding it needs.

## What was decided

C99 accepts exactly one file, `src/keychain.rs` of `gpui_platform_apple`, in exactly version 0.3.0. In return nobody may call it.

## What changes in C99

- **Accepted** (`GPUI_KEYCHAIN`): that crate from crates.io in that version may stand above `objc2-security`, may switch on its feature `SecItem`, and may
  call the Keychain in that one file. The lockfile pins the text of the crate by its checksum. `BINDING_PARENTS` works by series, so it isn't used here.
- **Still found:** any other version, any other file of the crate, a file of the same name in another crate, the crate from another source, any other
  Keychain feature, and any other crate above `objc2-security`.
- **New findings** (`GPUI_CREDENTIALS`): `write_credentials`, `read_credentials` and `delete_credentials`, in all code that ships and in every
  dependency but GPUI itself. A library that calls them would break what the exception rests on. `write_credentials_if_not_exists` is
  found too: GPUI 0.3.0 has this fourth function, and it writes to the Keychain like the first.
- The control stays: C99 has to see `SecKeychainSetUserInteractionAllowed` in `security-framework`, or it reports "check broken".

The names are searched as words in the text, like the symbols of layer 3. That also covers code for one system only and code inside macros. A Clippy
entry would add nothing, and it would have to stand in the file of every workspace, also where nobody uses GPUI.

## With the next version of GPUI

C99 turns red. Read the new `src/keychain.rs` and who calls it, then ask the user. Yes means one changed line, `GPUI_KEYCHAIN`.

## Not covered

C99 reads the dependencies of `crates/` and of the apps. The kit is a workspace of its own and isn't among them: its code is searched for
the calls, and its dependencies are read as soon as an app uses it.
