# 4. App ↔ service IPC: framed JSON over a local stream, ACL'd, with pushed events

- Status: accepted (2026-10-22)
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
  clients rejected (`PIPE_REJECT_REMOTE_CLIENTS`). Access list: `paddock_ipc::Access::service_for_interactive_users()`, the one
  definition (the pipe and every instance are made from it by `PipeName`; Pitcrew's own copy `PIPE_SDDL`, which said `GRGW`, is
  deleted): `O:SYD:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)(A;;0x12019b;;;IU)`. SYSTEM, Administrators and the owner full access,
  **interactive users read/write** without the right to create another instance (`0x12019b`; `GRGW` would include
  `FILE_CREATE_PIPE_INSTANCE`), nobody else (no network, service or batch logons). macOS/Linux: a Unix socket
  `pitcrew.sock` in the data folder (`~/Library/Application Support/Pitcrew`, mode 0700), the socket itself 0600 —
  only the agent's own user. **Two members are reverted on main and stay open until the train relands them** (`--reland`, since
  pitcrew-release 9605 was red on Windows): `fix/pitcrew-pipe-acl`, whose guard test of the mask is gone (the mask itself is held by
  the shared access list on this branch, and nothing here tests it for Pitcrew), and `fix/pitcrew-client-sqos`: the app opens the pipe
  with no quality of service, so a server that squats the name before the service starts would get an impersonation-level token of
  the user. That second hole is open.
- **The name is held for as long as the service lives (pipe-owner design, 2026-12-02, user decisions 201 and 210).** The first instance
  is kept, disconnected, by `paddock_ipc::endpoint::PipeName` (an *anchor*: it takes no client, and holds the name, its
  first-instance guard and its access list); each client gets a fresh instance made by the same factory (no instance limit);
  the anchor belongs to the supervisor's thread, so it is dropped only after the supervisor has ended, a job's drain included,
  and whatever happens to the accept task. What Windows has shown, and of which code (never of Pitcrew's own loop): run 9595 on
  `paddock_ipc::endpoint::PipeName` (a client open gives 231, a second claim 5, the name stays held after the only connection ended)
  and on paddock-ipc's own `Listener` (a client that opened and closed before the wait stopped every later one: red); run 9607 on
  branch `fix/ipc-listener-anchor`, `Listener` after its fix and raw overlapped handles (T4: a pending write kept the server end and a
  disconnect freed it; I26: the instance cap alone gives 231); run 9616 (T7: the account is read from a pipe handle). **Pitcrew's own
  Windows path is not measured**: tokio's `NamedPipeServer` over a `PipeName` instance, the disconnect on drop, the per-account cap end
  to end and a stop with 33 silent clients (the design's T6) run only in rule 54's throwaway, because Pitcrew is inactive in CI; they
  must run before a Pitcrew tag. What this does not close, and says so: a name an account creates *before* the service
  starts (review 2, finding 4c), and a client handle kept across a crash of the service, which can make the first instance fail
  at the restart (4b).
- **Connections.** The accept loop (`paddock_ipc::accept`) has no error exit: a failed connect drops that instance, a failed
  instance is retried at 250 ms doubling to 5 s, failures reach the service log once, then at most once a minute, and once on
  recovery. At most 32 connections are served at once; a 33rd client is told `Busy` **at once** and closed, never queued. Every
  end of a connection shuts its writing down, reads and discards for 2 s at most, and then the instance is disconnected (on
  Windows, on return, error, panic and cancel alike), because an unread instance held by a pending write would otherwise outlive
  the connection. Limits beyond common practice (go-winio, Kestrel and the Microsoft samples set none): hello 5 s, the next
  request 60 s (the app opens one connection per request; a subscription has no read limit), each write 30 s, and at most 16
  connections per account (by SID). The account is counted from the connect where the OS names the caller before its first message
  (Windows 11 build 26300 does; the documentation says others do not: `t7_measured_...` prints the CI runner's answer), and after the hello
  where it does not, so on such a system silent connections are held only by the 5 s hello limit. A connection that its account cap
  refuses gives its global slot back before it is answered, and the account's slot is freed last, after the drain. A client that was gone before the accept costs no pause; after a failed
  connect the pause is at most 1 s, below the 3 s in which the app retries a busy pipe.
- **Authorisation is the ACL.** ADR 0001 planned "changes require an administrator"; that would make every start,
  stop or drain from the tray an elevation prompt for the person who owns the build machine. Instead everybody the
  ACL admits (interactive users of the machine) may control the runners. `Request::mutates()` marks the requests that
  change something, so a stricter rule can be added without a protocol change. On a shared multi-user build machine,
  interactive users can therefore stop each other's runners — a known limitation.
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
