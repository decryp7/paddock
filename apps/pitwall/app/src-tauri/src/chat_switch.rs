//! Whether this build has the Playground's chat (ADR 0023). Temporary: Rust decides from the Cargo feature `chat` (a default
//! feature, so on in the release workflow) until ADR 0049's switches
//! (`apps/pitwall/switches.toml`) replace it. The UI shows the Chat tab only when this says so.

/// The chat is built in (the default `chat` feature).
pub const CHAT_ENABLED: bool = cfg!(feature = "chat");
