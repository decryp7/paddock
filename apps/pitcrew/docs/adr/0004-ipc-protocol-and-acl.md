# 4. App ↔ service IPC: framed JSON over a local stream, ACL'd, with pushed events

- Status: accepted (2026-10-22)
- Amended 2026-12-16 (rule 77, ER-38, user decision 445): the pipe ACL is no longer the authorisation; see "Authorisation" below.
- Amended by [ADR 0022](0022-host-environment-and-shared-folders.md) (accepted 2026-10-29): environment, secret, clean and reachability requests are authorised from the caller's token (Windows) or peer uid, not by the ACL alone.
- Related: ADR 0001 (architecture), ADR 0003 (service model); code: `pitcrew_core::protocol`, `pitcrew_service::ipc`,
  `app/src-tauri/src/{service_client,events}.rs`

## Context

ADR 0001 fixed a local stream with length-prefixed JSON frames and left two things open: how status reaches the app
without polling, and who may talk to the privileged Windows service. The user wants live status ("push events, not
polling") and the pipe "ACL'd to the interactive user and SYSTEM".

## Decision

- **Transport.** Windows: `\\.\pipe\pitcrew`, created by the service as the *first instance*
  (`FILE_FLAG_FIRST_PIPE_INSTANCE`: if anyone squatted the name, the service refuses to start and says so), remote
  clients rejected (`PIPE_REJECT_REMOTE_CLIENTS`), at most 32 connections. Security descriptor
  `D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)(A;;0x12019b;;;IU)`: SYSTEM, Administrators and the owner full access,
  **interactive users read and write data** with the specific mask `0x12019b` (`GRGW` would include
  `FILE_CREATE_PIPE_INSTANCE`, the bit `GENERIC_WRITE` maps `FILE_APPEND_DATA` to, and let a user create a second
  instance of the live pipe; the app opens the pipe with exactly this mask, `pitcrew_core::service_paths::PIPE_CLIENT_ACCESS`,
  at identification impersonation level; this is the narrowest access the app needs, and it closes that bit and nothing more:
  an account can still create the pipe's name before the service starts, and the service then refuses to start and says
  so), nobody else (no network, service or batch logons). macOS/Linux: a Unix socket
  `pitcrew.sock` in the data folder (`~/Library/Application Support/Pitcrew`, mode 0700), the socket itself 0600 —
  only the agent's own user.
- **Authorisation is the caller, not the ACL (rule 77, ER-38; amended 2026-12-16).** The first version authorised by the pipe
  ACL alone, so every interactive user (any program the logged-on user runs) could make the LocalSystem service start a
  program of their naming; that shipped in pitcrew-v1.0.1. Now every request passes `caller::authorise` before the
  supervisor sees it; the supervisor accepts only an `AuthorisedRequest`, which only that function builds (user decision 433:
  fail closed by type). The caller's identity is read from the OS at the first request that changes something: the client's own
  token through `ImpersonateNamedPipeClient` (never a process id, rule 53). The verdict:
  - a request that changes **what runs or where** (`Request::requires_admin`: `SaveSettings`, `AddRunner`, `RemoveRunner`,
    `Register`, `SaveRunnerConfig`, `SkipVersion`, `PinVersion`) needs an **elevated administrator**: the Administrators
    group enabled in the token and not "deny only". An administrator's UAC-filtered token does not count;
  - any other request that changes something (start, stop, restart, drain, resume, updates from the checked release source, disk,
    cache, engine and process housekeeping) needs a caller the OS could identify, and then stays open to the pipe's users, as
    `sc stop` is for a service a user may control (a known limitation on a shared multi-user build machine: interactive users
    can stop each other's runners);
  - reads (`Request::mutates()` false) stay open to the pipe's users;
  - a caller that cannot be identified changes nothing (fail closed).
  A refusal is answered `PermissionDenied` and logged once per request kind per connection with the caller's account and the
  request's name, never its content. Elevation by the user's click (run Pitcrew as administrator) needs only the app's own
  elevation; **the app does not yet ask for elevation by itself** (an elevated helper in the app was built on
  `origin/fix/pitcrew-service-caller-check` and not landed), so until it does, changing runners on Windows needs Pitcrew started
  as administrator. On Unix the socket is the service's own user's (0600 in a 0700 folder) and the caller is `Caller::Local`,
  a constructor that is not compiled into a Windows service build. Decision logic: unit tests on every OS; the pipe client's
  token read is elevated, not measured on a developer machine (CI's Windows runner).
- **Framing.** 4-byte little-endian length + JSON, at most 1 MiB (`MAX_FRAME`); malformed or oversized frames close
  the connection. The first frame must be `Hello { protocol }`; `PROTOCOL_VERSION` is **2**.
- **Push.** `Request::Subscribe` turns a connection into an event stream: the service answers `Ok`, then sends
  `Response::Event` frames — the full status at once and whenever it changes (the comparison ignores the service's
  own CPU figure), and notifications. A subscriber that falls 64 events behind is dropped and reconnects. The app keeps
  one subscription (`events.rs`) that feeds the UI (`pitcrew://event`), the tray and native notifications, and
  reconnects with backoff; other requests use one short connection each, with a timeout.
- **Validation.** Every field is parsed into typed values on arrival (`RunnerName`, `RunnerVersion`, `Secret`, and a
  `Config` validated exactly like a file on disk); the app validates first, the service again.

## Consequences

- The UI never polls status. Logs are paged on request (the follow mode asks for lines after the last sequence
  number every 2 s while visible).
- One protocol for both platforms; the transport is small per platform, with the unsafe code limited to building the
  pipe's security descriptor.
- Tested: framing and hello rules (`pitcrew_core::protocol`), the connection state machine over an in-memory duplex
  (`ipc.rs`), and the real pipe or socket end to end (`tests/transport.rs`, which also checks the socket's mode).
